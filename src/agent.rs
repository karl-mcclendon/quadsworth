use crate::scene::Edit;
use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

#[derive(Debug)]
struct Problem(Value);
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Problem {}
pub fn failure(e: &anyhow::Error) {
    if let Some(issue) = e.downcast_ref::<Problem>() {
        eprintln!("{issue}");
    } else {
        eprintln!(
            "{}",
            json!({"error":"operation_failed","message":format!("{e:#}")})
        );
    }
}
pub fn require_revision(expected: &str, actual: Option<&str>) -> Result<()> {
    if Some(expected) != actual {
        return Err(Problem(json!({
            "error":"revision_conflict",
            "expected":expected,
            "actual":actual,
            "hint":"Inspect the new revision and re-evaluate the edit."
        }))
        .into());
    }
    Ok(())
}
pub fn literal(path: &Path) -> bool {
    path.to_str().is_some_and(|s| s.starts_with(['[', '{']))
}
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let mut data = vec![];
    if literal(path) {
        data = path.as_os_str().as_encoded_bytes().to_vec();
    } else if path == Path::new("-") {
        std::io::stdin().lock().read_to_end(&mut data)?;
    } else {
        data = fs::read(path).with_context(|| path.display().to_string())?;
    }
    let mut de = serde_json::Deserializer::from_slice(&data);
    let item = serde_path_to_error::deserialize(&mut de).map_err(|e| {
        Problem(json!({
            "error":"invalid_input",
            "file":if literal(path){Path::new("<inline>")}else{path},
            "path":e.path().to_string(),
            "message":e.inner().to_string(),
            "hint":"Use describe for the operation schema."
        }))
    })?;
    de.end()?;
    Ok(item)
}
pub fn reject(report: &Value) -> Result<()> {
    Err(Problem(json!({"error":"constraint_violation","requirements":report})).into())
}
pub fn unmet(stats: &Value) -> Value {
    let mut unmet = vec![];
    for (edit, entry) in stats.as_object().into_iter().flatten() {
        for report in entry["shape_reports"].as_array().into_iter().flatten() {
            if report["limits_met"] == false {
                unmet.push(json!({"edit":edit,"object":report["object"],"operation":report["operation"],"after":report["after"]}));
            }
        }
    }
    json!(unmet)
}

fn with_definitions(mut schema: Value, defs: &Value) -> Result<Value> {
    let mut pending = vec![schema.clone()];
    let mut used = serde_json::Map::new();
    while let Some(item) = pending.pop() {
        match item {
            Value::Object(map) => {
                if let Some(key) = map
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|s| s.strip_prefix("#/$defs/"))
                    && !used.contains_key(key)
                {
                    let def = defs.get(key).context("unresolved schema reference")?;
                    used.insert(key.to_owned(), def.clone());
                    pending.push(def.clone());
                }
                pending.extend(map.into_values());
            }
            Value::Array(items) => pending.extend(items),
            _ => (),
        }
    }
    schema["$defs"] = Value::Object(used);
    Ok(schema)
}

pub fn describe_metric(name: &str) -> Result<Value> {
    let mut schema = serde_json::to_value(schemars::schema_for!(crate::goals::Goal))?;
    let mut defs = schema["$defs"].take();
    let metrics = defs["Metric"]["oneOf"]
        .as_array_mut()
        .context("metric schema")?;
    metrics.retain(|m| m["required"][0] == name);
    ensure!(metrics.len() == 1, "unknown metric {name}");
    with_definitions(schema, &defs)
}

fn schema<T: schemars::JsonSchema>() -> schemars::Schema {
    schemars::schema_for!(T)
}

type SchemaBuilder = fn() -> schemars::Schema;
const SCHEMAS: &[(&str, SchemaBuilder)] = &[
    ("query", schema::<crate::selection::Query>),
    ("verify", schema::<crate::verify::Plan>),
    ("contacts", schema::<crate::relations::Relations>),
    ("coverage", schema::<crate::coverage::Suite>),
    ("review", schema::<crate::review::Suite>),
    ("layout", schema::<Vec<crate::glb::Layer>>),
    ("rig", schema::<crate::rig::Recipe>),
    ("rig-sweep", schema::<crate::rig::motion::Sweep>),
    ("rig-optimize", schema::<crate::rig::optimize::Search>),
    ("rig-fit", schema::<crate::rig::fit::Plan>),
];

pub fn describe(name: Option<&str>) -> Result<Value> {
    use clap::CommandFactory;
    if let Some((_, build)) = SCHEMAS.iter().find(|(key, _)| Some(*key) == name) {
        return Ok(serde_json::to_value(build())?);
    }
    let mut cli = crate::Cli::command();
    cli.build();
    let mut catalog = serde_json::to_value(schemars::schema_for!(Vec<Edit>))?;
    let choices = catalog["$defs"]["Edit"]["oneOf"]
        .as_array()
        .context("edit schema")?;
    let ops = choices
        .iter()
        .filter_map(|v| v["required"][0].as_str())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if let Some(name) = name {
        let selected = choices
            .iter()
            .find(|s| s["required"][0] == name)
            .with_context(|| format!("unknown edit {name}"))?
            .clone();
        let schema = json!({"$schema":catalog["$schema"],"title":"Edit","oneOf":[selected]});
        let defs = &mut catalog["$defs"];
        let children = defs["Edit"]["oneOf"]
            .as_array_mut()
            .context("edit choices")?;
        children.retain(|item| item["required"][0] != "group");
        let prototypes = children
            .iter()
            .filter(|item| {
                matches!(
                    item["required"][0].as_str(),
                    Some(
                        "loft"
                            | "sphere"
                            | "sweep"
                            | "stitch"
                            | "mirror"
                            | "relief"
                            | "transform"
                            | "remap"
                            | "tint"
                    )
                )
            })
            .collect::<Vec<_>>();
        let prototype = json!({"type":"array","minItems":1,"items":{"oneOf":prototypes}});
        defs["Assembly"]["properties"]["prototype"] = prototype;
        return with_definitions(schema, defs);
    }
    ensure!(!ops.is_empty(), "empty edit catalog");
    let commands = cli
        .get_subcommands()
        .map(
            |cmd| json!({"name":cmd.get_name(),"purpose":cmd.get_about().map(ToString::to_string)}),
        )
        .collect::<Vec<_>>();
    Ok(json!({
        "format":crate::scene::Project::VERSION,
        "units":{"length":"mm","color":"linear RGB [0,1]","curvature":"1/mm"},
        "capabilities":crate::docs::read(Some("capabilities"))?,
        "commands":commands,
        "edits":ops,
        "schema":"describe <edit>",
        "metric_schema":"describe --metric <metric>",
        "schemas":SCHEMAS.iter().map(|(key, _)| key).collect::<Vec<_>>(),
        "topics":crate::docs::index(),
        "input":"Ordered JSON edit array inline, by path, or - for stdin",
        "transaction":"apply PROJECT RECIPE --if-revision HASH [--dry-run]",
        "reports":["input_revision","revision","candidate_revision","deformations","unmet","requirements"]
    }))
}
