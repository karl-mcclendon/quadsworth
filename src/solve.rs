use crate::mesh::{Mesh, parse_vec};
use anyhow::{Result, ensure};
use clap::Args;
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize, Args)]
#[serde(deny_unknown_fields)]
#[group(id = "SolveArgs")]
pub struct Solve {
    #[arg(long)]
    pub object: Option<String>,
    #[arg(long, value_parser=parse_vec, value_name="X,Y,Z", help="Extent of influence in millimeters")]
    support: Vec3,
    #[arg(long)]
    #[serde(default)]
    mirror: bool,
    #[arg(long = "pin", value_name = "POINT")]
    #[serde(default)]
    pins: Vec<String>,
    #[arg(required=true, value_parser=parse_constraint, value_name="JSON", help=r#"One or more constraints, e.g. '{"at":"tip","relative_to":"rim","z":4}'"#)]
    constraints: Vec<Constraint>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Constraint {
    at: String,
    relative_to: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
}

fn parse_constraint(text: &str) -> Result<Constraint> {
    Ok(serde_json::from_str(text)?)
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
    pub fn run(&self, mesh: &mut Mesh) -> Result<crate::mesh::Deformation> {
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
        let free = |i: usize| 1. - mesh.mask[i] as f64;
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
