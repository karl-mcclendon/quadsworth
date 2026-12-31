use crate::mesh::{Hit, Mesh, parse_vec};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, ValueEnum, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Brush {
    #[value(skip)]
    Grab,
    Inflate,
    #[value(skip)]
    Clay,
    Smooth,
    #[value(skip)]
    Flatten,
    #[value(skip)]
    Pinch,
    Crease,
    Mask,
    Unmask,
    Tint,
}

#[derive(Serialize, Deserialize, Args, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[group(id = "StrokeArgs")]
pub struct Stroke {
    #[arg(value_enum)]
    pub brush: Brush,
    #[arg(long)]
    pub object: Option<String>,
    #[arg(long, value_name = "LANDMARK|VIEW:X,Y")]
    pub at: String,
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
    #[arg(long)]
    pub to: Option<String>,
    #[arg(long, value_name = "MM")]
    pub radius: f32,
    #[arg(long, allow_hyphen_values = true)]
    pub amount: Option<f32>,
    #[arg(skip)]
    pub delta: Option<String>,
    #[arg(long)]
    #[serde(default)]
    pub mirror: bool,
    #[arg(long,value_parser=parse_vec,value_name="X,Y,Z",help="Scale brush reach independently on each axis")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<Vec3>,
    #[arg(long, value_name = "N", help = "Number of passes for smooth")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iterations: Option<u16>,
    #[arg(long,value_parser=parse_vec,value_name="R,G,B",help="Linear RGB target for tint")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Vec3>,
}

fn flip(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}
fn sample(p: Vec3, a: Hit, b: Hit, scale: Vec3) -> (Vec3, Vec3) {
    let v = b.point - a.point;
    let scaled = v / scale;
    let t =
        (((p - a.point) / scale).dot(scaled) / scaled.length_squared().max(1e-10)).clamp(0., 1.);
    (
        a.point + v * t,
        a.normal.lerp(b.normal, t).normalize_or_zero(),
    )
}

fn closest(p: Vec3, path: &[Hit], scale: Vec3) -> (Vec3, Vec3) {
    let mut result = (path[0].point, path[0].normal);
    let mut best = ((p - result.0) / scale).length_squared();
    for pair in path.windows(2) {
        let candidate = sample(p, pair[0], pair[1], scale);
        let d = ((p - candidate.0) / scale).length_squared();
        if d < best {
            result = candidate;
            best = d;
        }
    }
    result
}

impl Mesh {
    fn smooth(&mut self, active: &[(usize, f32)], iterations: u16) {
        let mut map = vec![usize::MAX; self.p.len()];
        for (slot, &(i, _)) in active.iter().enumerate() {
            map[i] = slot;
        }
        let mut rings = vec![Vec::new(); active.len()];
        for tri in &self.f {
            for (k, i) in tri.iter().enumerate() {
                let slot = map[*i as usize];
                if slot != usize::MAX {
                    rings[slot].extend([tri[(k + 1) % 3], tri[(k + 2) % 3]]);
                }
            }
        }
        let mut next = vec![Vec3::ZERO; active.len()];
        for _ in 0..iterations {
            for ((value, &(i, weight)), neighbors) in next.iter_mut().zip(active).zip(&rings) {
                let p = self.p[i];
                let delta = neighbors
                    .iter()
                    .map(|&j| self.p[j as usize] - p)
                    .sum::<Vec3>();
                *value = p + delta * (weight / neighbors.len().max(1) as f32);
            }
            for (&(i, _), &value) in active.iter().zip(&next) {
                self.p[i] = value;
            }
        }
    }
    pub fn stroke(&mut self, s: &Stroke) -> Result<()> {
        use Brush::*;
        ensure!(
            s.radius.is_finite() && s.radius > 0.,
            "radius must be positive"
        );
        let brush = s.brush;
        let scale = s.scale.unwrap_or(Vec3::ONE);
        let margin = scale * s.radius;
        ensure!(
            margin.min_element() > 0. && margin.is_finite(),
            "scale must give positive, finite radii"
        );
        let iterations = s.iterations.unwrap_or(1);
        ensure!(
            iterations > 0 && (s.iterations.is_none() || brush == Smooth),
            "iterations is a positive count for smooth only"
        );
        ensure!(
            s.color.is_some() == (brush == Tint),
            "--color is required for tint only"
        );
        if let Some(c) = s.color {
            ensure!(
                c.is_finite() && c.min_element() >= 0. && c.max_element() <= 1.,
                "expected linear RGB in [0,1]"
            );
        }
        let a = s.amount.unwrap_or(0.);
        let mut delta = Vec3::ZERO;
        if brush == Grab {
            ensure!(s.amount.is_none(), "grab takes --delta only");
            delta = parse_vec(s.delta.as_deref().context("grab requires --delta X,Y,Z")?)?;
        } else {
            ensure!(
                s.delta.is_none() && s.amount.is_some() && a.is_finite(),
                "expected --amount"
            );
            if matches!(brush, Smooth | Flatten | Pinch | Mask | Unmask | Tint) {
                ensure!((0.0..=1.).contains(&a), "amount must be in [0,1]");
            }
        }
        let normals = self.normals();
        let path = std::iter::once(&s.at)
            .chain(&s.via)
            .chain(&s.to)
            .map(|at| self.resolve(at, &normals))
            .collect::<Result<Vec<_>>>()?;
        let low = path.iter().map(|h| h.point).reduce(Vec3::min).unwrap() - margin;
        let high = path.iter().map(|h| h.point).reduce(Vec3::max).unwrap() + margin;
        let outside = |p: Vec3| p.cmplt(low).any() || p.cmpgt(high).any();
        let mut active = Vec::new();
        let mut touched = 0;
        for (i, point) in self.p.iter_mut().enumerate() {
            let mut p = *point;
            if outside(p) && (!s.mirror || outside(flip(p))) {
                continue;
            }
            let (mut center, mut axis) = closest(p, &path, scale);
            let mut reflected = false;
            if s.mirror {
                let (other, normal) = closest(flip(p), &path, scale);
                if ((flip(p) - other) / scale).length_squared()
                    < ((p - center) / scale).length_squared()
                {
                    p = flip(p);
                    center = other;
                    axis = normal;
                    reflected = true;
                }
            }
            let d = p - center;
            let r = (d / scale).length_squared() / (s.radius * s.radius);
            if r >= 1. {
                continue;
            }
            let falloff = (1. - r).powi(3);
            let mask = &mut self.mask[i];
            if matches!(brush, Mask | Unmask) {
                let new = if brush == Mask {
                    mask.max(a * falloff)
                } else {
                    *mask * (1. - falloff * a)
                };
                if new != *mask {
                    touched += 1;
                    *mask = new;
                }
                continue;
            }
            let weight = falloff * (1. - *mask);
            if weight == 0. {
                continue;
            }
            if brush == Smooth {
                active.push((i, a * weight));
                touched += 1;
                continue;
            }
            if let Some(c) = s.color {
                self.colors[i] = self.colors[i].lerp(c, a * weight);
                touched += 1;
                continue;
            }
            let height = d.dot(axis);
            let tangent = d - axis * height;
            let n = if reflected {
                flip(normals[i])
            } else {
                normals[i]
            };
            let mut shift = match brush {
                Grab => delta,
                Clay => axis * a,
                Inflate => n * a,
                Flatten => -axis * height * a,
                Pinch => -tangent * a,
                Crease => -n * a - tangent * (a.abs() / s.radius * 1.6).min(0.72),
                Smooth | Tint | Mask | Unmask => unreachable!(),
            };
            if reflected {
                shift = flip(shift);
            }
            if s.mirror {
                let x = point.x;
                let blend = (x.abs() / (0.4 * margin.x)).min(1.);
                let side = if center.x < 0. { -1. } else { 1. };
                if brush == Grab {
                    shift.x = delta.x * x.signum() * side * blend;
                } else if x.abs() < 1e-4 {
                    shift.x = 0.;
                }
            }
            *point += shift * weight;
            touched += 1;
        }
        ensure!(
            touched > 0,
            "no vertices affected, check mask, resolution and radius"
        );
        if brush == Smooth {
            self.smooth(&active, iterations);
        }
        if !matches!(brush, Mask | Unmask | Tint) {
            self.sphere = None;
        }
        self.check()
    }
}
