use crate::scene::{Edit, Objects, Project};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn resolve(project: &Project, parts: &mut Objects) -> Result<Value> {
    let mut routes = BTreeMap::new();
    let mut pending = Vec::new();
    let mut constraints = Vec::new();
    for step in project.history[..project.cursor]
        .iter()
        .flat_map(Edit::steps)
    {
        match step {
            Edit::Route(_) | Edit::Assembly(_) => pending.push(step),
            Edit::Relations(suite) => constraints.push(suite),
            _ => {}
        }
    }
    let mut graph = Vec::new();
    while !pending.is_empty() {
        let count = pending.len();
        let mut deferred = Vec::new();
        for step in pending {
            match step {
                Edit::Route(route) => {
                    let supports = route.supports();
                    if supports.iter().any(|name| !parts.contains_key(name)) {
                        deferred.push(step);
                        continue;
                    }
                    let frames = route
                        .run(parts)
                        .with_context(|| format!("route {}", route.name))?;
                    graph.push(json!({"route":route.name, "supports":supports, "samples":frames.0.len(), "closed":frames.1}));
                    routes.insert(route.name.as_str(), frames);
                }
                Edit::Assembly(assembly) => {
                    let Some((frames, closed)) = routes.get(assembly.route.as_str()) else {
                        deferred.push(step);
                        continue;
                    };
                    let names = assembly
                        .run(parts, frames, *closed)
                        .with_context(|| format!("assembly along {}", assembly.route))?;
                    graph.push(json!({"along":assembly.route,"outputs":names}));
                }
                _ => unreachable!(),
            }
        }
        if deferred.len() == count {
            let missing:Vec<_>=deferred.iter().map(|step|match step {
                Edit::Route(r)=>json!({"route":r.name,"missing":r.supports().iter().filter(|s|!parts.contains_key(*s)).collect::<Vec<_>>()}),
                Edit::Assembly(a)=>json!({"missing_route":a.route}),
                _=>unreachable!(),
            }).collect();
            anyhow::bail!("unresolved or cyclic dependencies: {}", json!(missing))
        }
        pending = deferred;
    }
    for (i, suite) in constraints.iter().enumerate() {
        let report = suite.evaluate(parts)?;
        ensure!(
            report["passed"] == true,
            "contact constraint {} failed: {report}",
            i + 1
        );
    }
    Ok(json!(graph))
}
