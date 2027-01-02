mod isolate;
mod landmarks;
use crate::{
    Camera,
    pbr::{self, ShadowMode},
    regions::{self, Region},
    regression::{self, Rule},
    session::Model,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(schemars::JsonSchema, Deserialize)]
#[serde(untagged)]
enum Anchor {
    File(PathBuf),
    Inline(Region),
}
#[derive(schemars::JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    #[serde(skip)]
    isolate: Option<(crate::studio::Camera, String)>,
    name: String,
    view: String,
    region: Option<String>,
    lighting: Option<PathBuf>,
    #[schemars(with = "Option<[f32; 3]>")]
    center_mm: Option<Vec3>,
    span_mm: Option<f32>,
    #[serde(default)]
    track: bool,
    #[serde(default)]
    intentional_material: bool,
    #[serde(default)]
    rules: Vec<Rule>,
}
#[derive(schemars::JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    version: u32,
    #[serde(default)]
    checks: Vec<Check>,
    isolate: Option<isolate::Isolate>,
    #[serde(default)]
    landmarks: BTreeMap<String, landmarks::Guide>,
    #[serde(default)]
    openings: Vec<crate::quality::Opening>,
    contacts: Option<crate::relations::Relations>,
    #[serde(default)]
    pub only: Vec<String>,
    lighting: Option<PathBuf>,
    layout: Option<PathBuf>,
    size: Option<u32>,
    shadow_size: Option<u32>,
    limit: Option<usize>,
    #[serde(default)]
    regions: BTreeMap<String, Anchor>,
    #[serde(skip)]
    inputs: Vec<PathBuf>,
    #[serde(default)]
    rules: Vec<Rule>,
}
fn load<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(p).with_context(|| p.display().to_string())?)
        .with_context(|| p.display().to_string())
}
impl Suite {
    pub fn protect(&self, out: &Path) -> Result<()> {
        for path in self
            .inputs
            .iter()
            .chain(self.lighting.iter())
            .chain(self.checks.iter().filter_map(|c| c.lighting.as_ref()))
        {
            ensure!(
                !crate::output::same_file(out, path)?,
                "preview conflicts with review input"
            );
        }
        if let Some(layout) = &self.layout {
            for input in crate::glb::layout_inputs(layout)? {
                ensure!(
                    !crate::output::same_file(out, &input)?,
                    "refusing to overwrite a material input"
                );
            }
        }
        Ok(())
    }
    pub fn load(p: &Path) -> Result<Self> {
        let mut s: Self = load(p)?;
        if let Some(isolated) = &s.isolate {
            ensure!(
                !s.only.is_empty(),
                "isolate requires an explicit only selection"
            );
            isolated.expand(&mut s.checks)?;
        }
        for guide in s.landmarks.values_mut() {
            guide.prepare(crate::parent(p), &mut s.inputs)?;
        }
        ensure!(
            s.version == 1 && !s.checks.is_empty(),
            "expected review version 1 with at least one check"
        );
        let dir = crate::parent(p);
        let mut names = BTreeSet::new();
        for entry in s.regions.values_mut() {
            if let Anchor::File(path) = entry {
                let file = dir.join(path);
                *entry = Anchor::Inline(load(&file)?);
                s.inputs.push(file);
            }
        }
        for c in &mut s.checks {
            ensure!(
                !c.name.is_empty()
                    && c.name.len() <= 100
                    && c.name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    && names.insert(c.name.to_ascii_lowercase()),
                "invalid or duplicate check name {:?}",
                c.name
            );
            ensure!(
                !c.track || (c.region.is_some() && c.center_mm.is_none()),
                "tracking requires a region and no fixed center"
            );
            if let Some(name) = &c.region {
                ensure!(s.regions.contains_key(name), "unknown region {name}")
            }
            if let Some(path) = &mut c.lighting {
                *path = dir.join(&*path)
            }
        }
        for file in [&mut s.lighting, &mut s.layout].into_iter().flatten() {
            *file = dir.join(&*file);
        }
        Ok(s)
    }
    pub fn run(
        &self,
        model: &Model,
        pool: &mut pbr::Pool,
        baseline: Option<&Path>,
        out: Option<&Path>,
        mode: Option<ShadowMode>,
    ) -> Result<Value> {
        let previous = baseline.map(load::<Value>).transpose()?;
        if let Some(dir) = out {
            ensure!(
                !dir.try_exists()? || fs::read_dir(dir)?.next().is_none(),
                "choose a fresh review output directory"
            );
        }
        if let Some(prev) = &previous {
            let count = prev["landmarks"].as_object().map_or(0, |g| g.len());
            ensure!(
                count == self.landmarks.len(),
                "landmark baseline groups changed"
            );
        }
        if let Some(isolate) = &self.isolate {
            crate::scene::selection(&model.parts, std::slice::from_ref(&isolate.target))?;
        }
        let mut landmarks = BTreeMap::new();
        for (name, guide) in &self.landmarks {
            let prior = previous.as_ref().map(|p| &p["landmarks"][name]);
            landmarks.insert(
                name,
                guide
                    .evaluate(&model.parts, prior)
                    .with_context(|| format!("landmarks {name}"))?,
            );
        }
        let mut openings = BTreeMap::new();
        for opening in &self.openings {
            ensure!(
                openings
                    .insert(&opening.name, opening.evaluate(&model.parts)?)
                    .is_none(),
                "duplicate opening {}",
                opening.name
            );
        }
        let contacts = self
            .contacts
            .as_ref()
            .map(|c| c.evaluate(&model.parts))
            .transpose()?;
        let topology = crate::probe::audit(&model.parts);
        let mut checks = BTreeMap::new();
        let selection = crate::scene::canonical_patterns(&self.only);
        let selected = blake3::hash(&serde_json::to_vec(&selection)?)
            .to_hex()
            .to_string();
        let mut artifacts = Value::Null;
        let mut surfaces = Value::Null;
        let mut material_revision = Value::Null;
        let mut frames = BTreeMap::new();
        for check in &self.checks {
            let anchor = check.region.as_ref().map(|name| match &self.regions[name] {
                Anchor::Inline(r) => r,
                Anchor::File(_) => unreachable!(),
            });
            let resolved = anchor
                .map(|a| regions::resolve(&model.parts, a))
                .transpose()?;
            let center = if check.track {
                resolved.as_ref().map(|r| r.center)
            } else {
                check.center_mm
            };
            let camera = Camera {
                center,
                span: check.span_mm,
            };
            let options = pbr::Options {
                lighting: check.lighting.clone().or_else(|| self.lighting.clone()),
                layout: self.layout.clone(),
                size: self.size,
                shadow_size: Some(self.shadow_size.unwrap_or(pbr::REVIEW_SHADOW_SIZE)),
                shadow_mode: mode,
            };
            let passes = out.map(|d| d.join(&check.name));
            let mut appearance = pbr::run(
                model.input(),
                pool,
                &camera,
                &check.view,
                &options,
                pbr::Job::Diagnose {
                    region: resolved.as_ref(),
                    isolate: check
                        .isolate
                        .as_ref()
                        .map(|(cam, name)| (cam, name.as_str())),
                    passes: passes.as_deref(),
                    probe: None,
                    limit: self.limit.unwrap_or(4),
                },
            )
            .with_context(|| format!("check {}", check.name))?;
            let mut meta = appearance["render"].take();
            let revision = meta["material_revision"].take();
            if material_revision.is_null() {
                material_revision = revision;
                surfaces = meta["surfaces"].take();
            } else {
                ensure!(
                    revision == material_revision,
                    "material inputs changed during review"
                );
            }
            let mut framing = meta["cameras"][0].clone();
            if check.track {
                framing["center"] = json!("tracked");
            }
            let mut scope = json!({"camera":framing,"region":anchor,"selection":selected,"size":meta["size"],"lights":meta["lighting_revision"],"mode":meta["shadow_mode"],"shadow_size":meta["shadow_size"]});
            if let Some((_, target)) = &check.isolate {
                scope["target"] = json!(target);
            }
            let scope_id = blake3::hash(&serde_json::to_vec(&scope)?)
                .to_hex()
                .to_string();
            if let Some(dir) = passes {
                artifacts[&check.name] = json!(dir);
            }
            appearance.as_object_mut().unwrap().remove("render");
            meta.as_object_mut().unwrap().remove("surfaces");
            frames.insert(&check.name, meta);
            let prior = previous
                .as_ref()
                .map_or(&Value::Null, |r| &r["checks"][&check.name]["appearance"]);
            let rules = crate::quality::limits(&check.rules, &self.rules, prior);
            checks.insert(&check.name,json!({"scope":scope_id,"intentional_material":check.intentional_material,"settings":scope,"appearance":appearance,"region":resolved,"rules":rules}));
        }
        let mut report = json!({"version":1,"checks":checks,"rules":self.rules,"renders":frames,"surfaces":surfaces,"material_revision":material_revision,"artifacts":artifacts});
        let scores = regression::evaluate(&report, previous.as_ref(), &self.rules)?;
        report
            .as_object_mut()
            .unwrap()
            .extend(scores.as_object().unwrap().clone());
        let violations = report["violations"]
            .as_array_mut()
            .context("missing review violations")?;
        for (name, result) in &landmarks {
            if result["passed"] != true {
                violations
                    .push(json!({"check":name,"metric":"landmarks","failures":result["failures"]}));
            }
        }
        for (name, opening) in &openings {
            if opening["passed"] != true {
                violations.push(json!({"check":name,"metric":"opening","location":{"object":opening["object"],"world_mm":opening["nearest_mm"]}}));
            }
        }
        if let Some(suite) = &contacts {
            for check in suite["checks"]
                .as_array()
                .context("missing contact checks")?
            {
                if check["passed"] != true {
                    let worst = &check["worst"];
                    violations.push(json!({"check":check["name"],"metric":"contact","missing":check["missing"],"location":{"object":worst["object"],"world_mm":worst["point_mm"],"target":worst["against"]}}));
                }
            }
        }
        for field in [
            "nonmanifold_edges",
            "inverted_objects",
            "inconsistent_edges",
            "degenerate_faces",
        ] {
            if topology[field] != 0 {
                violations
                    .push(json!({"check":"topology","metric":field,"current":topology[field]}));
            }
        }
        if !violations.is_empty() {
            report["passed"] = json!(false);
        }
        if let (Some(_), Some(dir)) = (&self.isolate, out) {
            report["clay_sheet"] = json!(isolate::sheet(dir)?);
        }
        report["landmarks"] = json!(landmarks);
        report["openings"] = json!(openings);
        report["contacts"] = json!(contacts);
        report["topology"] = topology;
        Ok(report)
    }
}
