use super::*;
use crate::mesh::Mesh;
use glam::DVec3;
use std::collections::BTreeSet;
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Probe {
    name: String,
    object: String,
    center_mm: [f32; 3],
    axis: [f32; 3],
    half_length_mm: f32,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Attachment {
    name: String,
    joint: String,
    selection: Selection,
}
pub(super) fn validate(
    recipe: &Recipe,
    parts: &Objects,
    ids: &BTreeMap<String, usize>,
) -> Result<()> {
    let mut names = BTreeSet::new();
    for p in &recipe.probes {
        ensure!(
            !p.name.trim().is_empty()
                && names.insert(&p.name)
                && parts.contains_key(&p.object)
                && Vec3::from(p.center_mm).is_finite()
                && Vec3::from(p.axis).try_normalize().is_some()
                && p.half_length_mm > 0.
                && p.half_length_mm.is_finite(),
            "invalid section {}",
            p.name
        )
    }
    for a in &recipe.attachments {
        let area = a.selection.area(parts)?;
        ensure!(
            !a.name.trim().is_empty()
                && names.insert(&a.name)
                && ids.contains_key(&a.joint)
                && parts[&area.object]
                    .p
                    .iter()
                    .enumerate()
                    .any(|(i, &p)| area.weight(i, p) > 0.),
            "invalid attachment {}",
            a.name
        );
    }
    Ok(())
}
#[derive(Clone, Copy)]
struct Point {
    p: DVec3,
    z: f64,
}
fn clip(poly: &[Point], cut: f64, sign: f64) -> Vec<Point> {
    let mut out = Vec::new();
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        if (a.z - cut) * sign >= 0. {
            out.push(a)
        }
        if (a.z - cut) * (b.z - cut) < 0. {
            out.push(Point {
                p: a.p.lerp(b.p, (cut - a.z) / (b.z - a.z)),
                z: cut,
            })
        }
    }
    out
}
#[derive(Default)]
struct Ring {
    edges: Vec<(DVec3, DVec3)>,
}
impl Ring {
    fn collect(&mut self, poly: &[Point], cut: f64) {
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            if a.z == cut && b.z == cut && a.p != b.p {
                self.edges.push((b.p, a.p))
            }
        }
    }
    fn center(&self) -> DVec3 {
        self.edges.iter().map(|(a, _)| *a).sum::<DVec3>() / self.edges.len().max(1) as f64
    }
    fn area(&self) -> f64 {
        self.edges
            .iter()
            .map(|(a, b)| a.cross(*b))
            .sum::<DVec3>()
            .length()
            * 0.5
    }
    fn volume6(&self) -> f64 {
        let c = self.center();
        self.edges.iter().map(|(a, b)| c.dot(a.cross(*b))).sum()
    }
}
impl Probe {
    fn sample(&self, m: &Mesh, posed: &Mesh) -> (Option<f64>, Option<f64>) {
        let u = Vec3::from(self.axis).normalize().as_dvec3();
        let center = Vec3::from(self.center_mm).as_dvec3();
        let h = self.half_length_mm as f64;
        let mut lo = Ring::default();
        let mut hi = Ring::default();
        let mut mid = Ring::default();
        let mut volume = 0.;
        let mut edges = BTreeMap::new();
        let origin = posed.p.first().copied().unwrap_or_default().as_dvec3();
        for f in &m.f {
            let tri = f.map(|i| Point {
                p: posed.p[i as usize].as_dvec3() - origin,
                z: (m.p[i as usize].as_dvec3() - center).dot(u),
            });
            if tri.iter().all(|v| v.z >= h) || tri.iter().all(|v| v.z <= -h) {
                continue;
            }
            for i in 0..3 {
                let j = (i + 1) % 3;
                if tri[i].z.max(tri[j].z) <= -h || tri[i].z.min(tri[j].z) >= h {
                    continue;
                }
                let (a, b) = (f[i], f[j]);
                let pair = edges.entry((a.min(b), a.max(b))).or_insert((0, 0));
                pair.0 += 1;
                pair.1 += if a < b { 1 } else { -1 };
            }
            let band = clip(&clip(&tri, -h, 1.), h, -1.);
            for i in 2..band.len() {
                volume += band[0].p.dot(band[i - 1].p.cross(band[i].p))
            }
            lo.collect(&band, -h);
            hi.collect(&band, h);
            if tri.iter().any(|p| p.z < 0.) {
                mid.collect(&clip(&tri, 0., -1.), 0.)
            }
        }
        let closed = !edges.is_empty() && edges.values().all(|pair| *pair == (2, 0));
        let area = (closed && !mid.edges.is_empty()).then(|| mid.area());
        let vol = closed.then(|| (volume + lo.volume6() + hi.volume6()).abs() / 6.);
        (area, vol)
    }
}
fn change(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    Some(b? / a.filter(|&x| x > 1e-9)? - 1.)
}
impl Rig {
    pub(super) fn probes(&self, rest: &Objects, posed: &Objects) -> Value {
        let mut out = BTreeMap::new();
        for p in &self.data.recipe.probes {
            let m = &rest[&p.object];
            let (a, v) = p.sample(m, m);
            let (b, w) = p.sample(m, &posed[&p.object]);
            out.insert(&p.name,json!({"rest_area_mm2":a,"area_mm2":b,"area_change":change(a,b),"rest_volume_mm3":v,"volume_mm3":w,"volume_change":change(v,w),"object":p.object}));
        }
        json!(out)
    }
    pub(super) fn attachments(
        &self,
        rest: &Objects,
        posed: &Objects,
        pose: &Pose,
    ) -> Result<Value> {
        let mut out = BTreeMap::new();
        let frames = self.transforms(pose);
        for a in &self.data.recipe.attachments {
            let region = a.selection.area(rest)?;
            let idx = self
                .data
                .recipe
                .joints
                .iter()
                .position(|j| j.name == a.joint)
                .context("attachment joint")?;
            let drift = rest[&region.object]
                .p
                .iter()
                .zip(&posed[&region.object].p)
                .enumerate()
                .filter(|(i, (p, _))| region.weight(*i, **p) > 0.)
                .map(|(_, (&p, &q))| frames[idx].transform_point3(p).distance(q))
                .fold(0., f32::max);
            out.insert(
                &a.name,
                json!({"joint":a.joint,"drift_mm":drift,"selection":a.selection}),
            );
        }
        Ok(json!(out))
    }
}
