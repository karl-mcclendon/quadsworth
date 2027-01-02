use anyhow::{Result, ensure};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(schemars::JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Solve {
    pub object: Option<String>,
    #[schemars(with = "[f32; 3]")]
    support: Vec3,
    #[serde(default)]
    mirror: bool,
    #[serde(default)]
    pins: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection: Option<crate::selection::Selection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    protect: Vec<crate::selection::Selection>,
    constraints: Vec<Constraint>,
}

#[derive(schemars::JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Constraint {
    at: String,
    relative_to: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
}

struct Equation {
    at: usize,
    reference: Option<usize>,
    target: [Option<f64>; 3],
}

impl Equation {
    fn terms(&self) -> impl Iterator<Item = (usize, f64)> {
        std::iter::once((self.at, 1.)).chain(self.reference.map(|i| (i, -1.)))
    }

    fn value(&self, points: &[Vec3], axis: usize) -> f64 {
        self.terms().map(|(i, w)| w * points[i][axis] as f64).sum()
    }
}

fn kernel(d: DVec3) -> f64 {
    let r2 = d.length_squared();
    if r2 >= 1. {
        return 0.;
    }
    let r = r2.sqrt();
    (1. - r).powi(4) * (4. * r + 1.)
}

const REFLECT: DVec3 = DVec3::new(-1., 1., 1.);

fn linear(mut rows: Vec<Vec<f64>>) -> Result<Vec<f64>> {
    let n = rows.len();
    let mut pivots = Vec::new();
    for col in 0..n {
        let rank = pivots.len();
        let pivot = (rank..n)
            .max_by(|&a, &b| rows[a][col].abs().total_cmp(&rows[b][col].abs()))
            .unwrap();
        if rows[pivot][col].abs() < 1e-11 {
            continue;
        }
        rows.swap(rank, pivot);
        let (top, bottom) = rows.split_at_mut(rank + 1);
        let row = &top[rank];
        for next in bottom {
            let factor = next[col] / row[col];
            for j in col..=n {
                next[j] -= factor * row[j];
            }
        }
        pivots.push(col);
    }
    ensure!(
        rows[pivots.len()..].iter().all(|r| r[n].abs() < 1e-5),
        "incompatible constraints, pins, masks or symmetry"
    );
    let mut weights = vec![0.; n];
    for (i, &col) in pivots.iter().enumerate().rev() {
        let row = &rows[i];
        let rest: f64 = (col + 1..n).map(|j| row[j] * weights[j]).sum();
        weights[col] = (row[n] - rest) / row[col];
    }
    Ok(weights)
}

impl Solve {
    pub fn run(&self, parts: &mut crate::scene::Objects) -> Result<crate::mesh::Deformation> {
        let active = self.selection.as_ref().map(|s| s.area(parts)).transpose()?;
        let name = self.object.as_deref().unwrap_or_else(|| {
            if parts.len() == 1 {
                parts.keys().next().unwrap()
            } else {
                "base"
            }
        });
        let weights = crate::selection::mobility(parts, name, active.as_ref(), &self.protect)?;
        let mesh = crate::scene::select(parts, self.object.as_deref())?;
        ensure!(
            self.support.is_finite() && self.support.min_element() > 0.,
            "support must be positive"
        );
        ensure!(
            !self.constraints.is_empty() && self.constraints.len() + self.pins.len() <= 256,
            "expected constraints and at most 256 entries including pins"
        );
        let mut anchors = mesh.anchors();
        let mut equations = Vec::new();
        for c in &self.constraints {
            let target = [c.x, c.y, c.z];
            ensure!(
                target.iter().any(Option::is_some)
                    && target.iter().flatten().all(|v| v.is_finite()),
                "supply at least one finite x, y or z coordinate for {}",
                c.at
            );
            equations.push(Equation {
                at: anchors(&c.at)?,
                reference: c.relative_to.as_deref().map(&mut anchors).transpose()?,
                target,
            });
        }
        for pin in &self.pins {
            let at = anchors(pin)?;
            equations.push(Equation {
                at,
                reference: None,
                target: mesh.p[at].to_array().map(|x| Some(x as f64)),
            });
        }
        drop(anchors);
        let scale = self.support.as_dvec3().recip();
        let point = |i: usize| mesh.p[i].as_dvec3() * scale;
        let free = |i: usize| weights[i] as f64;
        let mut coefficients = BTreeMap::<usize, DVec3>::new();
        for axis in 0..3 {
            let active: Vec<_> = equations
                .iter()
                .filter(|e| e.target[axis].is_some())
                .collect();
            let mut matrix = Vec::new();
            for a in &active {
                let mut row = Vec::new();
                for b in &active {
                    let mut k = 0.;
                    for (i, w) in a.terms() {
                        for (j, v) in b.terms() {
                            let (p, q) = (point(i), point(j));
                            let mut value = kernel(p - q);
                            if self.mirror {
                                value += REFLECT[axis] * kernel(p - REFLECT * q);
                            }
                            k += w * v * free(i) * free(j) * value;
                        }
                    }
                    row.push(k);
                }
                row.push(a.target[axis].unwrap() - a.value(&mesh.p, axis));
                matrix.push(row);
            }
            for (eq, weight) in active.iter().zip(linear(matrix)?) {
                for (i, w) in eq.terms() {
                    coefficients.entry(i).or_default()[axis] += weight * w * free(i);
                }
            }
        }
        let centers: Vec<_> = coefficients
            .into_iter()
            .map(|(i, v)| (point(i), v))
            .collect();
        let mut points = mesh.p.clone();
        for (i, p) in points.iter_mut().enumerate() {
            let q = point(i);
            let mut delta = DVec3::ZERO;
            for &(center, weight) in &centers {
                delta += weight * kernel(q - center);
                if self.mirror {
                    delta += REFLECT * weight * kernel(q - REFLECT * center);
                }
            }
            *p = (p.as_dvec3() + free(i) * delta).as_vec3();
        }
        let mut max_error = 0_f64;
        for eq in &equations {
            for (axis, t) in eq.target.iter().enumerate() {
                if let Some(target) = t {
                    let error = (eq.value(&points, axis) - target).abs();
                    max_error = max_error.max(error);
                    ensure!(
                        error <= 0.0001,
                        "constraint residual {error} mm exceeds tolerance"
                    );
                }
            }
        }
        let mut stats = mesh.deform(points)?;
        stats.max_error_mm = max_error;
        Ok(stats)
    }
}
