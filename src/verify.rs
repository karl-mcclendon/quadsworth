use crate::{
    agent, coverage, glb, goals, parent, pbr, probe, project, reference, relations, review,
    session::Session,
};
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    suite: PathBuf,
    baseline: Option<PathBuf>,
}
#[derive(JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    book: PathBuf,
    baseline: PathBuf,
    max_iou_drop: f64,
}
#[derive(JsonSchema, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default)]
    checks: Vec<goals::Goal>,
    #[serde(default)]
    reviews: BTreeMap<String, Task>,
    materials: Option<PathBuf>,
    contacts: Option<PathBuf>,
    coverage: Option<Task>,
    reference: Option<Reference>,
    #[serde(default)]
    closed: bool,
}
fn record(report: &mut Value, key: &str, result: Result<Value>) {
    let data = match result {
        Ok(v) => v,
        Err(e) => json!({"passed":false,"unmeasured":true,"reason":format!("{e:#}")}),
    };
    if data["passed"] != true {
        report["passed"] = json!(false);
        report["failures"].as_array_mut().unwrap().push(json!(key));
    }
    report["results"][key] = data;
}
pub fn run(
    file: &Path,
    suite: Option<&Path>,
    expected: Option<&str>,
    no_cache: bool,
) -> Result<Value> {
    let default = file.join("verify.json");
    let path = suite.unwrap_or(&default);
    let plan: Plan = if suite.is_some() || path.try_exists()? {
        agent::read(path)?
    } else {
        Plan::default()
    };
    let dir = parent(path);
    let mut session = Session::default();
    let (m, _) = session.model(file, &[], no_cache)?;
    let revision = m.key.to_hex().to_string();
    if let Some(expected) = expected {
        agent::require_revision(expected, Some(&revision))?;
    }
    let mut out = json!({"file":file,"revision":revision,"passed":true,"failures":[],"results":{}});
    let p = &m.parts;
    let mut topology = probe::audit(p);
    topology["passed"] = json!(
        [
            "nonmanifold_edges",
            "inverted_objects",
            "degenerate_faces",
            "inconsistent_edges"
        ]
        .into_iter()
        .all(|key| topology[key] == 0)
            && (!plan.closed || topology["boundary_edges"] == 0)
    );
    record(&mut out, "topology", Ok(topology));
    record(
        &mut out,
        "self_intersections",
        crate::crossings::integrity(p, &["*".into()]),
    );
    let mut g = goals::active(&m.project)?;
    g.extend(&plan.checks);
    if !g.is_empty() {
        record(&mut out, "goals", goals::evaluate(p, g).map(|s| s.report));
    }
    if let Some(path) = plan.contacts {
        record(
            &mut out,
            "contacts",
            agent::read::<relations::Relations>(&dir.join(path)).and_then(|spec| spec.evaluate(p)),
        );
    }
    if let Some(path) = plan.materials {
        record(
            &mut out,
            "materials",
            glb::audit(
                p,
                &m.project,
                &dir.join(path),
                &glb::AuditOptions::default(),
            ),
        );
    }
    if let Some(c) = plan.coverage {
        record(
            &mut out,
            "coverage",
            coverage::run(
                p,
                &dir.join(c.suite),
                c.baseline.map(|b| dir.join(b)).as_deref(),
            ),
        );
    }
    if let Some(r) = plan.reference {
        record(
            &mut out,
            "reference",
            reference::verify(p, dir.join(r.book), dir.join(r.baseline), r.max_iou_drop),
        );
    }
    let mut pool = pbr::Pool::default();
    for (name, task) in plan.reviews {
        ensure!(!name.trim().is_empty(), "empty review name");
        let result = (|| {
            let suite = review::Suite::load(&dir.join(task.suite))?;
            let (model, _) = session.model(file, &suite.only, no_cache)?;
            suite.run(
                &model,
                &mut pool,
                task.baseline.map(|b| dir.join(b)).as_deref(),
                None,
                None,
            )
        })();
        record(&mut out, &format!("review/{name}"), result);
    }
    let current = project::revision(&project::bytes(file)?, &m.project, file)?;
    agent::require_revision(&revision, Some(&current))?;
    Ok(out)
}

pub fn compact(report: &mut Value) {
    if let Some(results) = report["results"].as_object_mut() {
        for (key, record) in results {
            let Some(data) = record.as_object_mut() else {
                continue;
            };
            match key.as_str() {
                "goals" | "topology" | "self_intersections" => {}
                "materials" => {
                    data.remove("assignments");
                    data.remove("surfaces");
                }
                "reference" => {
                    if let Some(views) = data.get_mut("views").and_then(Value::as_object_mut) {
                        for v in views.values_mut() {
                            if let Some(m) = v.as_object_mut() {
                                m.retain(|k, _| {
                                    matches!(k.as_str(), "silhouette_iou" | "iou_delta" | "errors")
                                });
                            }
                        }
                    }
                }
                "coverage" => {
                    if let Some(checks) = data.get_mut("checks").and_then(Value::as_object_mut) {
                        checks.retain(|_, v| v["passed"] != true);
                    }
                }
                "contacts" => {
                    if let Some(checks) = data.get_mut("checks").and_then(Value::as_array_mut) {
                        checks.retain(|v| v["passed"] != true);
                    }
                }
                _ => {
                    data.retain(|k, _| {
                        matches!(
                            k.as_str(),
                            "passed"
                                | "unmeasured"
                                | "reason"
                                | "violations"
                                | "unusable"
                                | "regressions"
                        )
                    });
                }
            }
        }
    }
}
