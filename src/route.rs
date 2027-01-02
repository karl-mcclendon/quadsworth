use crate::{
    collider::Projector,
    scene::{self, Objects},
    surface::{cubic, finish, indices},
};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    f32::consts::{FRAC_PI_2, TAU},
};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    #[schemars(with = "[f32; 3]")]
    point_mm: Vec3,
    #[schemars(with = "[f32; 3]")]
    outward: Vec3,
    #[serde(default)]
    offset_mm: f32,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub(crate) name: String,
    supports: Vec<String>,
    anchors: Vec<Anchor>,
    #[serde(default)]
    closed: bool,
    steps: usize,
    #[serde(default)]
    smooth: usize,
    #[serde(default)]
    offset_mm: f32,
    radius_mm: Option<f32>,
    width_mm: Option<f32>,
    thickness_mm: Option<f32>,
    segments: Option<usize>,
    #[schemars(with = "[f32; 3]")]
    color: Vec3,
}

struct Envelope {
    surfaces: Vec<Projector>,
    center: DVec3,
    reach: f64,
}

impl Envelope {
    fn new(objects: &Objects, names: &[String]) -> Result<Self> {
        let mut surfaces = Vec::new();
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = -low;
        for name in names {
            let m = objects
                .get(name)
                .with_context(|| format!("missing route support {name}"))?;
            surfaces.push(Projector::new(m, name)?);
            for &p in &m.p {
                low = low.min(p);
                high = high.max(p);
            }
        }
        Ok(Self {
            surfaces,
            center: (low.as_dvec3() + high.as_dvec3()) * 0.5,
            reach: high.as_dvec3().distance(low.as_dvec3()) + 1.,
        })
    }

    fn hit(&self, point: Vec3, outward: Vec3) -> Option<(DVec3, &Projector)> {
        let d = outward.as_dvec3().normalize();
        let p = point.as_dvec3();
        let origin = p + d * (self.reach + (self.center - p).dot(d));
        self.surfaces
            .iter()
            .filter_map(|s| Some((s.ray(origin, -d)?, s)))
            .max_by(|(a, _), (b, _)| a.dot(d).total_cmp(&b.dot(d)))
    }
}

fn relax<T: Copy>(values: &mut Vec<T>, closed: bool, passes: usize, f: impl Fn(T, T, T) -> T) {
    let mut temp = values.clone();
    for _ in 0..passes {
        for (i, item) in temp.iter_mut().enumerate() {
            let [a, _, b, _] = indices(i, values.len(), closed);
            if a != i && b != i {
                *item = f(values[a], values[i], values[b]);
            }
        }
        std::mem::swap(values, &mut temp);
    }
}

impl Route {
    pub(crate) fn supports(&self) -> Vec<String> {
        self.supports.clone()
    }

    fn section(&self) -> Result<(Vec<Vec2>, Vec2)> {
        let n = self.segments.unwrap_or(16);
        ensure!((8..=256).contains(&n), "route segments must be 8..256");
        match (self.radius_mm, self.width_mm, self.thickness_mm) {
            (Some(r), None, None) if r.is_finite() && r > 0. => {
                let p = (0..n)
                    .map(|i| Vec2::from_angle(i as f32 * TAU / n as f32) * r)
                    .collect();
                Ok((p, Vec2::splat(r)))
            }
            (None, Some(w), Some(h)) if w.is_finite() && h.is_finite() && w > 0. && h > 0. => {
                ensure!(
                    n.is_multiple_of(4),
                    "band segments must be a multiple of four"
                );
                let size = Vec2::new(w, h) * 0.5;
                let bevel = size.min_element() * 0.42;
                let corner = size - Vec2::splat(bevel);
                let p = (0..n)
                    .map(|i| {
                        let j = i / (n / 4);
                        let center = corner
                            * [
                                Vec2::ONE,
                                Vec2::new(-1., 1.),
                                -Vec2::ONE,
                                Vec2::new(1., -1.),
                            ][j];
                        let angle =
                            FRAC_PI_2 * (j as f32 + (i % (n / 4)) as f32 / (n / 4 - 1) as f32);
                        center + Vec2::from_angle(angle) * bevel
                    })
                    .collect();
                Ok((p, size))
            }
            _ => anyhow::bail!("specify positive radius_mm or positive width_mm and thickness_mm"),
        }
    }

    pub(crate) fn run(&self, objects: &mut Objects) -> Result<(Vec<[Vec3; 3]>, bool)> {
        let (section, size) = self.section()?;
        ensure!(
            !self.name.is_empty() && !objects.contains_key(&self.name),
            "empty or duplicate route name {}",
            self.name
        );
        ensure!(
            !self.supports.is_empty()
                && self.supports.iter().collect::<BTreeSet<_>>().len() == self.supports.len(),
            "route needs distinct named supports"
        );
        let n = self.anchors.len();
        ensure!(
            n >= if self.closed { 3 } else { 2 }
                && (1..=256).contains(&self.steps)
                && self.smooth <= 128,
            "invalid route anchors, steps or smoothing"
        );
        let open = usize::from(!self.closed);
        let rows = (n - open) * self.steps + open;
        ensure!(
            rows <= 16_000_000 / section.len(),
            "route exceeds 16M vertices"
        );
        ensure!(
            self.offset_mm.is_finite()
                && self.anchors.iter().all(|a| a.point_mm.is_finite()
                    && a.outward.try_normalize().is_some()
                    && a.offset_mm.is_finite()),
            "invalid route guide, offset or outward vector"
        );
        for i in 0..n - open {
            let a = &self.anchors[i];
            let b = &self.anchors[(i + 1) % n];
            ensure!(
                a.point_mm.distance_squared(b.point_mm) > 1e-12
                    && a.outward.normalize().dot(b.outward.normalize()) > -0.99999,
                "coincident anchors or opposing outward directions after anchor {i}"
            );
        }
        let envelope = Envelope::new(objects, &self.supports)?;
        let mut centers = Vec::with_capacity(rows);
        let mut normals = Vec::with_capacity(rows);
        let mut gaps = Vec::with_capacity(rows);
        for i in 0..rows {
            let k = indices(i / self.steps, n, self.closed);
            let t = (i % self.steps) as f32 / self.steps as f32;
            let p = cubic(k.map(|j| self.anchors[j].point_mm), t);
            let a = &self.anchors[k[1]];
            let b = &self.anchors[k[2]];
            let d = a
                .outward
                .normalize()
                .lerp(b.outward.normalize(), t)
                .normalize();
            let (q, surface) = envelope.hit(p, d).with_context(|| {
                format!(
                    "{} projection missed at sample {i} near anchor {}",
                    self.name, k[1]
                )
            })?;
            let (_, normal) = surface.sample(q)?;
            let normal = normal.as_vec3();
            let oriented = if normal.dot(d) < 0. { -normal } else { normal };
            centers.push(q.as_vec3());
            normals.push(d.lerp(oriented, 0.5).normalize());
            gaps.push(self.offset_mm + a.offset_mm * (1. - t) + b.offset_mm * t);
        }
        relax(&mut centers, self.closed, self.smooth, |a, b, c| {
            b * 0.5 + (a + c) * 0.25
        });
        relax(&mut normals, self.closed, self.smooth, |a, b, c| {
            (b * 2. + a + c).normalize_or(b)
        });
        let mut frames = Vec::with_capacity(rows);
        let mut heights = Vec::with_capacity(rows);
        for (i, &center) in centers.iter().enumerate() {
            let [a, _, b, _] = indices(i, rows, self.closed);
            let t = (centers[b] - centers[a])
                .try_normalize()
                .with_context(|| format!("{} zero tangent at sample {i}", self.name))?;
            let width = normals[i].cross(t).try_normalize().with_context(|| {
                format!("{} tangent parallel to normal at sample {i}", self.name)
            })?;
            let outward = t.cross(width).normalize();
            let mut height = f32::NEG_INFINITY;
            for k in -4..=4 {
                let u = k as f32 * 0.25;
                let p = center + width * (size.x * u);
                if let Some((hit, _)) = envelope.hit(p, outward) {
                    let depth = if self.radius_mm.is_some() {
                        size.y * (1. - u * u).sqrt()
                    } else {
                        size.y
                    };
                    height = height.max((hit.as_vec3() - p).dot(outward) + depth);
                }
            }
            ensure!(
                height.is_finite(),
                "{} no support under section {i}",
                self.name
            );
            heights.push(height + gaps[i]);
            frames.push([center, width, outward]);
        }
        relax(&mut heights, self.closed, self.smooth, |a, b, c| {
            b.max(b * 0.5 + (a + c) * 0.25)
        });
        let mut points = Vec::with_capacity(rows * section.len());
        for (frame, height) in frames.iter_mut().zip(heights) {
            frame[0] += frame[2] * height;
            let [center, width, outward] = *frame;
            points.extend(section.iter().map(|p| center + width * p.x + outward * p.y));
        }
        let mesh = finish(
            points,
            section.len(),
            true,
            self.closed,
            !self.closed,
            false,
            self.color,
        )?;
        for tri in &mesh.f {
            let [a, b, c] = tri.map(|i| mesh.p[i as usize].as_dvec3());
            ensure!(
                (b - a).cross(c - a).length_squared() > 1e-22,
                "{} collapsed section near sample {}",
                self.name,
                tri[0] as usize / section.len()
            );
        }
        scene::insert(objects, &self.name, mesh)?;
        Ok((frames, self.closed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mesh::Mesh, scene::Sphere};
    use std::collections::BTreeMap;

    fn panel(y: f32, z: f32) -> Mesh {
        Mesh {
            p: vec![
                Vec3::new(-10., y, z),
                Vec3::new(10., y, z),
                Vec3::new(10., 10., z),
                Vec3::new(-10., 10., z),
            ],
            f: vec![[0, 1, 2], [0, 2, 3]],
            colors: vec![Vec3::ONE; 4],
            mask: vec![0.; 4],
            ..Mesh::default()
        }
    }

    fn band() -> Route {
        serde_json::from_str(r#"{"name":"trim","supports":["base","lip"],"anchors":[{"point_mm":[-5,0,7],"outward":[0,0,1]},{"point_mm":[5,0,7],"outward":[0,0,2],"offset_mm":1}],"width_mm":4,"thickness_mm":1,"offset_mm":1,"steps":4,"smooth":2,"color":[1,0,0]}"#).unwrap()
    }

    fn manifold(m: &Mesh) {
        let mut edges = BTreeMap::new();
        for &[a, b, c] in &m.f {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                assert_ne!(i, j);
                assert!(edges.insert((i, j), ()).is_none());
            }
        }
        assert!(edges.keys().all(|&(a, b)| edges.contains_key(&(b, a))));
    }

    #[test]
    fn open_band_bridges_raised_edge_and_honors_local_gap() {
        let mut objects = Objects::from([
            ("base".into(), panel(-10., 0.)),
            ("lip".into(), panel(1., 2.)),
        ]);
        let op = band();
        let (frames, closed) = op.run(&mut objects).unwrap();
        assert!(!closed);
        assert_eq!(frames.len(), 5);
        assert!(frames[0][0].abs_diff_eq(Vec3::new(-5., 0., 3.5), 1e-5));
        assert!(frames[4][0].abs_diff_eq(Vec3::new(5., 0., 4.5), 1e-5));
        assert!(frames[0][1].cross(frames[0][2]).abs_diff_eq(Vec3::X, 1e-6));
        manifold(&objects["trim"]);
        objects.remove("trim");
        objects.insert("lip".into(), panel(1., 3.));
        let (frames, _) = op.run(&mut objects).unwrap();
        assert!((frames[0][0].z - 4.5).abs() < 1e-5);
    }

    #[test]
    fn circular_section_on_sphere_closes_without_duplicate_or_caps() {
        let sphere = Sphere {
            center: Vec3::ZERO,
            radius: 10.,
            segments: 32,
            color: None,
        };
        let mut objects = Objects::from([("body".into(), sphere.build(32).unwrap())]);
        let mut op = band();
        op.supports = vec!["body".into()];
        op.anchors = [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z]
            .into_iter()
            .map(|d| Anchor {
                point_mm: d * 10.,
                outward: d,
                offset_mm: 0.,
            })
            .collect();
        op.closed = true;
        op.width_mm = None;
        op.thickness_mm = None;
        op.radius_mm = Some(0.5);
        let (frames, closed) = op.run(&mut objects).unwrap();
        assert!(closed);
        let mesh = &objects["trim"];
        assert_eq!(mesh.p.len(), 16 * 16);
        assert_eq!(mesh.f.len(), 2 * 16 * 16);
        manifold(mesh);
        for (i, [p, w, n]) in frames.iter().enumerate() {
            assert!((p.length() - 11.5).abs() < 0.25);
            assert!(w.is_normalized() && n.is_normalized() && w.dot(*n).abs() < 1e-5);
            assert!(p.dot(*n) > 11.);
            for v in &mesh.p[i * 16..(i + 1) * 16] {
                assert!((v.distance(*p) - 0.5).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn invalid_and_missed_routes_do_not_insert_partial_outputs() {
        let mut objects = Objects::from([
            ("base".into(), panel(-10., 0.)),
            ("lip".into(), panel(1., 2.)),
        ]);
        let mut op = band();
        op.radius_mm = Some(1.);
        assert!(op.run(&mut objects).is_err());
        op.radius_mm = None;
        op.anchors[1].outward = -Vec3::Z;
        assert!(op.run(&mut objects).is_err());
        op.anchors[1].outward = Vec3::Z;
        op.anchors[1].point_mm.x = 12.;
        assert!(
            op.run(&mut objects)
                .unwrap_err()
                .to_string()
                .contains("projection missed")
        );
        assert_eq!(objects.len(), 2);
    }
}
