use crate::{
    Cli, Command, cache, clearance, extension,
    mesh::Frame,
    parent, pbr, regions, review,
    scene::{Objects, Project},
};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

pub struct Model {
    pub parts: Objects,
    pub project: Project,
    pub frame: Frame,
    pub key: blake3::Hash,
    pub path: PathBuf,
    pub report: Value,
    source: Option<PathBuf>,
    file_key: blake3::Hash,
    bytes: u64,
    checkpoint: Value,
}
pub fn digest(path: &Path) -> Result<blake3::Hash> {
    let mut f = fs::File::open(path).with_context(|| path.display().to_string())?;
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize())
}
impl Model {
    fn load(
        file: &Path,
        data: &[u8],
        file_key: blake3::Hash,
        only: &[String],
        cache_off: bool,
    ) -> Result<Self> {
        let project: Project = serde_json::from_slice(data)?;
        ensure!(
            project.version == 2 && project.cursor <= project.history.len(),
            "invalid project version or history"
        );
        let dir = parent(file);
        let source = project.source.as_ref().map(|s| dir.join(s));
        let key = revision(file_key, source.as_deref())?;
        let mut cache = (!cache_off).then(|| cache::Cache::new(dir));
        let (mut parts, _) = project.build(dir, cache.as_mut(), None)?;
        let gaps = clearance::evaluate(&project, &mut parts)?;
        let frame = project.visible_frame(&mut parts, only)?;
        ensure!(
            key == revision(file_key, source.as_deref())?,
            "source changed while building"
        );
        let vertices = parts.values().map(|m| m.p.len()).sum::<usize>();
        let faces = parts.values().map(|m| m.f.len()).sum::<usize>();
        let bytes = (vertices * 28 + faces * 12 + data.len() * 2) as u64;
        let mut report = json!({"file":file,"vertices":vertices,"triangles":faces,"edits":project.cursor,"redo":project.history.len()-project.cursor,"revision":key.to_hex().as_str()});
        if !gaps.is_empty() {
            report["clearances"] = json!(gaps);
        }
        let checkpoint=cache.map_or_else(||json!({"status":"disabled","restored":null,"replayed":project.cursor,"stored":false}),|c|c.report(project.cursor));
        Ok(Self {
            parts,
            project,
            frame,
            key,
            file_key,
            bytes,
            source,
            path: file.to_owned(),
            report,
            checkpoint,
        })
    }
    fn protect(&self, p: &Path) -> Result<()> {
        crate::output::Plan {
            inputs: std::iter::once(&self.path)
                .chain(self.source.iter())
                .cloned()
                .collect(),
            outputs: vec![p.to_owned()],
        }
        .check()
    }
}
fn revision(file_key: blake3::Hash, source: Option<&Path>) -> Result<blake3::Hash> {
    let Some(path) = source else {
        return Ok(file_key);
    };
    let mut h = blake3::Hasher::new();
    h.update(file_key.as_bytes())
        .update(digest(path)?.as_bytes());
    Ok(h.finalize())
}
#[derive(Default)]
pub struct Session {
    models: VecDeque<Rc<Model>>,
    gpu: pbr::Pool,
    preview: crate::render::Preview,
    requests: u64,
}
impl Session {
    fn model(&mut self, path: &Path, only: &[String], no_cache: bool) -> Result<(Rc<Model>, bool)> {
        extension(path, "qw")?;
        let bytes = fs::read(path).with_context(|| path.display().to_string())?;
        let mut h = blake3::Hasher::new();
        h.update(blake3::hash(&bytes).as_bytes());
        serde_json::to_writer(&mut h, &crate::scene::canonical_patterns(only))?;
        let file_key = h.finalize();
        if let Some(idx) = self
            .models
            .iter()
            .position(|m| m.file_key == file_key && m.path == path)
        {
            let m = self.models.remove(idx).unwrap();
            if m.key == revision(file_key, m.source.as_deref())? {
                self.models.push_front(m.clone());
                return Ok((m, true));
            }
        }
        let model = Rc::new(Model::load(path, &bytes, file_key, only, no_cache)?);
        self.models.push_front(model.clone());
        while self.models.len() > 8
            || self.models.iter().map(|m| m.bytes).sum::<u64>() > 768 * 1024 * 1024
        {
            self.models.pop_back();
        }
        Ok((model, false))
    }
    pub fn stats(&self) -> Value {
        json!({"requests":self.requests,"models":self.models.len(),"model_bytes":self.models.iter().map(|m|m.bytes).sum::<u64>(),"gpu":self.gpu.stats()})
    }
    pub fn execute(&mut self, cli: &Cli, daemon: bool) -> Result<Value> {
        let start = Instant::now();
        self.requests += 1;
        let suite = if let Command::Review { suite, .. } = &cli.command {
            Some(review::Suite::load(suite)?)
        } else {
            None
        };
        let (file, only) = match &cli.command {
            Command::Render { file, only, .. }
            | Command::Diagnose {
                file,
                only,
                appearance: true,
                ..
            } => (file, only.as_slice()),
            Command::Review { file, .. } => (file, suite.as_ref().unwrap().only.as_slice()),
            Command::Region { file, .. } if !daemon => (file, &[][..]),
            _ => anyhow::bail!("expected a rendering job"),
        };

        let (model, hit) = self.model(file, only, cli.no_cache)?;
        let mut report = model.report.clone();
        let model_ms = start.elapsed().as_secs_f64() * 1000.;
        let mut frame = model.frame;
        if let Some(p) = &cli.preview {
            extension(p, "png")?;
            model.protect(p)?;
            match &cli.command {
                Command::Review {
                    suite: path,
                    out,
                    baseline,
                    ..
                } => {
                    crate::output::outside(p, out.as_deref())?;
                    suite.as_ref().unwrap().protect(p)?;
                    for input in std::iter::once(path).chain(baseline.iter()) {
                        ensure!(
                            !crate::output::same_file(p, input)?,
                            "refusing to overwrite review input"
                        );
                    }
                }
                Command::Render { output, optics, .. } => {
                    ensure!(
                        output != p && !crate::output::same_file(output, p)?,
                        "preview and render need separate outputs"
                    );
                    optics.protect(p)?;
                }
                Command::Diagnose { optics, passes, .. } => {
                    optics.protect(p)?;
                    crate::output::outside(p, passes.as_deref())?;
                }
                _ => (),
            }
        }
        match &cli.command {
            Command::Region {
                object,
                output,
                at,
                radius,
                ..
            } => {
                extension(output, "json")?;
                ensure!(!output.try_exists()?, "region output already exists");
                let mesh = model
                    .parts
                    .get(object)
                    .with_context(|| format!("missing object {object}"))?;
                let region = regions::pin(mesh, object, *at, *radius)?;
                report["region"] = json!(regions::resolve(&model.parts, &region)?);
                crate::save(&region, output)?;
            }
            Command::Review {
                baseline,
                out,
                shadow_mode,
                ..
            } => {
                let result = suite.unwrap().run(
                    &model,
                    &mut self.gpu,
                    baseline.as_deref(),
                    out.as_deref(),
                    *shadow_mode,
                )?;
                report
                    .as_object_mut()
                    .unwrap()
                    .extend(result.as_object().unwrap().clone());
            }
            Command::Diagnose {
                options,
                view,
                camera,
                optics,
                passes,
                probe,
                ..
            } => {
                options.validate_appearance()?;
                report["appearance"] = pbr::run(
                    &model,
                    &mut self.gpu,
                    camera,
                    view.as_deref().unwrap_or("front"),
                    optics,
                    pbr::Job::Diagnose {
                        passes: passes.as_deref(),
                        probe: probe.as_deref(),
                        limit: options.limit,
                        region: None,
                    },
                )?;
            }
            Command::Render {
                view,
                output,
                camera,
                light,
                clay,
                pbr,
                optics,
                channel,
                ..
            } => {
                extension(output, "png")?;
                model.protect(output)?;
                frame = camera.frame(frame)?;
                report["frame"] = json!(frame);
                if *pbr || optics.active() || channel.is_some() || view == "portrait" {
                    ensure!(light.is_none(), "use --lighting for PBR lights");
                    let channel = channel.unwrap_or(if *clay {
                        pbr::Channel::Clay
                    } else {
                        pbr::Channel::Beauty
                    });
                    report["pbr"] = pbr::run(
                        &model,
                        &mut self.gpu,
                        camera,
                        view,
                        optics,
                        pbr::Job::Render { output, channel },
                    )?;
                } else {
                    let angle = crate::View::from_str(view, false).map_err(anyhow::Error::msg)?;
                    let lighting = light.unwrap_or(glam::Vec3::new(-0.55, 0.74, 0.5));
                    let hit = self
                        .preview
                        .save(&model, angle, output, frame, lighting, *clay)?;
                    report["preview_cache_hit"] = json!(hit);
                }
                report["render"] = json!(output);
            }
            _ => unreachable!(),
        }
        if let Some(p) = &cli.preview {
            self.preview.save(
                &model,
                crate::View::Sheet,
                p,
                model.frame,
                glam::Vec3::new(-0.55, 0.74, 0.5),
                false,
            )?;
            report["preview"] = json!(p);
        }
        if cli.cache_info {
            report["cache"] = if hit {
                json!({"status":"memory","restored":model.project.cursor,"replayed":0,"stored":false})
            } else {
                model.checkpoint.clone()
            };
        }
        report["session"] = json!({"daemon":daemon,"pid":std::process::id(),"model_hit":hit,"model_ms":model_ms,"request_ms":start.elapsed().as_secs_f64()*1000.,"gpu":self.gpu.stats()});
        Ok(report)
    }
}
impl Cli {
    pub fn rebase(&mut self, dir: &Path) -> Result<()> {
        let fix = |p: &mut PathBuf| *p = dir.join(&*p);
        match &mut self.command {
            Command::Review {
                file,
                suite,
                baseline,
                out,
                ..
            } => {
                fix(file);
                fix(suite);
                if let Some(p) = baseline {
                    fix(p)
                }
                if let Some(p) = out {
                    fix(p)
                }
            }
            Command::Render {
                file,
                output,
                optics,
                ..
            } => {
                fix(file);
                fix(output);
                optics.rebase(dir);
            }
            Command::Diagnose {
                file,
                appearance: true,
                optics,
                passes,
                ..
            } => {
                fix(file);
                optics.rebase(dir);
                if let Some(p) = passes {
                    fix(p)
                }
            }
            _ => anyhow::bail!("unsupported renderer request"),
        }
        if let Some(p) = &mut self.preview {
            fix(p)
        }
        Ok(())
    }
}
