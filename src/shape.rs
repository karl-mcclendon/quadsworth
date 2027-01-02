mod optimize;
pub(crate) use optimize::Optimize;

use crate::{
    mesh::{Deformation, Mesh},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    #[schemars(with = "[f32; 3]")]
    center: Vec3,
    #[schemars(with = "[f32; 3]")]
    radii: Vec3,
}
impl Region {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.center.is_finite() && self.radii.is_finite() && self.radii.min_element() > 0.,
            "expected finite center and positive radii"
        );
        Ok(())
    }
    fn weight(&self, p: Vec3) -> f32 {
        let d = ((p - self.center) / self.radii).length();
        let x = ((1. - d) * 2.).clamp(0., 1.);
        x * x * (3. - 2. * x)
    }
}

fn mobility(m: &Mesh, protect: &[Region]) -> Result<Vec<f32>> {
    for r in protect {
        r.validate()?;
    }
    let weights: Vec<_> =
        m.p.iter()
            .zip(&m.mask)
            .map(|(&p, &mask)| {
                let protection = protect.iter().map(|r| r.weight(p)).fold(0., f32::max);
                (1. - mask) * (1. - protection)
            })
            .collect();

    Ok(weights)
}

struct Patch {
    active: Vec<usize>,
    stencil: Vec<usize>,
    neighbors: Vec<Vec<usize>>,
    faces: Vec<[usize; 3]>,
    weight: Vec<f32>,
}

struct Curvature {
    normal: Vec<Vec3>,
    h: Vec<f32>,
    scale: Vec<f32>,
}
#[derive(Default, Serialize)]
struct Bends {
    max_curvature: f32,
    signed_peak_curvature: f32,
    max_jump: f32,
    worst_curvature_mm: Vec3,
    worst_jump_mm: Vec3,
    rms_jump: f64,
    loss: f64,
}
impl Patch {
    fn new(m: &Mesh, weight: Vec<f32>) -> Result<Self> {
        let active: Vec<usize> = weight
            .iter()
            .enumerate()
            .filter_map(|(i, &w)| (w > 0.).then_some(i))
            .collect();
        ensure!(!active.is_empty(), "no movable points within support");
        let mut selected = vec![false; m.p.len()];
        for &f in &m.f {
            let ids = f.map(|i| i as usize);
            if ids.iter().any(|&i| weight[i] > 0.) {
                for i in ids {
                    selected[i] = true;
                }
            }
        }
        let mut neighbors = vec![Vec::new(); m.p.len()];
        let mut faces = Vec::new();
        for &f in &m.f {
            let ids = f.map(|i| i as usize);
            if !ids.iter().any(|&i| selected[i]) {
                continue;
            }
            faces.push(ids);
            for i in ids {
                if selected[i] {
                    neighbors[i].extend(ids.into_iter().filter(|&j| j != i));
                }
            }
        }
        let stencil: Vec<_> = (0..selected.len()).filter(|&i| selected[i]).collect();
        for &i in &stencil {
            neighbors[i].sort_unstable();
            neighbors[i].dedup();
        }
        ensure!(
            active.iter().all(|&i| !neighbors[i].is_empty()),
            "unreferenced point in support"
        );
        Ok(Self {
            active,
            stencil,
            neighbors,
            faces,
            weight,
        })
    }
    fn curvature(&self, p: &[Vec3]) -> Curvature {
        let mut normal = vec![Vec3::ZERO; p.len()];
        let mut h = vec![0.; p.len()];
        let mut scale = h.clone();
        for &[i, j, k] in &self.faces {
            let n = (p[j] - p[i]).cross(p[k] - p[i]);
            for v in [i, j, k] {
                normal[v] += n;
            }
        }
        for &i in &self.stencil {
            normal[i] = normal[i].normalize_or_zero();
            let mut sum = Vec3::ZERO;
            let mut d2 = 0.;
            for &j in &self.neighbors[i] {
                let v = p[j] - p[i];
                sum += v;
                d2 += v.length_squared();
            }
            h[i] = 2. * sum.dot(normal[i]) / d2.max(1e-12);
            scale[i] = d2 / (2. * self.neighbors[i].len() as f32);
        }
        Curvature { normal, h, scale }
    }
    fn bends(&self, p: &[Vec3], c: &Curvature, limit: f32, jump: f32) -> Bends {
        let mut b = Bends::default();
        let mut total = 0.;
        for &i in &self.active {
            let h = c.h[i].abs();
            let weight = self.weight[i] as f64;
            if h > b.max_curvature {
                b.max_curvature = h;
                b.signed_peak_curvature = -c.h[i];
                b.worst_curvature_mm = p[i];
            }
            b.loss += weight * ((h - limit).max(0.) as f64).powi(2);
            let w = weight / self.neighbors[i].len() as f64;
            for &j in &self.neighbors[i] {
                let diff = (c.h[i] - c.h[j]).abs();
                if diff > b.max_jump {
                    b.max_jump = diff;
                    b.worst_jump_mm = p[i];
                }
                b.rms_jump += w * (diff as f64).powi(2);
                b.loss += w * ((diff - jump).max(0.) as f64).powi(2);
            }
            total += weight;
        }
        b.rms_jump = (b.rms_jump / total).sqrt();
        b.loss /= total;
        b
    }
    fn valid(&self, a: &[Vec3], b: &[Vec3]) -> bool {
        self.faces.iter().all(|&[i, j, k]| {
            let n = (a[j] - a[i]).cross(a[k] - a[i]);
            n.length_squared() > 0.
                && n.dot((b[j] - b[i]).cross(b[k] - b[i])) > 1e-6 * n.length_squared()
        })
    }
}
pub(crate) fn commit(mesh: &mut Mesh, p: Vec<Vec3>, report: Value) -> Result<Deformation> {
    let mut stats = mesh.deform(p)?;
    stats.shape_reports.push(report);
    Ok(stats)
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Blend {
    object: String,
    #[schemars(with = "[f32; 3]")]
    center: Vec3,
    #[schemars(with = "[f32; 3]")]
    radii: Vec3,
    max_shift: f32,
    max_curvature: f32,
    max_jump: f32,
    passes: u16,
    #[serde(default)]
    protect: Vec<Region>,
    #[serde(default)]
    require_limits: bool,
}
impl Blend {
    pub(crate) fn run(&self, objects: &mut Objects) -> Result<Deformation> {
        let m = objects
            .get_mut(&self.object)
            .context("unknown blend object")?;
        let region = Region {
            center: self.center,
            radii: self.radii,
        };
        region.validate()?;
        ensure!(
            (1..=512).contains(&self.passes)
                && self.max_shift.is_finite()
                && self.max_shift > 0.
                && [self.max_curvature, self.max_jump]
                    .iter()
                    .all(|x| x.is_finite() && *x >= 0.),
            "invalid blend limits or passes"
        );
        let mut w = mobility(m, &self.protect)?;
        for (v, &p) in w.iter_mut().zip(&m.p) {
            *v *= region.weight(p);
        }
        let patch = Patch::new(m, w)?;
        let mut p = m.p.clone();
        let mut c = patch.curvature(&p);
        let mut best = patch.bends(&p, &c, self.max_curvature, self.max_jump);
        let before = json!(best);
        let mut steps = 0;
        let excess = |v: f32, limit: f32| v - v.clamp(-limit, limit);
        let mut next = p.clone();
        let mut delta = vec![Vec3::ZERO; p.len()];
        for _ in 0..self.passes {
            if best.loss == 0. {
                break;
            }
            for &i in &patch.active {
                let adjacent = &patch.neighbors[i];
                let diff = adjacent
                    .iter()
                    .map(|&j| excess(c.h[i] - c.h[j], self.max_jump))
                    .sum::<f32>()
                    / adjacent.len() as f32;
                let motion = c.scale[i] * (excess(c.h[i], self.max_curvature) + diff);
                delta[i] = c.normal[i] * motion * patch.weight[i];
            }
            let mut accepted = false;
            for step in [0.26, 0.13, 0.065, 0.0325, 0.01625, 0.008125] {
                for &i in &patch.active {
                    let move_by = (p[i] - m.p[i] + step * delta[i])
                        .clamp_length_max(self.max_shift * patch.weight[i]);
                    next[i] = m.p[i] + move_by;
                }
                if !patch.valid(&m.p, &next) {
                    continue;
                }
                let candidate = patch.curvature(&next);
                let score = patch.bends(&next, &candidate, self.max_curvature, self.max_jump);
                if score.loss < best.loss {
                    best = score;
                    c = candidate;
                    std::mem::swap(&mut p, &mut next);
                    steps += 1;
                    accepted = true;
                    break;
                }
            }
            if !accepted {
                break;
            }
        }
        let met = best.max_curvature <= self.max_curvature + 1e-5
            && best.max_jump <= self.max_jump + 1e-5;
        ensure!(
            !self.require_limits || met,
            "unmet curvature limits: {} at {}, jump {} at {}",
            best.max_curvature,
            best.worst_curvature_mm,
            best.max_jump,
            best.worst_jump_mm
        );
        commit(
            m,
            p,
            json!({"operation":"blend","object":self.object,"before":before,"after":best,"steps":steps,"limits_met":met}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Sphere;
    fn solid() -> Objects {
        let m = Sphere {
            center: Vec3::ZERO,
            radius: 5.,
            segments: 32,
            color: None,
        }
        .build(32)
        .unwrap();
        Objects::from([("hub".to_string(), m)])
    }

    #[test]
    fn blend_reduces_jump_with_fixed_boundary_and_atomic_limits() {
        let mut objects = solid();
        let m = objects.get_mut("hub").unwrap();
        let tip = m.p.iter().position(|p| p.z > 4.999).unwrap();
        m.p[tip].z += 0.55;
        m.mask[tip + 1] = 1.;
        m.marks.insert("lock".into(), (tip + 2) as u32);
        let original = m.p.clone();
        let mut blend:Blend=serde_json::from_value(json!({"object":"hub","center":[0,0,5],"radii":[4,4,4],"max_shift":0.3,"max_curvature":0.24,"max_jump":0.04,"passes":24,"require_limits":true})).unwrap();
        assert!(blend.run(&mut objects).is_err());
        assert_eq!(objects["hub"].p, original);
        blend.require_limits = false;
        let s = blend.run(&mut objects).unwrap();
        assert!(s.changed_vertices > 0 && s.max_move_mm <= 0.30001);
        let r = &s.shape_reports[0];
        assert!(r["after"]["loss"].as_f64().unwrap() < r["before"]["loss"].as_f64().unwrap());
        for (i, p) in original.iter().enumerate() {
            if i == tip + 1 || p.distance(Vec3::Z * 5.) >= 4. {
                assert_eq!(*p, objects["hub"].p[i]);
            }
        }
    }
    fn opt() -> Optimize {
        serde_json::from_value(json!({
            "object":"hub","passes":3,"curvature_weight":1,
            "controls":[{"name":"crown","center":[0,0,5],"radii":[4,4,4],"offset":[0,0,1]}],
            "views":[{"direction":[1,0,0],"outline_axis":[0,0,1],"outline":[[0,0,5.5]]},
            {"direction":[0,0,1],"light":[0,0,1],"samples":[{"at":[0,0,5.5],"depth":true,"shade":1.0,"shadow":true}]}]
        })).unwrap()
    }

    #[test]
    fn views_fit_depth_outline_and_light_without_moving_back() {
        let mut m = solid();
        let stats = opt().run(&mut m).unwrap();
        let r = &stats.shape_reports[0];
        assert_eq!(r["weights"]["crown"], 0.5);
        assert_eq!(r["after"]["views"][1]["shade"]["count"], 1);
        assert!(
            r["after"]["views"][1]["shade"]["peak"]
                .as_f64()
                .unwrap()
                .abs()
                < 0.01
        );
        assert!(stats.max_error_mm < 1e-5);
        assert_eq!(m["hub"].bounds()[0].z, -5.);
        assert_eq!(m["hub"].bounds()[1].z, 5.5);
    }
    #[test]
    fn missing_samples_do_not_improve_the_fit() {
        let mut m = solid();
        let before = m["hub"].p.clone();
        let op: Optimize = serde_json::from_value(json!({
            "object":"hub","passes":3,"curvature_weight":1,
            "controls":[{"name":"crown","center":[0,0,5],"radii":[4,4,4],"offset":[0,0,1]}],
            "views":[{"direction":[1,0,0],"outline_axis":[0,0,1],"outline":[[0,0,5.5]]},
            {"direction":[0,0,1],"light":[0,0,1],"samples":[{"at":[30,0,0],"shade":0.9}]}]
        }))
        .unwrap();
        assert!(op.run(&mut m).is_err());
        assert_eq!(before, m["hub"].p);
    }
}

mod search;
pub(crate) use search::Search;
#[derive(Serialize, Deserialize, schemars::JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Statistic {
    RmsJump,
    MaxJump,
    MaxCurvature,
    SignedPeakCurvature,
}
pub fn measure(m: &Mesh, a: &crate::selection::Area, stat: Statistic) -> Result<(f64, Value)> {
    let patch = Patch::new(
        m,
        m.p.iter()
            .enumerate()
            .map(|(i, &p)| a.weight(i, p))
            .collect(),
    )?;
    let b = patch.bends(&m.p, &patch.curvature(&m.p), 0., 0.);
    let v = match stat {
        Statistic::RmsJump => b.rms_jump,
        Statistic::MaxJump => b.max_jump as f64,
        Statistic::MaxCurvature => b.max_curvature as f64,
        Statistic::SignedPeakCurvature => b.signed_peak_curvature as f64,
    };
    Ok((v, json!(b)))
}
