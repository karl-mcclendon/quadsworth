use crate::{
    crossings, probe,
    scene::{self, Edit, Objects, Project},
    selection::Selection,
    shape,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub name: String,
    measure: Metric,
    min: Option<f64>,
    max: Option<f64>,
    #[serde(default = "one")]
    weight: f64,
    #[serde(default)]
    hard: bool,
}
fn one() -> f64 {
    1.
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Metric {
    DistanceMm {
        from: Selection,
        to: Selection,
    },
    DepthErrorMm {
        objects: Vec<String>,
        points_mm: Vec<[f32; 3]>,
        direction: [f32; 3],
    },
    VisibleFraction {
        objects: Vec<String>,
        visible: Vec<String>,
        points_mm: Vec<[f32; 3]>,
        direction: [f32; 3],
    },
    ShadowFraction {
        selection: Selection,
        occluders: Vec<String>,
        direction: [f32; 3],
        light: [f32; 3],
        samples: usize,
        bias_mm: f32,
    },
    CurveError(Box<crate::distributed::Constraint>),
    Section(crate::contours::Gauge),
    DriftMm(crate::curves::Band),
    NormalDriftDeg(crate::curves::Band),
    SelfIntersections {
        objects: Vec<String>,
    },
    CrossingPairs {
        objects: Vec<String>,
        against: Vec<String>,
    },
    Curvature {
        selection: Selection,
        stat: shape::Statistic,
    },
    Contacts(crate::relations::Relations),
    Opening(crate::quality::Opening),
    Triangles {
        objects: Vec<String>,
    },
}
fn rays<'a>(
    parts: &'a Objects,
    names: &[String],
    p: &[Vec3],
    d: Vec3,
) -> Result<Vec<(f32, &'a String)>> {
    let set = scene::selection(parts, names)?;
    ensure!((1..=65536).contains(&p.len()), "expected 1–65536 probes");
    probe::hits(parts.iter().filter(|(n, _)| set.contains(n.as_str())), p, d)?
        .into_iter()
        .enumerate()
        .map(|(i, h)| h.with_context(|| format!("missing surface sample {i} at {:?}", p[i])))
        .collect()
}
fn points(v: &[[f32; 3]]) -> Vec<Vec3> {
    v.iter().copied().map(Vec3::from).collect()
}
impl Metric {
    fn read(&self, p: &Objects) -> Result<(f64, Value)> {
        let mut evidence = Value::Null;
        let v = match self {
            Self::DistanceMm { from, to } => {
                from.area(p)?.center.distance(to.area(p)?.center) as f64
            }
            Self::DepthErrorMm {
                objects,
                points_mm,
                direction,
            } => {
                let hits = rays(p, objects, &points(points_mm), (*direction).into())?;
                let (i, (v, name)) = hits
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.0.abs().total_cmp(&b.1.0.abs()))
                    .unwrap();
                evidence =
                    json!({"samples":hits.len(),"at_mm":points_mm[i],"object":name,"signed_mm":v});
                v.abs() as f64
            }
            Self::VisibleFraction {
                objects,
                visible,
                points_mm,
                direction,
            } => {
                let expected = scene::selection(p, visible)?;
                let hits = rays(p, objects, &points(points_mm), (*direction).into())?;
                let hidden = hits
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, name))| !expected.contains(name.as_str()))
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                evidence = json!({"samples":hits.len(),"hidden":hidden.len(),"first_hidden_mm":hidden.first().map(|&i|points_mm[i])});
                1. - hidden.len() as f64 / hits.len() as f64
            }
            Self::ShadowFraction {
                selection,
                occluders,
                direction,
                light,
                samples,
                bias_mm,
            } => {
                let a = selection.area(p)?;
                ensure!(a.spatial(), "shadow grid needs a spatial selection");
                ensure!(
                    (3..=128).contains(samples) && bias_mm.is_finite() && *bias_mm >= 0.,
                    "invalid shadow grid or bias"
                );
                let n = Vec3::from(*direction)
                    .try_normalize()
                    .context("invalid viewing direction")?;
                let u = n.any_orthonormal_vector();
                let v = n.cross(u);
                let mut pts = vec![];
                for i in 0..*samples {
                    for j in 0..*samples {
                        let d = (u * (i as f32 * 2. / (*samples - 1) as f32 - 1.)
                            + v * (j as f32 * 2. / (*samples - 1) as f32 - 1.))
                            * a.radius;
                        if d.length() <= a.radius {
                            pts.push(a.center + d)
                        }
                    }
                }
                let hits = rays(p, std::slice::from_ref(&a.object), &pts, n)?;
                for (point, (d, _)) in pts.iter_mut().zip(hits) {
                    *point += n * d;
                }
                ensure!(
                    scene::selection(p, occluders)?.contains(a.object.as_str()),
                    "include the receiver in occluders"
                );
                let hits = rays(p, occluders, &pts, Vec3::from(*light))?;
                let blocked = hits.iter().filter(|(d, _)| d > bias_mm).count();
                evidence = json!({"samples":hits.len(),"blocked":blocked});
                blocked as f64 / hits.len() as f64
            }
            Self::Curvature { selection, stat } => {
                let a = selection.area(p)?;
                let (v, detail) = shape::measure(&p[&a.object], &a, *stat)?;
                evidence = detail;
                v
            }
            Self::CurveError(c) => return c.read(p),
            Self::Section(g) => return g.read(p),
            Self::DriftMm(b) => return b.drift(p, false),
            Self::NormalDriftDeg(b) => return b.drift(p, true),
            Self::SelfIntersections { objects } => {
                evidence = crossings::integrity(p, objects)?;
                evidence["pairs"]
                    .as_f64()
                    .context("missing self-intersection count")?
            }
            Self::CrossingPairs { objects, against } => {
                evidence = crossings::crossings(p, objects, against, 5)?;
                evidence["object_pairs"]
                    .as_f64()
                    .context("missing crossing count")?
            }
            Self::Contacts(suite) => {
                evidence = suite.evaluate(p)?;
                evidence["failed"]
                    .as_f64()
                    .context("missing contact count")?
            }
            Self::Opening(gauge) => {
                evidence = gauge.evaluate(p)?;
                f64::from(u8::from(evidence["passed"] == true))
            }
            Self::Triangles { objects } => scene::selection(p, objects)?
                .iter()
                .map(|name| p[*name].f.len())
                .sum::<usize>() as f64,
        };
        ensure!(v.is_finite(), "nonfinite measurement");
        Ok((v, evidence))
    }
}
pub struct Score {
    pub loss: f64,
    pub valid: bool,
    pub measured: bool,
    pub report: Value,
}
pub fn evaluate<'a>(p: &Objects, goals: impl IntoIterator<Item = &'a Goal>) -> Result<Score> {
    let mut names = BTreeSet::new();
    let mut checks = vec![];
    let mut loss = 0.;
    let mut hard = 0;
    let mut failed = 0;
    let mut unmeasured = 0;
    for g in goals {
        ensure!(
            !g.name.trim().is_empty() && names.insert(&g.name),
            "empty or duplicate goal {}",
            g.name
        );
        ensure!(
            (g.min.is_some() || g.max.is_some())
                && g.min.zip(g.max).is_none_or(|(a, b)| a <= b)
                && g.weight.is_finite()
                && g.weight > 0.,
            "invalid limits or weight on {}",
            g.name
        );
        let (v, evidence) = g
            .measure
            .read(p)
            .with_context(|| format!("goal {}", g.name))?;
        if evidence["unmeasured"] == true {
            hard += usize::from(g.hard);
            unmeasured += 1;
            failed += 1;
            checks.push(json!({"name":g.name,"value":null,"passed":false,"hard":g.hard,"penalty":0.,"evidence":evidence}));
            continue;
        }
        let err = g.min.map_or(0., |b| (b - v).max(0.)) + g.max.map_or(0., |b| (v - b).max(0.));
        let penalty = g.weight * err * err;
        ensure!(penalty.is_finite(), "invalid penalty");
        if err > 0. {
            failed += 1;
            if g.hard {
                hard += 1;
            }
        }
        loss += penalty;
        checks.push(json!({"name":g.name,"value":v,"min":g.min,"max":g.max,"passed":err==0.,"hard":g.hard,"penalty":penalty,"evidence":evidence}));
    }
    ensure!(loss.is_finite(), "nonfinite loss");
    checks.sort_by(|a, b| {
        b["penalty"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["penalty"].as_f64().unwrap())
    });
    Ok(Score {
        valid: hard == 0,
        measured: unmeasured == 0,
        loss,
        report: json!({"loss":loss,"checks":checks,"hard_failed":hard,"unmeasured":unmeasured,"failed":failed,"passed":failed==0}),
    })
}
pub fn active(project: &Project) -> Result<Vec<&Goal>> {
    let mut rules = std::collections::BTreeMap::new();
    for e in project.history[..project.cursor]
        .iter()
        .flat_map(Edit::steps)
    {
        match e {
            Edit::Require(g) => {
                ensure!(
                    rules.insert(&g.name, g.as_ref()).is_none(),
                    "duplicate requirement {}",
                    g.name
                );
            }
            Edit::DropGoal { name } => {
                ensure!(rules.remove(name).is_some(), "no active goal {name}");
            }
            _ => {}
        }
    }
    Ok(rules.into_values().collect())
}
