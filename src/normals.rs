use crate::mesh::Mesh;
use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub crease_deg: f32,
    pub area_weight: f32,
    #[schemars(with = "Option<[f32; 3]>")]
    pub center_mm: Option<Vec3>,
    pub radius_mm: Option<f32>,
}
impl Finish {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (0.0..=180.).contains(&self.crease_deg)
                && (0.0..=1.).contains(&self.area_weight)
                && self.center_mm.is_some() == self.radius_mm.is_some()
                && self.radius_mm.is_none_or(|r| r.is_finite() && r > 0.),
            "invalid crease, weight or shading region"
        );
        Ok(())
    }
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}

impl Mesh {
    pub(crate) fn render_split(&self) -> Cow<'_, Self> {
        let Some(rule) = &self.finish else {
            return Cow::Borrowed(self);
        };
        let mut groups: Vec<_> = (0..3 * self.f.len()).collect();
        let mut edges = BTreeMap::<(u32, u32), (usize, usize)>::new();
        let mut sums = Vec::new();
        let mut face_normals: Vec<Vec3> = vec![];
        let threshold = rule.crease_deg.to_radians().cos();
        for (i, t) in self.f.iter().enumerate() {
            let p = t.map(|v| self.p[v as usize]);
            let cross = (p[1] - p[0]).cross(p[2] - p[0]);
            let n = cross.normalize_or_zero();
            face_normals.push(n);
            for k in 0..3 {
                let j = (k + 1) % 3;
                let angle = (p[j] - p[k]).angle_between(p[(k + 2) % 3] - p[k]);
                sums.push(n * angle * cross.length().powf(rule.area_weight));
                if let Some((f, l)) = edges.remove(&(t[j], t[k])) {
                    if n.dot(face_normals[f]) >= threshold {
                        for (a, b) in [(3 * i + k, 3 * f + (l + 1) % 3), (3 * i + j, 3 * f + l)] {
                            let u = root(&mut groups, a);
                            let v = root(&mut groups, b);
                            if u != v {
                                groups[v] = u;
                            }
                        }
                    }
                } else {
                    edges.insert((t[k], t[j]), (i, k));
                }
            }
        }
        let mut acc = vec![Vec3::ZERO; groups.len()];
        for (i, val) in sums.into_iter().enumerate() {
            let r = root(&mut groups, i);
            acc[r] += val;
        }
        let mut out = self.clone();
        out.finish = None;
        let mut normals = self.shading_normals();
        let mut used = vec![false; self.p.len()];
        let mut remap = BTreeMap::new();
        for (f, t) in out.f.iter_mut().enumerate() {
            for (k, v) in t.iter_mut().enumerate() {
                let a = *v as usize;
                if rule
                    .center_mm
                    .is_some_and(|c| c.distance(self.p[a]) > rule.radius_mm.unwrap())
                {
                    continue;
                }
                let r = root(&mut groups, 3 * f + k);
                let n = acc[r].normalize_or_zero();
                let n = if n.dot(face_normals[f]) > 0.0 {
                    n
                } else {
                    face_normals[f]
                };
                *v = *remap
                    .entry((a, n.to_array().map(f32::to_bits)))
                    .or_insert_with(|| {
                        if !used[a] {
                            used[a] = true;
                            normals[a] = n;
                            return a as u32;
                        }
                        out.p.push(self.p[a]);
                        out.colors.push(self.colors[a]);
                        out.mask.push(self.mask[a]);
                        normals.push(n);
                        (out.p.len() - 1) as u32
                    });
            }
        }
        out.shading = Some((out.geometry_hash(), normals));
        Cow::Owned(out)
    }
}
