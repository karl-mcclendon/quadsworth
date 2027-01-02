use crate::{
    mesh::Mesh,
    surface::{Loft, Sweep},
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Parametric {
    pub name: String,
    color: [f32; 3],
    #[serde(default)]
    parameters: BTreeMap<String, f32>,
    #[serde(default)]
    closed: bool,
    shape: Shape,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Shape {
    Surface {
        samples: [usize; 2],
        xyz: [Expr; 3],
        #[serde(default)]
        caps: bool,
        #[serde(default)]
        flip: bool,
    },
    Curve {
        samples: usize,
        segments: usize,
        up: [f32; 3],
        xyz: [Expr; 3],
        radii: [Expr; 2],
    },
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Expr {
    Number(f32),
    Name(String),
    Op(Op),
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Op {
    Add(Vec<Expr>),
    Mul(Vec<Expr>),
    Sin(Box<Expr>),
    Cos(Box<Expr>),
}
impl Parametric {
    pub fn build(&self) -> Result<Mesh> {
        ensure!(
            self.parameters
                .iter()
                .all(|(k, v)| !matches!(k.as_str(), "" | "u" | "v" | "tau") && v.is_finite()),
            "empty, reserved or invalid parameter"
        );
        let mut budget = 64_000_000usize;
        let mut sample = |list: &[Expr], u: f32, v: f32| -> Result<Vec<f32>> {
            list.iter()
                .map(|x| self.eval(x, u, v, &mut budget))
                .collect()
        };
        let t = |i: usize, n: usize| i as f32 / (if self.closed { n } else { n - 1 }) as f32;
        let name = self.name.clone();
        let color = self.color.into();
        let closed = self.closed;
        match &self.shape {
            Shape::Surface {
                samples: [nx, ny],
                xyz,
                caps,
                flip,
            } => {
                ensure!(
                    *nx >= 2 && *ny >= 2 && nx.saturating_mul(*ny) <= 2_000_000,
                    "expected 2 or more samples per axis and at most 2M points"
                );
                let mut rows = Vec::with_capacity(*ny);
                for j in 0..*ny {
                    let mut row = Vec::with_capacity(*nx);
                    for i in 0..*nx {
                        let p = sample(xyz, t(i, *nx), j as f32 / (*ny - 1) as f32)?;
                        row.push(Vec3::from_slice(&p));
                    }
                    rows.push(row)
                }
                Loft {
                    name,
                    color,
                    rows,
                    steps: 1,
                    around: 1,
                    caps: *caps,
                    closed,
                    flip: *flip,
                }
                .build()
            }
            Shape::Curve {
                samples: n,
                segments,
                up,
                xyz,
                radii,
            } => {
                ensure!(
                    (2..=100_000).contains(n) && n.saturating_mul(*segments) <= 2_000_000,
                    "invalid curve resolution"
                );
                let mut path = Vec::with_capacity(*n);
                for i in 0..*n {
                    let p = sample(xyz, t(i, *n), 0.)?;
                    let r = sample(radii, t(i, *n), 0.)?;
                    path.push([p[0], p[1], p[2], r[0], r[1]]);
                }
                Sweep {
                    name,
                    color,
                    path,
                    segments: *segments,
                    steps: 1,
                    up: (*up).into(),
                    closed,
                }
                .build()
            }
        }
    }
    fn eval(&self, e: &Expr, u: f32, v: f32, budget: &mut usize) -> Result<f32> {
        *budget = budget
            .checked_sub(1)
            .context("expression exceeds evaluation budget")?;
        let mut sub = |x: &Expr| self.eval(x, u, v, budget);
        let val = match e {
            Expr::Number(n) => *n,
            Expr::Name(s) => match s.as_str() {
                "u" => u,
                "v" => v,
                "tau" => std::f32::consts::TAU,
                _ => *self
                    .parameters
                    .get(s)
                    .with_context(|| format!("unknown parameter {s}"))?,
            },
            Expr::Op(Op::Add(items)) => items.iter().map(sub).sum::<Result<f32>>()?,
            Expr::Op(Op::Mul(items)) => items.iter().map(sub).product::<Result<f32>>()?,
            Expr::Op(Op::Sin(arg)) => sub(arg)?.sin(),
            Expr::Op(Op::Cos(arg)) => sub(arg)?.cos(),
        };
        ensure!(val.is_finite(), "nonfinite expression");
        Ok(val)
    }
}
