mod appearance;
mod correspondence;
mod discovery;
mod finish;

mod mip;
pub(crate) mod preview;
mod repair;
mod seam;
pub use repair::Repair;
mod atlas;
pub mod details;
mod output;
mod raster;
mod source;

use crate::{
    collider::{Projection, Projector},
    glb,
    mesh::Mesh,
    retopo,
    scene::{self, Objects},
    session::{Model, Session},
};
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Options {
    source: PathBuf,
    #[arg(id = "mesh", value_name = "TARGET")]
    target: PathBuf,
    #[arg(help = "Export directory. Omit to bind maps to the native target")]
    output: Option<PathBuf>,
    #[arg(long)]
    layout: Option<PathBuf>,
    #[arg(long)]
    plan: Option<PathBuf>,
    #[arg(long)]
    baseline: Option<PathBuf>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Render a supersampled close-up of target object patterns"
    )]
    focus: Vec<String>,
    #[arg(long, default_value_t = 2048)]
    size: usize,
    #[arg(long, default_value_t = 4)]
    padding: usize,
    #[arg(long, default_value_t = 4)]
    ao_rays: usize,
    #[arg(long)]
    repack: bool,
    #[arg(long)]
    ktx2: bool,
    #[arg(long)]
    strict: bool,
    #[arg(long, default_value_t = 30.)]
    max_normal_error_deg: f32,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Plan {
    rules: Vec<Rule>,
    discard: Vec<String>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Rule {
    objects: Vec<String>,
    sources: Vec<String>,
    details: Vec<String>,
    density: Option<f32>,
    seam: bool,
    center_mm: Option<Vec3>,
    radius_mm: Option<f32>,
    cage_mm: Option<f32>,
    normal_strength: Option<f32>,
    face_blend: Option<f32>,
    direction: Option<Vec3>,
    detail_angle_deg: Option<f32>,
    fiber: Option<crate::material::Fiber>,
    micro: Option<finish::Micro>,
}
impl Rule {
    fn selects(&self, name: &str) -> bool {
        self.objects.iter().any(|p| scene::matches(name, p))
    }
    fn matches(&self, name: &str, p: Vec3) -> bool {
        self.selects(name)
            && self
                .center_mm
                .is_none_or(|c| p.distance(c) <= self.radius_mm.unwrap())
    }
}
impl Plan {
    fn check(&self, src: &Objects, dst: &Objects) -> Result<()> {
        for r in &self.rules {
            scene::selection(dst, &r.objects)?;
            ensure!(
                r.center_mm.is_none() || (r.micro.is_none() && r.fiber.is_none()),
                "directional materials require whole objects"
            );
            if let Some(m) = r.micro {
                m.validate()?;
            }
            if let Some(f) = r.fiber {
                f.check()?;
            }
            ensure!(
                r.center_mm.is_some() == r.radius_mm.is_some()
                    && r.radius_mm.is_none_or(|v| v > 0.)
                    && r.cage_mm.is_none_or(|v| v > 0.)
                    && r.density.is_none_or(|v| (0.05..=16.).contains(&v))
                    && r.face_blend.is_none_or(|v| (0.0..=1.).contains(&v))
                    && r.direction.is_none_or(|v| v.try_normalize().is_some())
                    && r.detail_angle_deg.is_none_or(|v| (0.0..=81.).contains(&v))
                    && r.normal_strength.is_none_or(|v| (0.0..=1.).contains(&v)),
                "invalid bake region, density, cage or strength"
            );
            ensure!(
                r.center_mm.is_none() || (r.sources.is_empty() && r.details.is_empty()),
                "source assignments apply to entire objects"
            );
            if !r.details.is_empty() {
                scene::selection(src, &r.details)?;
            }
        }
        Ok(())
    }
}
struct Job<'a> {
    name: &'a str,
    sources: BTreeSet<&'a str>,
    extras: BTreeSet<&'a str>,
    rules: Vec<&'a Rule>,
    original: Mesh,
    mesh: Mesh,
    stream: glb::Streams,
    offsets: Option<Vec<Vec3>>,
}
struct ContextData<'a> {
    opts: &'a Options,
    stage: &'a Path,
    parts: &'a Objects,
    library: source::Library<'a>,
    scene: Projector,
    geometry: blake3::Hash,
    no_cache: bool,
    repair: Option<&'a Repair>,
}
impl Options {
    fn destination(&self) -> PathBuf {
        self.output
            .clone()
            .unwrap_or_else(|| self.target.join("bake"))
    }
    pub fn run(&self, no_cache: bool) -> Result<()> {
        self.process(no_cache, None)
    }
    fn process(&self, no_cache: bool, repair: Option<&Repair>) -> Result<()> {
        ensure!(
            (0.1..=180.).contains(&self.max_normal_error_deg),
            "invalid angular tolerance"
        );
        ensure!(
            (64..=8192).contains(&self.size)
                && self.size.is_power_of_two()
                && self.padding <= self.size / 8
                && self.ao_rays <= 256,
            "expected a power of two size 64..8192, padding <= size/8, ao rays <=256"
        );
        ensure!(
            !self.ktx2 || self.output.is_some(),
            "KTX2 export requires an output directory"
        );
        let dest = self.destination();
        for path in [&self.source, &self.target]
            .into_iter()
            .chain(&self.plan)
            .chain(&self.layout)
        {
            crate::output::outside(path, Some(&dest))?;
        }
        let mut session = Session::default();
        let (src, _) = session.model(&self.source, &[], no_cache)?;
        let (dst, _) = session.model(&self.target, &[], no_cache)?;
        let plan = match &self.plan {
            Some(p) => serde_json::from_slice(&fs::read(p)?)?,
            None => Plan::default(),
        };
        plan.check(&src.parts, &dst.parts)?;
        let stage = output::stage(&dest)?;
        let result = self.execute(&src, &dst, &plan, &stage, no_cache, repair);
        if stage.exists() {
            fs::remove_dir_all(&stage)?;
        }
        println!("{}", result?);
        Ok(())
    }
    fn execute(
        &self,
        src: &Model,
        dst: &Model,
        plan: &Plan,
        stage: &Path,
        no_cache: bool,
        repair: Option<&Repair>,
    ) -> Result<Value> {
        let mut atlas = atlas::Atlas::load(self, &dst.parts, plan)?;
        fs::write(stage.join("atlas.json"), serde_json::to_vec(&atlas)?)?;
        let pack = glb::prepare(&src.parts, &src.project, self.layout.as_deref(), None)?;
        let mut whole = Mesh::default();
        for m in src.parts.values() {
            whole.append(m);
        }
        let context = ContextData {
            geometry: whole.geometry_hash(),
            scene: Projector::new(&whole, "source")?,
            opts: self,
            stage,
            parts: &src.parts,
            library: source::Library::new(src, &pack)?,
            no_cache,
            repair,
        };
        drop(whole);
        let mut jobs = vec![];
        let rev = src.key.to_hex().to_string();
        for (name, m) in &dst.parts {
            let rules: Vec<_> = plan.rules.iter().filter(|r| r.selects(name)).collect();
            let sources = if let Some(rule) = rules.iter().rev().find(|r| !r.sources.is_empty()) {
                scene::selection(&src.parts, &rule.sources)?
            } else {
                ensure!(
                    src.parts.contains_key(name),
                    "map {name} to sources in the bake plan"
                );
                BTreeSet::from([name.as_str()])
            };
            let mut extras = BTreeSet::new();
            for r in &rules {
                if !r.details.is_empty() {
                    extras.extend(scene::selection(&src.parts, &r.details)?);
                }
            }
            ensure!(
                extras.is_disjoint(&sources),
                "duplicate source in details for {name}"
            );
            let offsets = if sources.len() == 1 && sources.contains(name.as_str()) {
                retopo::projection_offsets(&dst.project, name, m, &src.parts[name], &rev)
            } else {
                None
            };
            let (mesh, stream) =
                atlas::split(m, &atlas.uv[name]).with_context(|| format!("unwrapping {name}"))?;
            jobs.push(Job {
                name,
                sources,
                extras,
                rules,
                original: m.clone(),
                mesh,
                stream,
                offsets,
            });
        }
        let assignments = discovery::resolve(&context, &mut jobs, plan)?;
        jobs.sort_by_key(|j| std::cmp::Reverse(j.mesh.f.len()));
        let mut tiles = retopo::parallel(jobs.len(), |i| {
            context
                .tile(&jobs[i])
                .with_context(|| format!("baking {}", jobs[i].name))
        })?;
        let mut report = json!({"source_revision":rev,"target_revision":dst.key.to_hex().to_string(),"triangles":jobs.iter().map(|j|j.mesh.f.len()).sum::<usize>(),"packed_charts":atlas.charts,"relocated_faces":atlas.relocated,"size":self.size,"padding":self.padding,"ao_rays":self.ao_rays,"material_ids":pack.meshes.keys().enumerate().map(|(i,k)|((i+1).to_string(),k)).collect::<BTreeMap<_,_>>(),"source_extensions_excluded":pack.extensions,"poses_tested":0});
        report["discovery"] = assignments;
        let candidate = if let Some(r) = repair {
            r.optimize(
                &context,
                &mut jobs,
                &mut tiles,
                &mut atlas,
                &mut report,
                dst,
            )?
        } else {
            None
        };
        output::deliver(&context, &jobs, tiles, &mut report)?;
        fs::write(
            stage.join("report.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        if self.strict && report["accepted"] != true {
            anyhow::bail!(
                "bake rejected, prior output unchanged: {}",
                report["summary"]
            );
        }
        let mut dest = self.destination();
        if let Some((project, file)) = candidate {
            if self.output.is_none() {
                let new = crate::project::New::prepare(&file)?;
                output::publish(stage, &new.stage.join("bake"))?;
                new.finish(&project)?;
                dest = file.join("bake");
            } else {
                crate::project::create(&project, &file)?;
                output::publish(stage, &dest)?;
            }
        } else {
            output::publish(stage, &dest)?;
        }
        Ok(
            json!({"report":dest.join("report.json"),"target_revision":report["target_revision"],"triangles":report["triangles"],"summary":report["summary"],"accepted":report["accepted"]}),
        )
    }
}
