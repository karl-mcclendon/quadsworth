use crate::{mesh::Deformation, scene::Objects, selection::Selection};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Field {
    selection: Selection,
    #[serde(default)]
    protect: Vec<Selection>,
    grid: Option<Grid>,
    #[serde(default)]
    lobes: Vec<Lobe>,
    #[serde(default)]
    mirror_x: bool,
    direction: Option<[f32; 3]>,
    max_shift_mm: f32,
    color: Option<[f32; 3]>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Grid {
    u: [f32; 3],
    v: [f32; 3],
    samples: Vec<Vec<f32>>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Lobe {
    center_mm: [f32; 3],
    radii_mm: [f32; 3],
    amplitude: f32,
}
fn cubic(n: usize, t: f32, f: impl Fn(usize) -> f32) -> f32 {
    let d = (t * 0.5 + 0.5).clamp(0., 1.) * (n - 1) as f32;
    let i = (d as usize).min(n - 2);
    let x = d - i as f32;
    let (b, c) = (f(i), f(i + 1));
    let a = if i == 0 { 2. * b - c } else { f(i - 1) };
    let e = if i + 2 == n { 2. * c - b } else { f(i + 2) };
    b + 0.5 * x * (c - a + x * (2. * a - 5. * b + 4. * c - e + x * (3. * (b - c) + e - a)))
}
impl Grid {
    fn axes(&self) -> Result<(Vec3, Vec3)> {
        ensure!(
            (2..=1024).contains(&self.samples.len())
                && (2..=1024).contains(&self.samples[0].len())
                && self
                    .samples
                    .iter()
                    .all(|r| r.len() == self.samples[0].len() && r.iter().all(|v| v.is_finite())),
            "expected rectangular finite grid, 2–1024 samples per axis"
        );
        let u = Vec3::from(self.u)
            .try_normalize()
            .context("invalid grid u")?;
        let v = Vec3::from(self.v)
            .try_normalize()
            .context("invalid grid v")?;
        ensure!(u.dot(v).abs() < 1e-4, "grid axes must be orthogonal");
        Ok((u, v))
    }
    fn value(&self, u: f32, v: f32) -> f32 {
        cubic(self.samples.len(), v, |j| {
            cubic(self.samples[j].len(), u, |i| self.samples[j][i])
        })
    }
}
impl Field {
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        let area = self.selection.area(parts)?;
        let mut w = area.weights(parts, &self.protect)?;
        let axes = self.grid.as_ref().map(Grid::axes).transpose()?;
        ensure!(self.grid.is_some() || !self.lobes.is_empty(), "empty field");
        ensure!(
            self.lobes.len() <= 4096
                && self.lobes.iter().all(|l| l.amplitude.is_finite()
                    && Vec3::from(l.center_mm).is_finite()
                    && l.radii_mm.iter().all(|&v| v > 0. && v.is_finite())),
            "invalid field lobes"
        );
        let direction = self
            .direction
            .map(|v| {
                Vec3::from(v)
                    .try_normalize()
                    .context("invalid field direction")
            })
            .transpose()?;
        let color = self.color.map(Vec3::from);
        ensure!(
            color.is_none_or(|c| c.is_finite() && c.min_element() >= 0. && c.max_element() <= 1.)
                && self.max_shift_mm.is_finite()
                && self.max_shift_mm >= 0.
                && (color.is_some() || self.max_shift_mm > 0.),
            "invalid field bounds or color"
        );
        let flip = Vec3::new(-1., 1., 1.);
        if self.mirror_x {
            ensure!(
                area.spatial(),
                "supply separate mirrored surface selections"
            );
            let mut other = area.clone();
            other.center *= flip;
            for (v, b) in w.iter_mut().zip(other.weights(parts, &self.protect)?) {
                *v = v.max(b);
            }
        }
        let m = parts.get_mut(&area.object).unwrap();
        let normals = m.normals();
        let mut p = m.p.clone();
        let mut colors = m.colors.clone();
        let mut tinted = 0;
        let mut clipped = 0;
        for (i, point) in p.iter_mut().enumerate() {
            if w[i] == 0. {
                continue;
            }
            let reflected = self.mirror_x && point.x * area.center.x < 0.;
            let q = if reflected { *point * flip } else { *point };
            let uv = (q - area.center) / area.radius;
            let mut z = self
                .grid
                .as_ref()
                .zip(axes)
                .map_or(0., |(g, (u, v))| g.value(uv.dot(u), uv.dot(v)));
            for l in &self.lobes {
                let d = (q - Vec3::from(l.center_mm)) / Vec3::from(l.radii_mm);
                z += l.amplitude * (-0.5 * d.length_squared()).exp();
            }
            ensure!(z.is_finite(), "field overflow");
            if let Some(c) = color {
                let new = colors[i].lerp(c, z.clamp(0., 1.) * w[i]);
                tinted += usize::from(new != colors[i]);
                colors[i] = new;
            } else {
                clipped += usize::from(z.abs() > self.max_shift_mm);
                let axis = direction.map_or(normals[i], |v| if reflected { v * flip } else { v });
                *point += axis * z.clamp(-self.max_shift_mm, self.max_shift_mm) * w[i];
            }
        }
        let stats = crate::shape::commit(
            m,
            p,
            json!({"operation":"field","object":area.object,"tinted_vertices":tinted,"clamped_vertices":clipped}),
        )?;
        m.colors = colors;
        Ok(stats)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ramp() {
        for i in 0..101 {
            let t = i as f32 / 50. - 1.;
            assert!((cubic(5, t, |k| k as f32) - 2. * (t + 1.)).abs() < 1e-5);
        }
    }
}
