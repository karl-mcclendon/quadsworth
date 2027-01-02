pub(crate) mod fit;
mod measure;
pub(crate) mod motion;
pub(crate) mod optimize;
mod probes;
mod skin;
mod transfer;
use skin::Method;
type Pose = BTreeMap<String, [f32; 3]>;
mod weights;
use crate::{
    agent,
    scene::{self, Objects},
    selection::Selection,
    session::{Model, Session},
};
use anyhow::{Context, Result, ensure};
use glam::{Affine3A, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(clap::Args)]
pub struct Options {
    file: PathBuf,
    #[arg(long, help = "JSON recipe, requires --if-revision to save")]
    bind: Option<PathBuf>,
    #[arg(long, requires = "bind")]
    dry_run: bool,
    #[arg(
        long,
        requires = "bind",
        help = "Current rig hash required to replace a binding"
    )]
    expect_rig: Option<String>,
    #[arg(long,conflicts_with_all=["bind","evaluate","suite","weights","recipe"])]
    points: bool,
    #[arg(long, help = "Include normalized joint weights for selected parts")]
    weights: bool,
    #[arg(long, help = "Include reusable binding recipe")]
    recipe: bool,
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    #[arg(long, help = "Measure all stored poses")]
    evaluate: bool,
    #[arg(
        long,
        conflicts_with = "evaluate",
        help = "Evaluate an external JSON map of named pose deltas"
    )]
    suite: Option<PathBuf>,
    #[arg(long, default_value_t = 8)]
    limit: usize,
    #[arg(
        long,
        conflicts_with = "points",
        help = "Interpolate named pose endpoints and report failure intervals"
    )]
    sweep: Option<PathBuf>,
    #[arg(
        long,
        conflicts_with = "points",
        help = "Evaluate all three deformation methods on the same samples"
    )]
    compare_methods: bool,
    #[arg(
        long,
        conflicts_with = "points",
        help = "Search bounded pivot and weight edits, returning a candidate recipe without saving"
    )]
    optimize: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["points", "optimize", "only", "compare_methods"], help = "Fit bounded corrective fields to posed targets and contact bands without saving")]
    fit: Option<PathBuf>,
}
type Weights = BTreeMap<String, f32>;
type Poses = BTreeMap<String, Pose>;

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    joints: Vec<Joint>,
    bindings: Vec<Binding>,
    #[serde(default)]
    corrections: Vec<Correction>,
    #[serde(default)]
    poses: Poses,
    #[serde(default)]
    contacts: Vec<Contact>,
    #[serde(default)]
    skinning: Method,
    #[serde(default)]
    drivers: Vec<motion::Driver>,
    #[serde(default)]
    probes: Vec<probes::Probe>,
    #[serde(default)]
    attachments: Vec<probes::Attachment>,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Joint {
    name: String,
    parent: Option<String>,
    position_mm: [f32; 3],
    limits_deg: Option<[[f32; 3]; 2]>,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, untagged)]
enum Binding {
    Rigid {
        objects: Vec<String>,
        rigid: String,
    },
    Field {
        objects: Vec<String>,
        weights: Vec<Weights>,
    },
    Transfer {
        objects: Vec<String>,
        transfer: transfer::Settings,
    },
    Auto {
        objects: Vec<String>,
        segments: Vec<[String; 2]>,
        radius_mm: f32,
        iterations: u16,
    },
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Correction {
    selection: Selection,
    target: Weights,
    strength: f32,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Contact {
    objects: Vec<String>,
    against: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    revision: String,
    recipe: Recipe,
}
type Row = Vec<(usize, f32)>;
pub(crate) struct Rig {
    data: Stored,
    parents: Vec<Option<usize>>,
    fields: BTreeMap<String, Vec<Row>>,
    centers: BTreeMap<String, Vec<Vec3>>,
    transfers: BTreeMap<String, Value>,
}

impl Rig {
    pub(crate) fn load(model: &Model) -> Result<Self> {
        let data: Stored = agent::read(&model.path.join("rig.json"))?;
        ensure!(
            data.revision == model.key.to_hex().as_str(),
            "stale rig, rebind to the current mesh revision"
        );
        Self::build(model, data.recipe)
    }
    fn build(model: &Model, recipe: Recipe) -> Result<Self> {
        let mut ids = BTreeMap::new();
        let mut parents = Vec::new();
        ensure!(!recipe.joints.is_empty(), "empty skeleton");
        for (i, j) in recipe.joints.iter().enumerate() {
            ensure!(
                !j.name.trim().is_empty() && Vec3::from(j.position_mm).is_finite(),
                "invalid joint {}",
                j.name
            );
            if let Some([lo, hi]) = j.limits_deg {
                ensure!(
                    (0..3).all(|a| lo[a].is_finite()
                        && hi[a].is_finite()
                        && lo[a] <= 0.
                        && hi[a] >= 0.),
                    "invalid limits for {}",
                    j.name
                );
            }
            let parent = match &j.parent {
                Some(p) => Some(
                    *ids.get(p)
                        .with_context(|| format!("parent {p} must precede {}", j.name))?,
                ),
                None => None,
            };
            ensure!(
                ids.insert(j.name.clone(), i).is_none(),
                "duplicate joint {}",
                j.name
            );
            parents.push(parent);
        }
        ensure!(
            parents.iter().filter(|p| p.is_none()).count() == 1,
            "expected one root joint"
        );
        let mut transfers = BTreeMap::new();
        let fields = weights::bind(&recipe, &model.parts, &ids, &mut transfers)?;
        let centers = skin::centers(
            if motion::uses_centers(&recipe) {
                Method::Centers
            } else {
                recipe.skinning
            },
            &model.parts,
            &fields,
        );
        motion::validate(&recipe, &model.parts, &ids)?;
        probes::validate(&recipe, &model.parts, &ids)?;
        for c in &recipe.contacts {
            ensure!(
                scene::selection(&model.parts, &c.objects)?
                    .is_disjoint(&scene::selection(&model.parts, &c.against)?),
                "overlapping contact sets"
            );
        }
        let rig = Self {
            data: Stored {
                revision: model.key.to_hex().to_string(),
                recipe,
            },
            parents,
            fields,
            centers,
            transfers,
        };
        rig.validate_poses(&rig.data.recipe.poses)?;
        Ok(rig)
    }
    fn validate_poses(&self, poses: &Poses) -> Result<()> {
        for (name, pose) in poses {
            ensure!(
                !name.trim().is_empty() && name != "Rest",
                "invalid or reserved pose name {name}"
            );
            self.validate_angles(name, pose)?;
            self.validate_angles(name, &self.driven(pose))?;
        }
        Ok(())
    }
    fn validate_angles(&self, name: &str, pose: &Pose) -> Result<()> {
        for (key, angles) in pose {
            let joint = self
                .data
                .recipe
                .joints
                .iter()
                .find(|j| j.name == *key)
                .with_context(|| format!("unknown joint {key} in {name}"))?;
            ensure!(
                    angles.iter().all(|a| a.is_finite())
                        && joint.limits_deg.is_none_or(
                            |[lo, hi]| (0..3).all(|i| (lo[i]..=hi[i]).contains(&angles[i]))
                        ),
                    "invalid or out-of-range rotation on {key} in {name}"
                );
        }
        Ok(())
    }
    fn transforms(&self, pose: &BTreeMap<String, [f32; 3]>) -> Vec<Affine3A> {
        let pose = self.driven(pose);
        let mut matrices = Vec::new();
        for (i, j) in self.data.recipe.joints.iter().enumerate() {
            let parent = self.parents[i].map_or(Affine3A::IDENTITY, |n| matrices[n]);
            let p = Vec3::from(j.position_mm);
            let [x, y, z] = pose
                .get(&j.name)
                .copied()
                .unwrap_or_default()
                .map(f32::to_radians);
            let q = Quat::from_euler(glam::EulerRot::XYZ, x, y, z);
            matrices.push(parent * Affine3A::from_rotation_translation(q, p - q * p));
        }
        matrices
    }
    fn named(&self, row: &Row) -> Weights {
        row.iter()
            .map(|&(i, w)| (self.data.recipe.joints[i].name.clone(), w))
            .collect()
    }
    pub(crate) fn view(
        &self,
        model: &Model,
        mut insert: impl FnMut(Vec<u8>) -> String,
    ) -> Result<Value> {
        let mut frames = BTreeMap::new();
        for (name, pose) in &self.data.recipe.poses {
            let mut out = Vec::new();
            self.deform(&model.parts, pose, Some(&mut out))?;
            frames.insert(
                name,
                insert(out.into_iter().flat_map(f32::to_le_bytes).collect()),
            );
        }
        let recipe = &self.data.recipe;
        let poses = recipe
            .poses
            .iter()
            .map(|(name, pose)| {
                let transforms = self.transforms(pose);
                (
                    name,
                    transforms
                        .iter()
                        .map(|m| m.to_cols_array())
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        Ok(
            json!({"joints":recipe.joints,"parents":self.parents,"poses":poses,"frames":frames,"skinning":recipe.skinning,"vertices":self.fields.values().map(Vec::len).sum::<usize>()}),
        )
    }
    pub(crate) fn attributes(
        &self,
        model: &Model,
        pack: &crate::glb::Prepared,
        key: &str,
    ) -> Result<Vec<u8>> {
        let mesh = &pack.meshes[key];
        let mut attrs = vec![0u32; mesh.p.len()];
        let mut base = 0;
        let mut starts = BTreeMap::new();
        for (name, rows) in &self.fields {
            starts.insert(name, base);
            base += rows.len() as u32;
        }
        let mut offset = 0;
        for (i, (object, _)) in pack.objects[key].iter().enumerate() {
            let src = &model.parts[object];
            let faces = pack.source_faces.get(key).and_then(|r| r[i].as_ref());
            for f in 0..faces.map_or(src.f.len(), Vec::len) {
                let a = src.f[faces.map_or(f, |ids| ids[f])];
                let b = mesh.f[offset];
                for (v, index) in a.into_iter().zip(b) {
                    ensure!(
                        src.p[v as usize] == mesh.p[index as usize],
                        "surface order mismatch for {object}"
                    );
                    attrs[index as usize] = starts[object] + v;
                }
                offset += 1;
            }
        }
        Ok(attrs.into_iter().flat_map(u32::to_le_bytes).collect())
    }
}

impl Options {
    pub fn run(&self, no_cache: bool, expected: Option<&str>) -> Result<()> {
        let write =
            self.bind.is_some() && !self.dry_run && self.optimize.is_none() && self.fit.is_none();
        ensure!(
            !write || expected.is_some(),
            "saving a rig requires --if-revision"
        );
        let _lock = write
            .then(|| crate::project::lock(&self.file))
            .transpose()?;
        let (model, _) = Session::default().model(&self.file, &[], no_cache)?;
        let revision = model.key.to_hex().to_string();
        if let Some(hash) = expected {
            agent::require_revision(hash, Some(&revision))?;
        }
        let names = if self.only.is_empty() {
            model.parts.keys().map(String::as_str).collect()
        } else {
            scene::selection(&model.parts, &self.only)?
        };
        if self.points {
            let points = names
                .iter()
                .map(|&n| (n, &model.parts[n].p))
                .collect::<BTreeMap<_, _>>();
            println!("{}", json!({"revision":revision,"points":points}));
            return Ok(());
        }
        let path = self.file.join("rig.json");
        let current = path
            .try_exists()?
            .then(|| crate::session::digest(&path).map(|h| h.to_hex().to_string()))
            .transpose()?;
        if let Some(hash) = &self.expect_rig {
            agent::require_revision(hash, current.as_deref())?;
        }
        ensure!(
            !write || current.is_none() || self.expect_rig.is_some(),
            "existing binding requires --expect-rig {}",
            current.as_deref().unwrap_or_default()
        );
        let rig = if let Some(p) = &self.bind {
            Rig::build(&model, agent::read(p)?)?
        } else {
            Rig::load(&model)?
        };
        let recipe = &rig.data.recipe;
        let bytes = serde_json::to_vec(&rig.data)?;
        let hash = if self.bind.is_none() {
            current.clone().context("missing rig")?
        } else {
            blake3::hash(&bytes).to_hex().to_string()
        };
        let mut report = json!({"revision":revision,"rig_revision":hash,"joints":recipe.joints.len(),"poses":recipe.poses.keys().collect::<Vec<_>>(),"objects":rig.fields.len(),"vertices":rig.fields.values().map(Vec::len).sum::<usize>(),"max_influences":rig.fields.values().flatten().map(Vec::len).max(),"saved":write});
        if self.recipe {
            report["recipe"] = json!(recipe);
        }
        if self.weights {
            report["weights"] = json!(
                names
                    .iter()
                    .map(|&name| (
                        name,
                        rig.fields[name]
                            .iter()
                            .map(|r| rig.named(r))
                            .collect::<Vec<_>>()
                    ))
                    .collect::<BTreeMap<_, _>>()
            );
        }
        report["skinning"] = json!(recipe.skinning);
        report["transfers"] = json!(rig.transfers);
        if self.evaluate
            || self.suite.is_some()
            || self.compare_methods
            || self.optimize.is_some()
            || self.fit.is_some()
            || self.sweep.is_some()
        {
            let mut poses = match &self.suite {
                Some(path) => agent::read(path)?,
                None => recipe.poses.clone(),
            };
            rig.validate_poses(&poses)?;
            let sweep = self
                .sweep
                .as_ref()
                .map(|p| agent::read::<motion::Sweep>(p))
                .transpose()?;
            if let Some(s) = &sweep {
                poses = s.generate(&poses)?;
                rig.validate_poses(&poses)?;
            }
            ensure!(!poses.is_empty(), "no test poses");
            let evaluate = |r: &Rig| -> Result<Value> {
                let mut result = r.measure(&model.parts, &poses, &names, self.limit)?;
                if let Some(s) = &sweep {
                    result["sweep"] = s.summary(&result)?
                }
                Ok(result)
            };
            report["evaluation"] = evaluate(&rig)?;
            if self.compare_methods {
                let mut alternatives = Vec::new();
                for method in [Method::Linear, Method::DualQuaternion, Method::Centers] {
                    if method != recipe.skinning {
                        let mut trial = recipe.clone();
                        trial.skinning = method;
                        alternatives.push(evaluate(&Rig::build(&model, trial)?)?);
                    }
                }
                report["alternatives"] = json!(alternatives);
            }
            if let Some(file) = &self.fit {
                let plan: fit::Plan = agent::read(file)?;
                report["fit"] =
                    plan.run(&model, &rig, &poses, sweep.as_ref(), &report["evaluation"])?;
                report["current_rig_revision"] = json!(current);
            }
            if let Some(file) = &self.optimize {
                let search: optimize::Search = agent::read(file)?;
                report["optimization"] = search.run(&model, &rig, &poses)?;
            }
        }
        if write {
            crate::write_atomic(&path, &bytes)?;
        }
        println!("{report}");
        Ok(())
    }
}
