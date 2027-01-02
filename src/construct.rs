mod sample;
mod solve;
mod tessellate;

use crate::{
    mesh::Deformation,
    scene::{self, Edit, Objects},
};
use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, JsonSchema, Clone)]
#[serde(deny_unknown_fields)]
pub struct Construct {
    pub name: String,
    surfaces: Vec<Surface>,
    #[serde(default)]
    constraints: Vec<solve::Rule>,
    #[serde(default = "budget")]
    vertex_budget: usize,
}
fn budget() -> usize {
    500_000
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Revise {
    graph: String,
    #[serde(default)]
    surfaces: Vec<Surface>,
    constraints: Option<Vec<solve::Rule>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone)]
#[serde(deny_unknown_fields)]
struct Surface {
    name: String,
    color: [f64; 3],
    #[serde(default)]
    origin: [f64; 3],
    #[serde(default = "x_axis")]
    x_axis: [f64; 3],
    #[serde(default = "y_axis")]
    y_axis: [f64; 3],
    #[serde(default)]
    sections: Vec<[f64; 6]>,
    bounds: Option<[f64; 4]>,
    on: Option<String>,
    #[serde(default)]
    offset_mm: f64,
    thickness_mm: Option<f64>,
    edge_mm: f64,
    tolerance_mm: f64,
    #[serde(default)]
    guides: Vec<sample::Guide>,
}
fn x_axis() -> [f64; 3] {
    [1., 0., 0.]
}
fn y_axis() -> [f64; 3] {
    [0., 1., 0.]
}

pub fn plans(edits: &[Edit]) -> Result<BTreeMap<String, (usize, Construct)>> {
    let mut plans = BTreeMap::new();
    for (i, e) in edits.iter().enumerate() {
        for step in e.steps() {
            match step {
                Edit::Construct(c) => {
                    ensure!(
                        !c.name.is_empty()
                            && plans.insert(c.name.clone(), (i, (**c).clone())).is_none(),
                        "empty or duplicate construction graph {}",
                        c.name
                    );
                }
                Edit::Revise(r) => {
                    let (last, c) = plans
                        .get_mut(&r.graph)
                        .with_context(|| format!("unknown construction graph {}", r.graph))?;
                    ensure!(
                        !r.surfaces.is_empty() || r.constraints.is_some(),
                        "empty revision"
                    );
                    let mut seen = BTreeSet::new();
                    for s in &r.surfaces {
                        ensure!(seen.insert(&s.name), "duplicate revision for {}", s.name);
                        *c.surfaces
                            .iter_mut()
                            .find(|old| old.name == s.name)
                            .with_context(|| format!("unknown surface {}", s.name))? = s.clone();
                    }
                    if let Some(rules) = &r.constraints {
                        c.constraints = rules.clone()
                    }
                    *last = i;
                }
                _ => {}
            }
        }
    }
    Ok(plans)
}
impl Construct {
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            (1..=256).contains(&self.surfaces.len())
                && (1..=2_000_000).contains(&self.vertex_budget)
                && self.constraints.len() <= 256,
            "invalid construction budget"
        );
        let mut names = BTreeSet::new();
        for s in &self.surfaces {
            ensure!(
                !s.name.is_empty() && !parts.contains_key(&s.name) && names.insert(s.name.as_str()),
                "empty or duplicate surface {}",
                s.name
            );
        }
        let mut pending = self.surfaces.iter().collect::<Vec<_>>();
        let mut rules = self.constraints.iter().collect::<Vec<_>>();
        let mut generated = Objects::new();
        let mut report = Deformation::default();
        let mut budget = self.vertex_budget;
        let mut layer = 0;
        while !pending.is_empty() {
            let (ready, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|s| {
                s.on.as_ref()
                    .is_none_or(|n| generated.contains_key(n) || parts.contains_key(n))
            });
            ensure!(
                !ready.is_empty(),
                "cyclic or missing surface dependency: {:?}",
                rest.iter().map(|s| &s.name).collect::<Vec<_>>()
            );
            let mut active = BTreeSet::new();
            for s in ready {
                let parent =
                    s.on.as_ref()
                        .and_then(|n| generated.get(n).or_else(|| parts.get(n)));
                let (mesh, metrics) = s
                    .build(parent, budget)
                    .with_context(|| format!("surface {}", s.name))?;
                budget -= mesh.p.len();
                report.shape_reports.push(json!({"operation":"construct","graph":self.name,"object":s.name,"on":s.on,"layer":layer,"topology":metrics,"limits_met":true}));
                active.insert(s.name.clone());
                scene::insert(&mut generated, &s.name, mesh)?;
            }
            let (now, later): (Vec<_>, Vec<_>) =
                rules.into_iter().partition(|r| active.contains(&r.surface));
            if !now.is_empty() {
                solve::run(&mut generated, parts, &active, &now, &mut report)?
            }
            rules = later;
            pending = rest;
            layer += 1;
        }
        ensure!(rules.is_empty(), "unknown driven surface");
        parts.append(&mut generated);
        Ok(report)
    }
}
