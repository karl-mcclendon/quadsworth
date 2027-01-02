use crate::scene::{Edit, Objects};
use anyhow::{Context, Result, ensure};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

const MAX_OBJECTS: usize = 65_536;
const MAX_VERTICES: usize = 16_000_000;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assembly {
    name: String,
    pub(crate) route: String,
    prototype: Vec<Edit>,
    count: Option<usize>,
    spacing_mm: Option<f64>,
    #[serde(default)]
    start_mm: f64,
    #[serde(default)]
    end_mm: f64,
    #[serde(default)]
    #[schemars(with = "[f32; 3]")]
    offset_mm: Vec3,
    #[serde(default)]
    rotation_deg: f32,
}

struct Station {
    distance: f64,
    center: Vec3,
    axes: Quat,
}

fn stations(frames: &[[Vec3; 3]], closed: bool) -> Result<Vec<Station>> {
    ensure!(
        frames.len() >= if closed { 3 } else { 2 },
        "too few route samples"
    );
    let mut path = Vec::<Station>::with_capacity(frames.len() + usize::from(closed));
    for &[center, width, normal] in frames.iter().chain(frames.first().filter(|_| closed)) {
        ensure!(
            center.is_finite()
                && width.is_normalized()
                && normal.is_normalized()
                && width.dot(normal).abs() < 0.001,
            "invalid route frame"
        );
        let y = normal.cross(width).normalize();
        let axes = Quat::from_mat3(&Mat3::from_cols(y.cross(normal), y, normal)).normalize();
        let mut distance = 0.;
        if let Some(last) = path.last() {
            distance = last.distance + last.center.as_dvec3().distance(center.as_dvec3());
            ensure!(distance > last.distance, "coincident route samples")
        }
        path.push(Station {
            distance,
            center,
            axes,
        })
    }
    Ok(path)
}

fn sample(path: &[Station], at: f64) -> (Vec3, Quat) {
    let i = path
        .partition_point(|s| s.distance < at)
        .clamp(1, path.len() - 1);
    let (a, b) = (&path[i - 1], &path[i]);
    let t = ((at - a.distance) / (b.distance - a.distance)).clamp(0., 1.) as f32;
    (
        a.center.lerp(b.center, t),
        a.axes.slerp(b.axes, t).normalize(),
    )
}

impl Assembly {
    fn distribution(&self, length: f64, closed: bool) -> Result<(usize, f64, f64)> {
        let span = length - self.end_mm - self.start_mm;
        ensure!(
            self.start_mm >= 0. && self.end_mm >= 0. && span >= 0.,
            "invalid assembly end margins"
        );
        let looped = closed && self.start_mm == 0. && self.end_mm == 0.;
        match (self.count, self.spacing_mm) {
            (Some(n), None) => {
                ensure!(
                    (1..=MAX_OBJECTS).contains(&n) && (span > 0. || n == 1),
                    "invalid assembly count or empty interval"
                );
                if n == 1 && !looped {
                    return Ok((n, self.start_mm + span * 0.5, 0.));
                }
                let intervals = if looped { n } else { n - 1 };
                Ok((n, self.start_mm, span / intervals as f64))
            }
            (None, Some(step)) => {
                ensure!(
                    step.is_finite() && step > 0.,
                    "assembly spacing_mm must be positive"
                );
                let intervals = span / step;
                let nearest = intervals.round();
                let intervals = if nearest > 0. && (intervals - nearest).abs() < 1e-7 {
                    nearest
                } else {
                    intervals
                };
                let n = if looped {
                    intervals.ceil().max(1.)
                } else {
                    intervals.floor() + 1.
                };
                ensure!(n <= MAX_OBJECTS as f64, "too many assembly instances");
                Ok((n as usize, self.start_mm, step))
            }
            _ => anyhow::bail!("specify either count or spacing_mm"),
        }
    }
    fn build(&self, count: usize) -> Result<Objects> {
        let mut local = Objects::new();
        let mut budget = MAX_VERTICES / count;
        ensure!(!self.prototype.is_empty(), "empty assembly prototype");
        for (i, edit) in self.prototype.iter().enumerate() {
            let added = match edit {
                Edit::Loft(m) => {
                    let cols = m.rows.first().map_or(0, Vec::len);
                    let len = |n: usize, k: usize, closed: bool| {
                        if closed {
                            n.saturating_mul(k)
                        } else {
                            n.saturating_sub(1).saturating_mul(k).saturating_add(1)
                        }
                    };
                    len(m.rows.len(), m.steps, false)
                        .saturating_mul(len(cols, m.around, m.closed))
                        .saturating_add(if m.caps { 2 } else { 0 })
                }
                Edit::Sweep(m) => {
                    let rows = if m.closed {
                        m.path.len().saturating_mul(m.steps)
                    } else {
                        m.path
                            .len()
                            .saturating_sub(1)
                            .saturating_mul(m.steps)
                            .saturating_add(1)
                    };
                    rows.saturating_mul(m.segments)
                        .saturating_add(if m.closed { 0 } else { 2 })
                }
                Edit::Sphere { segments, .. } => {
                    let n = *segments as usize;
                    (n / 2)
                        .saturating_sub(1)
                        .saturating_mul(n)
                        .saturating_add(2)
                }
                Edit::Mirror { object, .. } => local.get(object).map_or(0, |m| m.p.len()),
                Edit::Stitch(_)
                | Edit::Remap(_)
                | Edit::Relief(_)
                | Edit::Tint { .. }
                | Edit::Transform { .. } => 0,
                _ => anyhow::bail!("unsupported assembly prototype edit {}", i + 1),
            };
            budget = budget
                .checked_sub(added)
                .context("assembly exceeds 16 million vertices")?;
            edit.run(&mut local)
                .with_context(|| format!("assembly prototype edit {}", i + 1))?;
            if let Edit::Stitch(op) = edit {
                budget = budget
                    .checked_sub(local[&op.name].p.len())
                    .context("assembly exceeds 16 million vertices")?;
            }
            ensure!(
                local.len() <= MAX_OBJECTS / count,
                "too many assembly objects"
            );
        }
        ensure!(!local.is_empty(), "no prototype meshes");
        Ok(local)
    }

    pub(crate) fn run(
        &self,
        objects: &mut Objects,
        frames: &[[Vec3; 3]],
        closed: bool,
    ) -> Result<Vec<String>> {
        ensure!(
            !self.name.is_empty()
                && !self.route.is_empty()
                && self.offset_mm.is_finite()
                && self.rotation_deg.is_finite(),
            "invalid assembly name, route, offset or rotation"
        );
        let path = stations(frames, closed)?;
        let (count, start, pitch) = self.distribution(path.last().unwrap().distance, closed)?;
        let local = self.build(count)?;
        let spin = Quat::from_rotation_z(self.rotation_deg.to_radians());
        let mut generated = Objects::new();
        let mut names = Vec::with_capacity(local.len() * count);
        for i in 0..count {
            let (center, axes) = sample(&path, start + i as f64 * pitch);
            let base = center + axes * self.offset_mm;
            let orientation = axes * spin;
            let transform = |p: Vec3| base + orientation * p;
            for (part, source) in &local {
                let name = format!("{}_{}_{i:04}", self.name, part);
                ensure!(!objects.contains_key(&name), "duplicate object name {name}");
                let mut mesh = source.clone();
                for p in &mut mesh.p {
                    *p = transform(*p)
                }
                mesh.sphere = mesh.sphere.map(|(c, r)| (transform(c), r));
                mesh.check()?;
                generated.insert(name.clone(), mesh);
                names.push(name)
            }
        }
        objects.append(&mut generated);
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn studs() -> Assembly {
        serde_json::from_value(json!({
      "name":"rail","route":"rim","count":3,
      "prototype":[{"sphere":{"name":"cap","segments":8,"center":[0,0,0],"radius":1,"color":[0.2,0.3,0.5]}}]
    })).unwrap()
    }
    fn track(p: Vec3) -> [Vec3; 3] {
        [p, Vec3::X, Vec3::Z]
    }
    fn line() -> [[Vec3; 3]; 3] {
        [track(Vec3::ZERO), track(-Vec3::Y), track(Vec3::NEG_Y * 10.)]
    }
    #[test]
    fn centers_by_length_including_margins() -> Result<()> {
        let mut op = studs();
        op.start_mm = 1.;
        op.end_mm = 3.;
        let mut scene = Objects::new();
        let names = op.run(&mut scene, &line(), false)?;
        assert_eq!(names, ["rail_cap_0000", "rail_cap_0001", "rail_cap_0002"]);
        for (name, d) in names.iter().zip([1., 4., 7.]) {
            assert!(scene[name].sphere.unwrap().0.distance(Vec3::NEG_Y * d) < 1e-5);
        }
        op.count = None;
        op.spacing_mm = Some(2.);
        let mut copies = Objects::new();
        let names = op.run(&mut copies, &line(), false)?;
        assert_eq!(names.len(), 4);
        assert_eq!(copies["rail_cap_0003"].colors[0], Vec3::new(0.2, 0.3, 0.5));
        Ok(())
    }
    #[test]
    fn stitched_prototype_preserves_station_map() -> Result<()> {
        let mut op = studs();
        op.prototype = serde_json::from_value(serde_json::json!([
            {"stitch":{"name":"flag","closed":false,"color":[0.1,0.2,0.3],"weld_mm":0.01,"patches":[{"name":"panel","rows":[[[0,0,0],[1,0,0]],[[0,0,2],[1,0,2]]]}]}},
            {"remap":{"objects":["flag"],"axis":[0,0,1],"stations_mm":[[0,0],[2,4]],"max_shift_mm":2}}
        ]))?;
        let mut scene = Objects::new();
        let names = op.run(&mut scene, &line(), false)?;
        assert_eq!(names.len(), 3);
        for name in names {
            let m = &scene[&name];
            assert_eq!(m.f.len(), 2);
            assert_eq!(m.p[0].distance(m.p[2]), 4.);
        }
        Ok(())
    }
    #[test]
    fn loop_includes_closing_edge_without_duplicate() -> Result<()> {
        let mut op = studs();
        op.count = Some(8);
        let ring = [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y].map(track);
        let mut scene = Objects::new();
        assert_eq!(op.run(&mut scene, &ring, true)?.len(), 8);
        assert_eq!(scene["rail_cap_0007"].sphere.unwrap().0, Vec3::Y * 0.5);
        op.count = None;
        op.spacing_mm = Some(0.5);
        let mut again = Objects::new();
        op.run(&mut again, &ring, true)?;
        assert_eq!(scene.len(), again.len());
        for (key, m) in scene {
            assert_eq!(again[&key].p, m.p)
        }
        Ok(())
    }
    #[test]
    fn local_axes_rotate_without_rotating_offset() -> Result<()> {
        let mut op = studs();
        op.prototype.push(Edit::Transform {
            objects: vec!["cap".to_owned()],
            scale: Vec3::ONE,
            translate: Vec3::X,
        });
        op.prototype.push(Edit::Mirror {
            object: "cap".to_owned(),
            name: "opposite".to_owned(),
        });
        op.count = Some(1);
        op.offset_mm = Vec3::new(2., 0., 1.);
        op.rotation_deg = 90.;
        let mut scene = Objects::new();
        let path = [
            [Vec3::ZERO, Vec3::Y, Vec3::Z],
            [Vec3::X * 4., Vec3::Y, Vec3::Z],
        ];
        op.run(&mut scene, &path, false)?;
        assert!(
            scene["rail_cap_0000"]
                .sphere
                .unwrap()
                .0
                .distance(Vec3::new(1., 2., 1.))
                < 1e-5
        );
        assert!(
            scene["rail_opposite_0000"]
                .sphere
                .unwrap()
                .0
                .distance(Vec3::new(3., 2., 1.))
                < 1e-5
        );
        Ok(())
    }
    #[test]
    fn rejects_invalid_layout_and_leaves_scene_unchanged() {
        let mut scene = Objects::new();
        scene.insert("rail_cap_0002".into(), Default::default());
        let mut op = studs();
        assert!(op.run(&mut scene, &line(), false).is_err());
        assert_eq!(scene.len(), 1);
        scene.clear();
        let bad = [track(Vec3::ZERO); 2];
        assert!(op.run(&mut scene, &bad, false).is_err());
        op.spacing_mm = Some(1.);
        assert!(op.run(&mut scene, &line(), false).is_err());
        op.count = None;
        op.spacing_mm = Some(1e-10);
        assert!(op.run(&mut scene, &line(), false).is_err());
        op.spacing_mm = Some(0.);
        assert!(op.run(&mut scene, &line(), false).is_err());
        op.spacing_mm = Some(1.);
        op.prototype.push(Edit::Group {
            name: "invalid".into(),
            edits: vec![],
        });
        assert!(op.run(&mut scene, &line(), false).is_err());
        assert!(scene.is_empty());
    }
}
