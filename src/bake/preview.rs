use super::*;

#[derive(Serialize, Deserialize)]
struct Binding {
    topology: String,
    material: String,
    flow: Vec<(Vec3, Vec4)>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Bindings {
    parts: BTreeMap<String, Binding>,
    materials: BTreeMap<String, Value>,
    maps: Vec<usize>,
}

impl Bindings {
    pub(super) fn add(&mut self, job: &Job, material: String, pack: &glb::Prepared) -> Result<()> {
        let s = &pack.streams[&material];
        let mut flow = Vec::new();
        if !s.axis.is_empty() {
            let start = s.axis.len() - job.mesh.p.len();
            for &v in job.mesh.f.iter().flatten() {
                let i = start + v as usize;
                flow.push((s.axis[i], s.detail[i]));
            }
        }
        self.parts.insert(
            job.name.to_owned(),
            Binding {
                topology: crate::regions::topology(&job.original)?,
                material,
                flow,
            },
        );
        Ok(())
    }

    pub(super) fn save(mut self, dir: &Path, maps: &[usize], pack: &glb::Prepared) -> Result<()> {
        self.materials.clone_from(&pack.materials);
        self.maps = maps.to_vec();
        fs::write(dir.join("bindings.json"), serde_json::to_vec(&self)?)?;
        Ok(())
    }
}

pub(crate) fn inputs(dir: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ["bindings.json", "atlas.json"]
        .into_iter()
        .map(|f| dir.join(f))
        .chain(
            output::MAPS[..5]
                .iter()
                .map(|m| dir.join(format!("{m}.png"))),
        )
}

pub(crate) fn prepare(dir: &Path, parts: &Objects) -> Result<(glb::Prepared, Vec<PathBuf>)> {
    let bindings: Bindings = serde_json::from_slice(&fs::read(dir.join("bindings.json"))?)?;
    let atlas: atlas::Atlas = serde_json::from_slice(&fs::read(dir.join("atlas.json"))?)?;
    let mut out = glb::Prepared::default();
    for (name, original) in parts {
        let b = bindings
            .parts
            .get(name)
            .with_context(|| format!("missing bake binding for {name}"))?;
        let uv = atlas
            .uv
            .get(name)
            .with_context(|| format!("missing UVs for {name}"))?;
        ensure!(
            b.topology == crate::regions::topology(original)?
                && uv.len() == original.f.len()
                && uv.iter().flatten().all(|v| v.is_finite()),
            "stale atlas for {name}, rebake after topology changes"
        );
        let (mesh, mut stream) = atlas::split(original, uv)?;
        let key = &b.material;
        let mat = bindings
            .materials
            .get(key)
            .context("missing baked material")?;
        if mat["extras"]["quadsworth_directional"].is_object() {
            ensure!(
                b.flow.len() == mesh.f.len() * 3,
                "invalid directional data for {name}"
            );
            stream.axis.resize(mesh.p.len(), Vec3::ZERO);
            stream.detail.resize(mesh.p.len(), Vec4::ZERO);
            for (&v, &(axis, detail)) in mesh.f.iter().flatten().zip(&b.flow) {
                stream.axis[v as usize] = axis;
                stream.detail[v as usize] = detail;
            }
        }
        for ext in [
            "KHR_materials_anisotropy",
            "KHR_materials_sheen",
            "KHR_materials_specular",
        ] {
            if mat["extensions"][ext].is_object() {
                out.extensions.insert(ext);
            }
        }
        out.materials
            .entry(key.clone())
            .or_insert_with(|| mat.clone());
        out.objects
            .entry(key.clone())
            .or_default()
            .push((name.clone(), mesh.p.len()));
        out.meshes.entry(key.clone()).or_default().append(&mesh);
        let s = out.streams.entry(key.clone()).or_default();
        s.uv.extend(stream.uv);
        s.normals.extend(stream.normals);
        s.tangents.extend(stream.tangents);
        s.axis.extend(stream.axis);
        s.detail.extend(stream.detail);
    }
    let maps = bindings
        .maps
        .into_iter()
        .map(|i| {
            let map = output::MAPS[..5].get(i).context("invalid baked map")?;
            Ok(dir.join(format!("{map}.png")))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((out, maps))
}
