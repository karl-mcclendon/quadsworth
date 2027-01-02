use super::{Grid, Objects, Sample};
use crate::{crossings::Guard, mesh::CLAY};
use anyhow::{Result, ensure};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Volume {
    name: String,
    cell: f32,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
    forms: Vec<Form>,
}
#[derive(schemars::JsonSchema, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Add,
    Cut,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    mode: Mode,
    #[schemars(with = "[f32; 3]")]
    center: Vec3,
    #[schemars(with = "[f32; 3]")]
    radii: Vec3,
    #[schemars(with = "Option<[f32; 3]>")]
    end: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    rotation_deg: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
    #[serde(default)]
    blend: f32,
}

struct Field {
    center: Vec3,
    rotation: Quat,
    inv: Vec3,
    axis: Vec3,
    len2: f32,
    color: Vec3,
    cut: bool,
    blend: f32,
}

impl Field {
    fn distance(&self, p: Vec3) -> f32 {
        let v = (self.rotation * (p - self.center)) * self.inv;
        let q = v - self.axis * (v.dot(self.axis) / self.len2).clamp(0., 1.);
        let r = q.length();
        (r - 1.)
            / if r < 1e-5 {
                self.inv.max_element()
            } else {
                (q * self.inv).length() / r
            }
    }
}
impl Volume {
    pub(crate) fn run(&self, objects: &mut Objects) -> Result<()> {
        ensure!(
            !self.name.is_empty() && !objects.contains_key(&self.name),
            "expected a new volume name"
        );
        ensure!(
            self.cell.is_finite() && self.cell > 0.,
            "invalid volume cell"
        );
        ensure!(
            (1..=256).contains(&self.forms.len()) && self.forms[0].mode == Mode::Add,
            "volume needs 1–256 forms starting with add"
        );
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        let mut forms = Vec::new();
        let mut padding = 0.;
        for (i, f) in self.forms.iter().enumerate() {
            let angle = f.rotation_deg.unwrap_or_default() * std::f32::consts::PI / 180.;
            let end = f.end.unwrap_or(f.center);
            let color = f.color.or(self.color).unwrap_or(CLAY);
            ensure!(
                f.center.is_finite()
                    && end.is_finite()
                    && angle.is_finite()
                    && f.radii.is_finite()
                    && f.radii.min_element() >= self.cell
                    && f.blend.is_finite()
                    && f.blend >= 0.
                    && color.is_finite()
                    && color.min_element() >= 0.
                    && color.max_element() <= 1.,
                "invalid volume form {i}, radii must be at least one cell"
            );
            let rot = Quat::from_euler(EulerRot::XYZ, angle.x, angle.y, angle.z);
            let inv = f.radii.recip();
            let axis = (rot.conjugate() * (end - f.center)) * inv;
            let cut = f.mode == Mode::Cut;
            if !cut {
                let extent = Vec3::from_array(
                    [Vec3::X, Vec3::Y, Vec3::Z].map(|v| ((rot.conjugate() * v) * f.radii).length()),
                );
                lo = lo.min(f.center.min(end) - extent);
                hi = hi.max(f.center.max(end) + extent);
                padding += f.blend / 6.;
            }
            forms.push(Field {
                center: f.center,
                rotation: rot.conjugate(),
                inv,
                axis,
                len2: axis.length_squared().max(1e-16),
                color,
                cut,
                blend: f.blend,
            });
        }
        let cell = self.cell;
        let margin = padding + 3.375 * cell;
        let origin = lo - margin;
        let size = ((hi + margin - origin) / cell).ceil() + 1.;
        ensure!(
            size.is_finite() && size.min_element() >= 4. && size.element_product() <= 24_000_000.,
            "volume grid exceeds 24M samples or invalid bounds"
        );
        let dims = size.to_array().map(|d| d as usize);
        let count = dims.iter().product::<usize>();
        ensure!(
            count <= 500_000_000 / forms.len(),
            "volume exceeds 500M field evaluations, split the recipe or increase cell"
        );
        let mut data = Vec::with_capacity(count);
        let mut changed = vec![false; forms.len()];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let p = origin + cell * Vec3::new(x as f32, y as f32, z as f32);
                    let mut s = Sample::empty(f32::INFINITY);
                    for (i, f) in forms.iter().enumerate() {
                        let sign = if f.cut { -1. } else { 1. };
                        let d = f.distance(p);
                        let inside = s.d < 0.;
                        s.d *= sign;
                        s = s
                            .combine(
                                Sample {
                                    d,
                                    color: f.color,
                                    mask: 0.,
                                },
                                f.blend,
                            )
                            .0;
                        s.d *= sign;
                        changed[i] |= inside != (s.d < 0.);
                    }
                    ensure!(s.d.is_finite(), "invalid volume sample");
                    data.push(s);
                }
            }
        }
        if let Some(i) = changed.iter().position(|c| !*c) {
            anyhow::bail!(
                "volume form {i} changes no occupied cells, check overlap and resolution"
            );
        }
        let mesh = Grid {
            origin,
            cell,
            dims,
            data,
            seam: Vec::new(),
        }
        .extract(None, cell)?;
        let (hits, at, _) = Guard::new(&mesh, 0.).self_hits();
        ensure!(hits == 0, "volume self-crossing near {at:?}, reduce cell");
        objects.insert(self.name.clone(), mesh);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bored_boss_has_an_open_tunnel() {
        let op: Volume = serde_json::from_str(
            r#"{"name":"hub","cell":0.3,"forms":[
            {"mode":"add","center":[0,0,0],"radii":[5,5,3]},
            {"mode":"add","center":[4,0,0],"end":[7,1,0],"radii":[2,2,2],"blend":0.8},
            {"mode":"cut","center":[0,0,-5],"end":[0,0,5],"radii":[1.6,1.6,1.6],"blend":0.5}]}"#,
        )
        .unwrap();
        let mut objs = Objects::new();
        op.run(&mut objs).unwrap();
        let m = &objs["hub"];
        assert_eq!(2 * m.p.len(), m.f.len());
        assert!(m.p.iter().all(|p| p.truncate().length() > 1.45));
    }
}
