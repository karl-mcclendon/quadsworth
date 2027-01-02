use super::{Patch, Region, commit, mobility};
use crate::{
    mesh::{Deformation, Mesh},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Optimize {
    object: String,
    controls: Vec<Control>,
    passes: u8,
    curvature_weight: f32,
    views: Vec<View>,
    #[serde(default)]
    protect: Vec<Region>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    name: String,
    #[schemars(with = "[f32; 3]")]
    center: Vec3,
    #[schemars(with = "[f32; 3]")]
    radii: Vec3,
    #[schemars(with = "[f32; 3]")]
    offset: Vec3,
    #[serde(default)]
    mirror_x: bool,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    #[schemars(with = "[f32; 3]")]
    direction: Vec3,
    #[schemars(with = "Option<[f32; 3]>")]
    outline_axis: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    light: Option<Vec3>,
    #[serde(default)]
    #[schemars(with = "Vec<[f32; 3]>")]
    outline: Vec<Vec3>,
    #[serde(default)]
    samples: Vec<Sample>,
    outline_weight: Option<f32>,
    depth_weight: Option<f32>,
    shade_weight: Option<f32>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    #[schemars(with = "[f32; 3]")]
    at: Vec3,
    #[serde(default)]
    depth: bool,
    shade: Option<f32>,
    #[serde(default)]
    shadow: bool,
}

struct Probe<'a> {
    view: usize,
    at: Vec3,
    dir: Vec3,
    axis: Vec3,
    faces: Vec<[usize; 3]>,
    sample: Option<&'a Sample>,
}

fn ray(p: &[Vec3], ids: [usize; 3], at: Vec3, dir: Vec3) -> Option<(f32, Vec3)> {
    let [a, b, c] = ids.map(|i| p[i] - at);
    let ab = b - a;
    let ac = c - a;
    let n = ab.cross(ac);
    let denom = dir.dot(n);
    if denom.abs() < 1e-10 {
        return None;
    }
    let u = dir.dot(ac.cross(a)) / denom;
    let v = dir.dot(a.cross(ab)) / denom;
    let w = 1. - u - v;
    (u >= -1e-5 && v >= -1e-5 && w >= -1e-5).then(|| (a.dot(n) / denom, Vec3::new(w, u, v)))
}

impl Probe<'_> {
    fn outline(&self, p: &[Vec3]) -> Option<f32> {
        let up = self.dir.cross(self.axis);
        let mut best = f32::NEG_INFINITY;
        for &ids in &self.faces {
            let tri = ids.map(|i| p[i] - self.at);
            let h = tri.map(|q| q.dot(up));
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                if h[i] == 0. {
                    best = best.max(tri[i].dot(self.axis));
                }
                if (h[i] < 0.) != (h[j] < 0.) {
                    let t = h[i] / (h[i] - h[j]);
                    best = best.max(tri[i].lerp(tri[j], t).dot(self.axis));
                }
            }
        }
        best.is_finite().then_some(best)
    }
}

#[derive(Default, Serialize)]
struct Measure {
    sum: f64,
    count: usize,
    peak: f32,
    worst_at_mm: Vec3,
}
impl Measure {
    fn add(&mut self, at: Vec3, d: f32) {
        self.sum += (d as f64).powi(2);
        self.count += 1;
        if d.abs() > self.peak.abs() {
            self.peak = d;
            self.worst_at_mm = at;
        }
    }
    fn mean(&self) -> f64 {
        self.sum / self.count.max(1) as f64
    }
}
#[derive(Default, Serialize)]
struct Scores {
    outline_mm: Measure,
    depth_mm: Measure,
    shade: Measure,
}
#[derive(Serialize)]
struct Score {
    loss: f64,
    views: Vec<Scores>,
    curvature_rms_jump: f64,
}
struct Problem<'a> {
    op: &'a Optimize,
    mesh: &'a Mesh,
    patch: Patch,
    probes: Vec<Probe<'a>>,
    fields: Vec<Vec<(usize, Vec3)>>,
}

impl Problem<'_> {
    fn score(&self, p: &[Vec3]) -> Option<Score> {
        if !self.patch.valid(&self.mesh.p, p) {
            return None;
        }
        let mut views: Vec<_> = self.op.views.iter().map(|_| Scores::default()).collect();
        let c = self.patch.curvature(p);
        let bends = self.patch.bends(p, &c, 0., 0.);
        let mut normals = vec![Vec3::ZERO; p.len()];
        for &f in &self.mesh.f {
            let [i, j, k] = f.map(|v| v as usize);
            let n = (p[j] - p[i]).cross(p[k] - p[i]);
            for v in [i, j, k] {
                normals[v] += n;
            }
        }
        for probe in &self.probes {
            let scores = &mut views[probe.view];
            let view = &self.op.views[probe.view];
            let Some(s) = probe.sample else {
                scores.outline_mm.add(probe.at, probe.outline(p)?);
                continue;
            };
            let (d, bary, ids) = probe
                .faces
                .iter()
                .filter_map(|&ids| {
                    let (d, bary) = ray(p, ids, probe.at, probe.dir)?;
                    Some((d, bary, ids))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))?;
            if s.depth {
                scores.depth_mm.add(s.at, d);
            }
            if let Some(target) = s.shade {
                let light = view.light?.normalize();
                let mut n = Vec3::ZERO;
                for (i, w) in ids.into_iter().zip(bary.to_array()) {
                    n += normals[i].normalize_or_zero() * w;
                }
                let n = n.try_normalize()?;
                let mut shade = n.dot(light).max(0.);
                if s.shadow && shade > 0. {
                    let at = probe.at + probe.dir * d + n * 0.002;
                    if self.mesh.f.iter().any(|&f| {
                        ray(p, f.map(|v| v as usize), at, light).is_some_and(|(t, _)| t > 0.001)
                    }) {
                        shade = 0.;
                    }
                }
                scores.shade.add(s.at, shade - target);
            }
        }
        let mut loss = self.op.curvature_weight as f64 * bends.rms_jump.powi(2);
        for (v, s) in self.op.views.iter().zip(&views) {
            loss += v.outline_weight.unwrap_or(1.) as f64 * s.outline_mm.mean()
                + v.depth_weight.unwrap_or(1.) as f64 * s.depth_mm.mean()
                + v.shade_weight.unwrap_or(4.) as f64 * s.shade.mean();
        }
        loss.is_finite().then_some(Score {
            views,
            loss,
            curvature_rms_jump: bends.rms_jump,
        })
    }
    fn positions(&self, x: &[f32]) -> Vec<Vec3> {
        let mut p = self.mesh.p.clone();
        for (field, &weight) in self.fields.iter().zip(x) {
            for &(i, delta) in field {
                p[i] += weight * delta;
            }
        }
        p
    }
}

impl Optimize {
    fn prepare<'a>(&'a self, m: &'a Mesh) -> Result<Problem<'a>> {
        ensure!(
            (1..=16).contains(&self.passes)
                && (1..=32).contains(&self.controls.len())
                && (2..=16).contains(&self.views.len())
                && self.curvature_weight.is_finite()
                && self.curvature_weight > 0.,
            "expected 1–16 passes, 1–32 controls, 2–16 views, positive curvature weight"
        );
        let mobile = mobility(m, &self.protect)?;
        let mut weight = vec![0f32; m.p.len()];
        let mut reach = vec![0f32; m.p.len()];
        let mut names = BTreeSet::new();
        let mut fields = Vec::new();
        for ctrl in &self.controls {
            let region = Region {
                center: ctrl.center,
                radii: ctrl.radii,
            };
            region.validate()?;
            ensure!(
                !ctrl.name.trim().is_empty()
                    && names.insert(&ctrl.name)
                    && ctrl.offset.try_normalize().is_some(),
                "expected uniquely named controls with nonzero offsets"
            );
            let mut field = Vec::new();
            for (i, &p) in m.p.iter().enumerate() {
                let w = region.weight(p);
                let reflected = Vec3::new(-1., 1., 1.);
                let r = if ctrl.mirror_x {
                    region.weight(p * reflected)
                } else {
                    0.
                };
                let strength = w.max(r) * mobile[i];
                if strength == 0. {
                    continue;
                }
                let delta = ctrl.offset * Vec3::new((w - r) / (w + r), 1., 1.) * strength;
                if delta == Vec3::ZERO {
                    continue;
                }
                weight[i] = weight[i].max(strength);
                reach[i] += delta.length();
                field.push((i, delta));
            }
            ensure!(!field.is_empty(), "empty control {}", ctrl.name);
            fields.push(field);
        }
        let patch = Patch::new(m, weight)?;
        let mut probes = Vec::new();
        let mut shaded = false;
        let mut silhouette = false;
        let mut directions: Vec<Vec3> = Vec::new();
        for (view, v) in self.views.iter().enumerate() {
            let dir = v
                .direction
                .try_normalize()
                .context("invalid view direction")?;
            ensure!(
                !directions.iter().any(|d| d.dot(dir) > 0.99999),
                "duplicate view direction"
            );
            directions.push(dir);
            ensure!(
                !v.outline.is_empty() || !v.samples.is_empty(),
                "empty view {view}"
            );
            ensure!(
                [v.outline_weight, v.depth_weight, v.shade_weight]
                    .into_iter()
                    .flatten()
                    .all(|w| w.is_finite() && w > 0.),
                "weights must be finite and positive"
            );
            let axis = if v.outline.is_empty() {
                dir.any_orthonormal_vector()
            } else {
                silhouette = true;
                let a = v.outline_axis.context("missing outline_axis")?;
                (a - dir * dir.dot(a))
                    .try_normalize()
                    .context("outline_axis parallel to direction")?
            };
            for &at in &v.outline {
                probes.push(Probe {
                    at,
                    view,
                    dir,
                    axis,
                    faces: Vec::new(),
                    sample: None,
                });
            }
            for s in &v.samples {
                ensure!(s.depth || s.shade.is_some(), "empty sample");
                ensure!(!s.shadow || s.shade.is_some(), "shadow requires shade");
                if let Some(t) = s.shade {
                    shaded = true;
                    ensure!(
                        (0.0..=1.).contains(&t) && v.light.and_then(Vec3::try_normalize).is_some(),
                        "shade requires a unit-range target and light direction"
                    );
                }
                probes.push(Probe {
                    at: s.at,
                    view,
                    dir,
                    axis,
                    faces: Vec::new(),
                    sample: Some(s),
                });
            }
        }
        ensure!(
            shaded && silhouette && probes.len() <= 512,
            "optimization needs shading and outline targets, up to 512 probes"
        );
        for probe in &mut probes {
            ensure!(probe.at.is_finite(), "invalid probe");
            let up = probe.dir.cross(probe.axis);
            for &f in &m.f {
                let ids = f.map(|i| i as usize);
                let intersects = |axis: Vec3| {
                    let d = ids.map(|i| (m.p[i] - probe.at).dot(axis));
                    let r = ids.map(|i| reach[i] + 1e-4);
                    (0..3).any(|k| d[k] <= r[k]) && (0..3).any(|k| d[k] >= -r[k])
                };
                if intersects(up) && (probe.sample.is_none() || intersects(probe.axis)) {
                    probe.faces.push(ids);
                }
            }
            ensure!(
                !probe.faces.is_empty(),
                "no faces visible at {} in view {}",
                probe.at,
                probe.view
            );
        }
        Ok(Problem {
            op: self,
            mesh: m,
            patch,
            probes,
            fields,
        })
    }
    pub(crate) fn run(&self, objects: &mut Objects) -> Result<Deformation> {
        let m = objects
            .get_mut(&self.object)
            .context("unknown optimize object")?;
        let problem = self.prepare(m)?;
        let mut best = problem
            .score(&m.p)
            .context("missing baseline sample or invalid surface")?;
        let initial = json!(best);
        let mut x = vec![0.; self.controls.len()];
        let mut tested = 0;
        let mut rejected = 0;
        for pass in 0..self.passes {
            let step = 0.5f32.powi(pass as i32);
            for i in 0..x.len() {
                let current = x[i];
                let mut chosen = current;
                for sign in [-1., 1.] {
                    x[i] = (current + sign * step).clamp(-1., 1.);
                    if x[i] == current {
                        continue;
                    }
                    let p = problem.positions(&x);
                    tested += 1;
                    let Some(next) = problem.score(&p) else {
                        rejected += 1;
                        continue;
                    };
                    if next.loss < best.loss {
                        best = next;
                        chosen = x[i];
                    }
                }
                x[i] = chosen;
            }
        }
        let p = problem.positions(&x);
        let weights: std::collections::BTreeMap<_, _> =
            self.controls.iter().map(|c| &c.name).zip(x).collect();
        let error = best
            .views
            .iter()
            .map(|v| v.outline_mm.peak.abs().max(v.depth_mm.peak.abs()))
            .fold(0., f32::max);
        let mut stats = commit(
            m,
            p,
            json!({"operation":"optimize","object":self.object,"before":initial,"after":best,"weights":weights,"tested":tested,"rejected":rejected}),
        )?;
        stats.max_error_mm = error as f64;
        Ok(stats)
    }
}
