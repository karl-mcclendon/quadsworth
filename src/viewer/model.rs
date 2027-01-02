use super::*;
use crate::{glb, regions, scene::Edit, session::Session};
use std::{collections::BTreeMap, time::SystemTime};

#[derive(Default)]
pub(super) struct Snapshot {
    pub manifest: Value,
    pub blobs: BTreeMap<String, Arc<[u8]>>,
    pub error: Option<String>,
    pub building: bool,
}
impl Snapshot {
    fn insert(&mut self, data: Vec<u8>) -> String {
        let id = blake3::hash(&data).to_hex().to_string();
        self.blobs.entry(id.clone()).or_insert_with(|| data.into());
        id
    }
    fn add(
        &mut self,
        path: &Path,
        opt: &Options,
        no_cache: bool,
        session: &mut Session,
    ) -> Result<Value> {
        let name = path
            .file_name()
            .context("missing filename")?
            .to_string_lossy();
        if path.extension().is_some_and(|e| e == "glb") {
            let bytes = fs::read(path)?;
            let doc = gltf::Gltf::from_slice(&bytes)?;
            ensure!(
                doc.blob.is_some()
                    && doc
                        .buffers()
                        .all(|b| matches!(b.source(), gltf::buffer::Source::Bin))
                    && doc
                        .images()
                        .all(|i| matches!(i.source(), gltf::image::Source::View { .. })),
                "expected embedded GLB resources"
            );
            let id = self.insert(bytes);
            return Ok(json!({"name":name,"chunks":[{"id":id}],"history":[],"only":opt.only}));
        }
        let (model, _) = session.model(path, &[], no_cache)?;
        let dir = path.join("bake");
        let (pack, maps) = {
            let visible;
            let parts = if opt.only.is_empty() {
                &model.parts
            } else {
                visible = crate::scene::selection(&model.parts, &opt.only)?
                    .into_iter()
                    .map(|name| (name.to_owned(), model.parts[name].clone()))
                    .collect();
                &visible
            };
            let layout = opt.layout.as_deref();
            if layout.is_none() && dir.is_dir() {
                crate::bake::preview::prepare(&dir, parts)?
            } else {
                (
                    glb::prepare(parts, &model.project, layout, None)?,
                    Vec::new(),
                )
            }
        };
        let rig = path
            .join("rig.json")
            .try_exists()?
            .then(|| crate::rig::Rig::load(&model))
            .transpose()?;
        let mut indices = BTreeMap::new();
        let mut chunks = Vec::new();
        let mut groups = BTreeMap::new();
        for (key, objects) in &pack.objects {
            if let Some(r) = &rig {
                let blob = self.insert(r.attributes(&model, &pack, key)?);
                indices.insert(key, blob);
            }
            let mut ranges = vec![];
            for (index, (object, _)) in objects.iter().enumerate() {
                let mesh = &model.parts[object];
                let faces = pack.source_faces.get(key).and_then(|r| r[index].as_ref());
                ranges.push(
                    json!({"name":object,"count":faces.map_or(mesh.f.len(),Vec::len),"faces":faces,
                    "bounds":mesh.bounds(),"topology":regions::topology(mesh)?}),
                );
            }
            if maps.is_empty() {
                let id = self.insert(glb::chunk(&pack, key)?);
                chunks.push(json!({"id":id,"material":key,"ranges":ranges}));
            } else {
                groups.insert(key, ranges);
            }
        }
        if !maps.is_empty() {
            let id = self.insert(glb::preview(&pack, &maps)?);
            chunks.push(json!({"id":id,"groups":groups}));
        }
        let history=model.project.history.iter().map(|edit|match edit{
            Edit::Group{name,edits}=>json!({"name":name,"steps":edits.len()}),
            _=>json!({"name":serde_json::to_value(edit).ok().and_then(|v|v.as_object()?.keys().next().cloned()).unwrap_or_else(||"edit".into()),"steps":1})
        }).collect::<Vec<_>>();
        let skeleton = if let Some(r) = rig {
            let mut meta = r.view(&model, |bytes| self.insert(bytes))?;
            meta["indices"] = json!(indices);
            Some(meta)
        } else {
            None
        };
        Ok(
            json!({"name":name,"chunks":chunks,"history":history,"cursor":model.project.cursor,"rig":skeleton}),
        )
    }
}

type Stamp = Vec<(PathBuf, Option<(SystemTime, u64)>)>;
fn stamp(paths: &[PathBuf]) -> Stamp {
    paths
        .iter()
        .map(|p| {
            (
                p.clone(),
                fs::metadata(p)
                    .ok()
                    .and_then(|m| Some((m.modified().ok()?, m.len()))),
            )
        })
        .collect()
}
pub(super) fn variants(opt: &Options) -> Result<Vec<String>> {
    let dir = opt.target.join("variants");
    let mut names = vec![];
    if opt.compare.is_none() && opt.target.is_dir() && dir.is_dir() && !dir.is_symlink() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir()
                && path.extension().is_some_and(|e| e == "qw")
                && crate::project::manifest(&path).is_file()
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
            {
                names.push(name.to_owned());
            }
        }
        names.sort_by(|a, b| {
            let budget = |name: &str| name.parse::<u64>().ok();
            budget(b).cmp(&budget(a)).then_with(|| a.cmp(b))
        });
    }
    Ok(names)
}
fn build(
    active: &str,
    opt: &Options,
    no_cache: bool,
    paths: &mut Vec<PathBuf>,
    session: &mut Session,
) -> Result<(Snapshot, Stamp)> {
    let names = variants(opt)?;
    let root = &opt.target;
    let mut selected = opt.clone();
    if !active.is_empty() {
        ensure!(
            names.iter().any(|s| s == active),
            "missing variant {active}"
        );
        selected.target = root.join("variants").join(format!("{active}.qw"));
        selected.layout = None;
    }
    let opt = &selected;
    let files = std::iter::once(&opt.target).chain(opt.compare.iter());
    let mut inputs = files
        .clone()
        .map(|p| {
            if p.extension().is_some_and(|s| s == "qw") {
                crate::project::manifest(p)
            } else {
                p.clone()
            }
        })
        .collect::<Vec<_>>();
    if root.is_dir() {
        inputs.push(root.join("variants"));
    }
    inputs.extend(opt.layout.clone());
    paths.clone_from(&inputs);
    let first = stamp(paths);
    for path in files
        .clone()
        .filter(|p| p.extension().is_some_and(|s| s == "qw"))
    {
        paths.push(path.join("rig.json"));
        if opt.layout.is_none() {
            let dir = path.join("bake");
            paths.extend(crate::bake::preview::inputs(&dir));
            paths.push(dir);
        }
        let p = crate::project::load(path)?;
        if let Some(src) = p.source {
            paths.push(crate::parent(path).join(src))
        }
    }
    if let Some(layout) = &opt.layout {
        paths.extend(glb::layout_inputs(layout)?);
    }
    let before = stamp(paths);
    let mut snapshot = Snapshot::default();
    let models = files
        .map(|file| snapshot.add(file, opt, no_cache, session))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        first == stamp(&inputs) && before == stamp(paths),
        "inputs changed while preparing model"
    );
    let mut models = models;
    if !active.is_empty() {
        models[0]["name"] = json!(root.file_name().unwrap().to_string_lossy());
    }
    let rev = blake3::hash(&serde_json::to_vec(&(&models, &names, active))?)
        .to_hex()
        .to_string();
    snapshot.manifest = json!({"models":models,"revision":rev,"variants":names,"variant":active});
    Ok((snapshot, before))
}
pub(super) fn watch(opt: Options, no_cache: bool, live: Arc<Live>) {
    let mut paths = vec![];
    let mut session = Session::default();
    loop {
        live.scene.write().unwrap().building = true;
        let active = live.variant.lock().unwrap().clone();
        let result = build(&active, &opt, no_cache, &mut paths, &mut session);
        let failed = result.is_err();
        let built = result
            .as_ref()
            .map(|(_, stamp)| stamp.clone())
            .unwrap_or_else(|_| stamp(&paths));
        {
            let mut state = live.scene.write().unwrap();
            match result {
                Ok((next, _)) => *state = next,
                Err(err) => {
                    state.error = Some(format!("{err:#}"));
                    state.building = false;
                }
            }
        }
        for i in 1.. {
            thread::sleep(Duration::from_millis(700));
            if *live.variant.lock().unwrap() != active || stamp(&paths) != built || failed && i >= 6
            {
                break;
            }
        }
    }
}
