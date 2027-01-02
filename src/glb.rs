#[path = "assignment.rs"]
mod assignment;
#[path = "material_audit.rs"]
mod material_audit;
use crate::{
    mesh::{CLAY, Mesh},
    scene::{Objects, matches},
};
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
pub use material_audit::{AuditOptions, audit};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
};

pub fn load(bytes: &[u8]) -> Result<Objects> {
    let doc = gltf::Gltf::from_slice(bytes)?;
    let data = doc
        .blob
        .as_deref()
        .context("expected embedded GLB buffer")?;
    ensure!(
        doc.buffers()
            .all(|b| matches!(b.source(), gltf::buffer::Source::Bin) && b.length() <= data.len()),
        "external or invalid buffer"
    );
    let mut out = Objects::new();
    let scene = doc
        .default_scene()
        .or_else(|| doc.scenes().next())
        .context("missing scene")?;
    let mut stack: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY)).collect();
    stack.reverse();
    let mut visited = BTreeSet::new();
    while let Some((node, parent)) = stack.pop() {
        ensure!(
            visited.insert(node.index()),
            "repeated or cyclic scene node {}",
            node.index()
        );
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        visit(&node, world, data, &mut out)?;
        let start = stack.len();
        stack.extend(node.children().map(|child| (child, world)));
        stack[start..].reverse();
    }
    ensure!(!out.is_empty(), "no static meshes");
    Ok(out)
}
fn visit(node: &gltf::Node, world: Mat4, data: &[u8], out: &mut Objects) -> Result<()> {
    if let Some(mesh) = node.mesh() {
        ensure!(node.skin().is_none(), "only static meshes supported");
        let mut m = Mesh::default();
        for prim in mesh.primitives() {
            ensure!(
                prim.mode() == gltf::mesh::Mode::Triangles,
                "expected triangles"
            );
            let r = prim.reader(|_| Some(data));
            let start = u32::try_from(m.p.len())?;
            let points = r.read_positions().context("missing positions")?;
            let len = u32::try_from(points.len())?;
            ensure!(
                len > 0 && start.checked_add(len).is_some(),
                "invalid vertex count"
            );
            m.p.extend(points.map(|p| world.transform_point3(Vec3::from(p)) * 1000.));
            let color =
                Vec3::from_slice(&prim.material().pbr_metallic_roughness().base_color_factor());
            if let Some(c) = r.read_colors(0) {
                m.colors
                    .extend(c.into_rgb_f32().map(|v| color * Vec3::from(v)));
                ensure!(m.colors.len() == m.p.len(), "incomplete colors");
            } else {
                m.colors.resize(
                    m.p.len(),
                    if prim.material().index().is_none() {
                        CLAY
                    } else {
                        color
                    },
                );
            }
            let idx: Vec<_> = match r.read_indices() {
                Some(a) => a.into_u32().collect(),
                None => (0..len).collect(),
            };
            ensure!(
                !idx.is_empty() && idx.len().is_multiple_of(3) && idx.iter().all(|&i| i < len),
                "invalid indices"
            );
            let reverse = world.determinant() < 0.;
            for f in idx.as_chunks::<3>().0 {
                let mut face = f.map(|i| start + i);
                if reverse {
                    face.swap(0, 1);
                }
                m.f.push(face);
            }
        }
        m.check()?;
        ensure!(!m.f.is_empty(), "empty mesh");
        m.mask.resize(m.p.len(), 0.);
        let mut name = node
            .name()
            .filter(|s| !s.is_empty())
            .unwrap_or("base")
            .to_string();
        if out.contains_key(&name) {
            name = format!("{name}_{}", node.index());
        }
        ensure!(out.insert(name, m).is_none(), "duplicate mesh name");
    }
    Ok(())
}

#[derive(schemars::JsonSchema, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layer {
    name: String,
    include: Vec<String>,
    roughness: f32,
    #[serde(default)]
    metallic: f32,
    #[serde(default)]
    double_sided: bool,
    surface: Option<PathBuf>,
    region: Option<assignment::Region>,
    mapping: Option<crate::uv::Mapping>,
    #[serde(default)]
    against: Vec<String>,
}

impl Layer {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.is_empty()
                && !self.include.is_empty()
                && (0.0..=1.).contains(&self.roughness)
                && (0.0..=1.).contains(&self.metallic),
            "invalid material {}",
            self.name
        );

        ensure!(
            self.surface.is_some() || (self.mapping.is_none() && self.against.is_empty()),
            "mapping and against require a surface"
        );
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct Streams {
    pub uv: Vec<glam::Vec2>,
    pub detail: Vec<glam::Vec4>,
    pub axis: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub tangents: Vec<glam::Vec4>,
}

pub(crate) enum Pixels {
    Rgb(Vec<[u8; 3]>),
    Specular(Vec<u8>),
    Rgba(Vec<[u8; 4]>),
}

impl Pixels {
    pub fn rgba(&self) -> Vec<[u8; 4]> {
        match self {
            Self::Rgba(v) => v.clone(),
            Self::Rgb(rgb) => rgb.iter().map(|&[r, g, b]| [r, g, b, 255]).collect(),
            Self::Specular(alpha) => alpha.iter().map(|&a| [255, 255, 255, a]).collect(),
        }
    }
}

pub(crate) struct Texture {
    pub digest: std::sync::OnceLock<[u8; 32]>,
    pub size: usize,
    pub pixels: Pixels,
    pub srgb: bool,
}

impl Texture {
    pub(crate) fn png(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        let specular;
        let (channels, bytes) = match &self.pixels {
            Pixels::Rgb(rgb) => (png::ColorType::Rgb, bytemuck::cast_slice::<_, u8>(rgb)),
            Pixels::Rgba(v) => (png::ColorType::Rgba, bytemuck::cast_slice(v)),
            Pixels::Specular(_) => {
                specular = self.pixels.rgba();
                (png::ColorType::Rgba, bytemuck::cast_slice(&specular))
            }
        };
        let mut encoder = png::Encoder::new(&mut data, self.size as u32, self.size as u32);
        encoder.set_color(channels);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(bytes)?;
        writer.finish()?;
        Ok(data)
    }
}

#[derive(Default)]
pub(crate) struct Prepared {
    pub(crate) ktx2: Vec<Vec<u8>>,
    inputs: BTreeSet<PathBuf>,
    pub meshes: Objects,
    pub assignments: blake3::Hasher,
    pub source_faces: BTreeMap<String, Vec<Option<Vec<usize>>>>,
    pub streams: BTreeMap<String, Streams>,
    pub textures: Vec<Texture>,
    pub(crate) extensions: BTreeSet<&'static str>,
    pub materials: BTreeMap<String, Value>,
    pub objects: BTreeMap<String, Vec<(String, usize)>>,
    pub report: Value,
}

struct Surface {
    material: Value,
    wear: crate::material::Wear,
    scale: f32,
    tile_mm: glam::Vec2,
}
impl Prepared {
    pub fn protect(&self, output: &Path) -> Result<()> {
        if output.try_exists()? {
            for input in &self.inputs {
                ensure!(
                    !crate::output::same_file(output, input)?,
                    "refusing to overwrite a material input: {}",
                    input.display()
                );
            }
        }
        Ok(())
    }

    fn texture(&mut self, size: usize, pixels: Pixels, srgb: bool) -> Value {
        let index = self.textures.len();
        self.textures.push(Texture {
            digest: Default::default(),
            size,
            pixels,
            srgb,
        });
        json!({"index":index})
    }

    fn surface(&mut self, path: &Path, recipe: crate::material::Recipe) -> Result<Surface> {
        let baked = crate::material::bake_recipe(path, recipe)?;
        let t = baked.tile;
        let ao = t.orm.iter().any(|p| p[0] != 255);
        let color = self.texture(t.size, Pixels::Rgb(t.color), true);
        let normal = self.texture(t.size, Pixels::Rgb(t.normal), false);
        let orm = self.texture(t.size, Pixels::Rgb(t.orm), false);
        let mut mat = json!({"pbrMetallicRoughness":{"baseColorTexture":color,"metallicRoughnessTexture":orm},"normalTexture":normal});
        if ao {
            mat["occlusionTexture"] = orm;
        }
        let mut ext = |key: &'static str, v: Value| {
            self.extensions.insert(key);
            mat["extensions"][key] = v;
        };
        if t.sheen > 0. {
            ext(
                "KHR_materials_sheen",
                json!({"sheenColorFactor":[t.sheen,t.sheen,t.sheen],"sheenRoughnessFactor":t.sheen_roughness}),
            );
        }
        if t.anisotropy > 0. {
            ext(
                "KHR_materials_anisotropy",
                json!({"anisotropyStrength":t.anisotropy}),
            );
        }
        if let Some(fiber) = t.fiber {
            mat["extras"]["quadsworth_fiber"] = json!(fiber);
        }
        if t.specular != 1. || !t.specular_map.is_empty() {
            let mut spec = json!({"specularFactor":t.specular});
            if !t.specular_map.is_empty() {
                spec["specularTexture"] =
                    self.texture(t.size, Pixels::Specular(t.specular_map), false);
            }
            self.extensions.insert("KHR_materials_specular");
            mat["extensions"]["KHR_materials_specular"] = spec;
        }
        Ok(Surface {
            material: mat,
            wear: baked.wear,
            scale: baked.tint_scale,
            tile_mm: t.tile_mm,
        })
    }
}

struct Layout {
    layers: Vec<Layer>,
    files: BTreeMap<PathBuf, PathBuf>,
    recipes: BTreeMap<PathBuf, crate::material::Recipe>,
    inputs: BTreeSet<PathBuf>,
}
impl Layout {
    fn validate(&self, parts: &Objects) -> Result<()> {
        let mut names = BTreeSet::new();
        for layer in &self.layers {
            layer.validate()?;
            ensure!(
                names.insert(&layer.name),
                "duplicate material {}",
                layer.name
            );
            if !layer.against.is_empty() {
                crate::scene::selection(parts, &layer.against)?;
            }
        }
        for (path, recipe) in &self.recipes {
            recipe
                .validate()
                .with_context(|| path.display().to_string())?;
        }
        Ok(())
    }

    fn read(path: &Path) -> Result<Self> {
        let mut layers: Vec<Layer> = serde_json::from_slice(&std::fs::read(path)?)?;
        let mut inputs = BTreeSet::from([path.to_path_buf()]);
        for layer in &mut layers {
            if let Some(region) = &mut layer.region {
                region
                    .validate()
                    .with_context(|| format!("region {}", layer.name))?;
                if let Some(file) = &region.pin {
                    let input = crate::parent(path).join(file);
                    let anchor: crate::regions::Region = serde_json::from_slice(
                        &std::fs::read(&input).with_context(|| input.display().to_string())?,
                    )
                    .with_context(|| format!("pin {}", input.display()))?;
                    ensure!(
                        layer.include.iter().any(|p| matches(&anchor.object, p)),
                        "pin for {} is outside layer {}",
                        anchor.object,
                        layer.name
                    );
                    region.anchor = Some(anchor);
                    inputs.insert(input);
                }
            }
        }
        let mut recipes = BTreeMap::new();
        let mut files = BTreeMap::new();
        for relative in layers.iter().filter_map(|l| l.surface.as_ref()) {
            if files.contains_key(relative) {
                continue;
            }
            let file = path.parent().unwrap().join(relative);
            let canonical = file
                .canonicalize()
                .with_context(|| file.display().to_string())?;
            inputs.insert(file);
            files.insert(relative.clone(), canonical.clone());
            if let std::collections::btree_map::Entry::Vacant(slot) = recipes.entry(canonical) {
                let recipe = crate::material::Recipe::read(slot.key())?;
                inputs.extend(recipe.images(slot.key()));
                slot.insert(recipe);
            }
        }
        Ok(Self {
            layers,
            files,
            recipes,
            inputs,
        })
    }
}

pub(crate) fn layout_inputs(path: &Path) -> Result<Vec<PathBuf>> {
    let mut inputs = Layout::read(path)?.inputs;
    inputs.remove(path);
    Ok(std::iter::once(path.to_owned()).chain(inputs).collect())
}

fn default_material() -> Value {
    json!({"pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":0.76}})
}

pub(crate) fn prepare(
    parts: &Objects,
    project: &crate::scene::Project,
    layout: Option<&Path>,
    output: Option<&Path>,
) -> Result<Prepared> {
    let mut pack = Prepared::default();
    let Some(path) = layout else {
        for (name, m) in parts {
            let mesh = m.render_split();
            pack.objects
                .insert(name.clone(), vec![(name.clone(), mesh.p.len())]);
            pack.meshes.insert(name.clone(), mesh.into_owned());
            pack.materials.insert(name.clone(), default_material());
        }
        pack.report = json!({"meshes":parts.len(),"recipes":0,"textures":0,"surfaces":{}});
        return Ok(pack);
    };
    let parsed_layout = Layout::read(path)?;
    parsed_layout.validate(parts)?;
    let Layout {
        layers: layout,
        files,
        mut recipes,
        inputs,
    } = parsed_layout;
    for input in &inputs {
        pack.inputs.insert(
            input
                .canonicalize()
                .with_context(|| input.display().to_string())?,
        );
    }
    pack.inputs.extend(inputs);
    if let Some(output) = output {
        pack.protect(output)?;
    }
    let mut surfaces = BTreeMap::new();
    let mut reports = BTreeMap::new();
    let mut contacts = BTreeMap::new();
    for layer in &layout {
        if !layer.against.is_empty() {
            let specs = [crate::collider::Obstacle::support(layer.against.clone())];
            contacts.insert(
                &layer.name,
                crate::collider::Environment::build(parts, &specs)?,
            );
        }
    }
    let has_regions =
        layout.iter().any(|l| l.region.is_some()) || parts.values().any(|m| m.finish.is_some());
    let mut splits = 0usize;
    let mut used = BTreeSet::new();
    for (name, m) in parts {
        let plan = assignment::plan(parts, name, &layout)?;
        ensure!(
            plan.missing == 0,
            "unmapped mesh {name}, {} triangles without material",
            plan.missing
        );
        if plan.batches.len() > 1 {
            splits += 1;
        }
        for batch in plan.batches {
            let layer = batch.layer;
            let key = &layer.name;
            used.insert(key);
            let faces = batch.faces.as_deref();
            if let Some(ids) = faces {
                serde_json::to_writer(&mut pack.assignments, &(name, key, ids.len()))?;
                for &id in ids {
                    pack.assignments.update(&(id as u64).to_le_bytes());
                }
            }
            let before = pack.meshes.get(key).map_or(0, |m| m.p.len());
            let mut mat = if let Some(recipe) = &layer.surface {
                let file = &files[recipe];
                let s = match surfaces.entry(file) {
                    std::collections::btree_map::Entry::Vacant(e) => {
                        let parsed = recipes.remove(file).context("missing surface recipe")?;
                        let s = pack.surface(file, parsed)?;
                        e.insert(s)
                    }
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                };
                let mapping = layer.mapping.unwrap_or_default();
                let panel = assignment::panel(project, name, m, mapping.mode)?;
                let (colored, wear) =
                    crate::wear::tint(name, m, s.wear, s.scale, panel.as_ref(), contacts.get(key))?;
                let mut mapped = crate::uv::map(&colored, &mapping, panel.as_ref(), s.tile_mm)
                    .with_context(|| format!("mapping {name}"))?;
                if let Some(f) = faces {
                    assignment::subset(&mut mapped, f);
                }
                pack.meshes
                    .entry(key.clone())
                    .or_default()
                    .append(&mapped.mesh);
                let stream = pack.streams.entry(key.clone()).or_default();
                stream.normals.extend(mapped.normals);
                stream.uv.extend(mapped.uv);
                stream.tangents.extend(mapped.tangents);
                let r=reports.entry(key).or_insert_with(||json!({"recipe":recipe,"mode":mapping.mode,"tile_mm":s.tile_mm,"objects":0,"max_anisotropy":0.}));
                if !mapped.report["relaxation"].is_null() {
                    r["relaxation"][name] = mapped.report["relaxation"].clone();
                }
                if !mapped.report["flow"].is_null() {
                    r["flow"][name] = mapped.report["flow"].clone();
                }
                if wear["rays"].as_u64().unwrap_or(0) > 0
                    || !layer.against.is_empty()
                    || s.wear.crease_weight > 0.
                {
                    r["wear"][name] = wear;
                }
                if faces.is_some() {
                    r["partitions"][name] = json!({"triangles":mapped.mesh.f.len(),"source_triangles":m.f.len(),"mapping_scope":"whole_source"});
                }
                mapped.report["triangles"] = json!(mapped.mesh.f.len());
                r["objects"] = json!(r["objects"].as_u64().unwrap() + 1);
                for stat in [
                    "triangles",
                    "seam_splits",
                    "seam_edges",
                    "unexpected_seams",
                    "tangent_only_seams",
                    "singular_triangles",
                    "degenerate_triangles",
                    "fallback_tangents",
                ] {
                    r[stat] = json!(
                        r[stat].as_u64().unwrap_or(0) + mapped.report[stat].as_u64().unwrap_or(0)
                    );
                }
                if mapped.report["max_anisotropy"].as_f64() > r["max_anisotropy"].as_f64() {
                    r["max_anisotropy"] = mapped.report["max_anisotropy"].clone();
                    r["worst_object"] = json!(name);
                    r["worst_metrics"] = mapped.report;
                }
                s.material.clone()
            } else {
                let out = pack.meshes.entry(key.clone()).or_default();
                if has_regions {
                    assignment::constant(out, &mut pack.streams, key, &m.render_split(), faces);
                } else {
                    out.append(m);
                }
                json!({"pbrMetallicRoughness":{"metallicFactor":layer.metallic,"roughnessFactor":layer.roughness}})
            };
            pack.objects
                .entry(key.clone())
                .or_default()
                .push((name.clone(), pack.meshes[key].p.len() - before));
            pack.source_faces
                .entry(key.clone())
                .or_default()
                .push(batch.faces);
            mat["name"] = json!(key);
            mat["doubleSided"] = json!(layer.double_sided);
            pack.materials.entry(key.clone()).or_insert(mat);
        }
    }
    for layer in &layout {
        if layer.region.is_some()
            && !used.contains(&layer.name)
            && parts
                .keys()
                .any(|n| layer.include.iter().any(|p| matches(n, p)))
        {
            anyhow::bail!("empty or shadowed material region {}", layer.name);
        }
    }
    pack.report = json!({"source_objects":parts.len(),"split_objects":splits,"meshes":pack.meshes.len(),"recipes":surfaces.len(),"textures":pack.textures.len(),"surfaces":reports});
    Ok(pack)
}

pub fn arranged_export(
    parts: &Objects,
    project: &crate::scene::Project,
    path: &Path,
    output: &Path,
) -> Result<Value> {
    let pack = prepare(parts, project, Some(path), Some(output))?;
    write_glb(&pack.meshes, output, &pack)?;
    Ok(pack.report)
}

pub fn export(parts: &Objects, path: &Path) -> Result<()> {
    write_glb(parts, path, &Prepared::default())
}
pub(crate) fn write_glb(parts: &Objects, path: &Path, pack: &Prepared) -> Result<()> {
    encode(
        parts.iter(),
        pack,
        pack.materials.values().collect(),
        pack.textures.iter().map(Texture::png),
        || Ok(std::io::BufWriter::new(std::fs::File::create(path)?)),
    )
}
pub(crate) fn chunk(pack: &Prepared, name: &String) -> Result<Vec<u8>> {
    fn remap<'a>(v: &mut Value, all: &'a [Texture], used: &mut Vec<&'a Texture>) -> Result<()> {
        if let Some(map) = v.as_object_mut() {
            if let Some(i) = map.get_mut("index") {
                let texture = all
                    .get(i.as_u64().context("invalid texture index")? as usize)
                    .context("missing texture")?;
                *i = json!(used.len());
                used.push(texture);
            }
            for entry in map.values_mut() {
                remap(entry, all, used)?;
            }
        }
        Ok(())
    }
    let mut material = pack.materials[name].clone();
    let mut used = vec![];
    remap(&mut material, &pack.textures, &mut used)?;
    let mut bytes = vec![];
    encode(
        std::iter::once((name, &pack.meshes[name])),
        pack,
        vec![&material],
        used.into_iter().map(Texture::png),
        || Ok(&mut bytes),
    )?;
    Ok(bytes)
}
pub(crate) fn preview(pack: &Prepared, maps: &[PathBuf]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    encode(
        pack.meshes.iter(),
        pack,
        pack.materials.values().collect(),
        maps.iter().map(|p| Ok(std::fs::read(p)?)),
        || Ok(&mut bytes),
    )?;
    Ok(bytes)
}
fn encode<'a, W: Write>(
    parts: impl Iterator<Item = (&'a String, &'a crate::mesh::Mesh)>,
    pack: &Prepared,
    materials: Vec<&Value>,
    textures_used: impl Iterator<Item = Result<Vec<u8>>>,
    make_writer: impl FnOnce() -> Result<W>,
) -> Result<()> {
    let materials = (!materials.is_empty()).then_some(materials);
    let (mut nodes, mut meshes, mut accessors, mut views) = (vec![], vec![], vec![], vec![]);
    let mut bin = Vec::new();
    for (name, m) in parts {
        let m = m.render_split();
        let id = nodes.len();
        let a = accessors.len();
        nodes.push(json!({"mesh":id,"name":name}));
        meshes.push(json!({"name":name,"primitives":[{"attributes":{"POSITION":a,"NORMAL":a+1,"COLOR_0":a+3},"indices":a+2,"material":if materials.is_some(){id}else{0}}]}));
        let [low, high] = m.bounds().map(|v| v / 1000.);
        let count = m.p.len();
        for idx in 0..4 {
            let start = bin.len();
            let slot = views.len();
            if idx == 2 {
                for i in m.f.iter().flatten() {
                    bin.extend(i.to_le_bytes());
                }
                accessors.push(json!({"bufferView":slot,"componentType":5125,"count":m.f.len()*3,"type":"SCALAR"}));
            } else {
                let normals;
                let points = match idx {
                    0 => &m.p,
                    1 => {
                        if let Some(s) = pack.streams.get(name) {
                            &s.normals
                        } else {
                            normals = m.shading_normals();
                            &normals
                        }
                    }
                    _ => &m.colors,
                };
                for &v in points {
                    for x in v.to_array() {
                        bin.extend(if idx == 0 { x / 1000. } else { x }.to_le_bytes());
                    }
                }
                let mut attr =
                    json!({"bufferView":slot,"componentType":5126,"count":count,"type":"VEC3"});
                if idx == 0 {
                    attr["min"] = json!(low);
                    attr["max"] = json!(high);
                }
                accessors.push(attr);
            }
            views.push(json!({"buffer":0,"byteOffset":start,"byteLength":bin.len()-start,"target":if idx==2{34963}else{34962}}));
        }
        if let Some(s) = pack.streams.get(name)
            && !s.uv.is_empty()
        {
            ensure!(
                s.uv.len() == count && s.tangents.len() == count && s.normals.len() == count,
                "invalid texture streams"
            );
            ensure!(
                (s.detail.is_empty() && s.axis.is_empty())
                    || (s.detail.len() == count && s.axis.len() == count),
                "incomplete directional attributes"
            );
            for (key, kind, bytes) in [
                (
                    "_QW_DETAIL",
                    "VEC4",
                    bytemuck::cast_slice::<_, u8>(&s.detail),
                ),
                ("_QW_AXIS", "VEC3", bytemuck::cast_slice(&s.axis)),
                ("TEXCOORD_0", "VEC2", bytemuck::cast_slice::<_, u8>(&s.uv)),
                ("TANGENT", "VEC4", bytemuck::cast_slice(&s.tangents)),
            ] {
                if bytes.is_empty() {
                    continue;
                }
                meshes[id]["primitives"][0]["attributes"][key] = json!(accessors.len());
                accessors.push(json!({"bufferView":views.len(),"componentType":5126,"count":count,"type":kind}));
                views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len(),"target":34962}));
                bin.extend_from_slice(bytes);
            }
        }
    }
    let mut images = Vec::new();
    let mut textures = Vec::new();
    for image in textures_used {
        let png;
        let bytes = if pack.ktx2.is_empty() {
            textures.push(json!({"source":images.len(),"sampler":0}));
            images.push(json!({"bufferView":views.len(),"mimeType":"image/png"}));
            png = image?;
            &png
        } else {
            let i = images.len();
            textures.push(json!({"extensions":{"KHR_texture_basisu":{"source":i}},"sampler":0}));
            images.push(json!({"bufferView":views.len(),"mimeType":"image/ktx2"}));
            &pack.ktx2[i]
        };
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
    }
    let mut doc = json!({
        "asset":{"version":"2.0","generator":"Quadsworth"},
        "scene":0,"scenes":[{"nodes":(0..nodes.len()).collect::<Vec<_>>()}],"nodes":nodes,
        "materials":materials.map_or_else(||json!([default_material()]),|m|json!(m)),
        "meshes":meshes,"accessors":accessors,"bufferViews":views,"buffers":[{"byteLength":bin.len()}]
    });
    if !images.is_empty() {
        doc["images"] = json!(images);
        doc["textures"] = json!(textures);
        doc["samplers"] = json!([{"magFilter":9729,"minFilter":9987,"wrapS":10497,"wrapT":10497}]);
    }
    if !pack.ktx2.is_empty() {
        doc["extensionsRequired"] = json!(["KHR_texture_basisu"]);
    }
    if !pack.extensions.is_empty() {
        doc["extensionsUsed"] = json!(pack.extensions);
    }
    let mut json = serde_json::to_vec(&doc)?;
    json.resize(json.len().next_multiple_of(4), b' ');
    let length = u32::try_from(28 + json.len() + bin.len())?;

    let mut f = make_writer()?;
    f.write_all(b"glTF")?;
    for n in [2, length, json.len() as u32] {
        f.write_all(&n.to_le_bytes())?;
    }
    f.write_all(b"JSON")?;
    f.write_all(&json)?;
    f.write_all(&(bin.len() as u32).to_le_bytes())?;
    f.write_all(b"BIN\0")?;
    f.write_all(&bin)?;
    f.flush()?;
    Ok(())
}

#[cfg(test)]
mod preparation {
    use super::*;
    use crate::scene::Project;
    use std::fs;

    #[test]
    fn import_handles_deep_instances_and_rejects_cycles() -> Result<()> {
        let encode = |nodes: Vec<Value>| -> Result<Vec<u8>> {
            let doc = json!({
                "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":nodes,
                "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
                "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
                "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]
            });
            let vertices = [Vec3::ZERO, Vec3::X, Vec3::Y];
            Ok(gltf::binary::Glb {
                header: gltf::binary::Header {
                    magic: *b"glTF",
                    version: 2,
                    length: 0,
                },
                json: serde_json::to_vec(&doc)?.into(),
                bin: Some(bytemuck::cast_slice(&vertices).into()),
            }
            .to_vec()?)
        };
        let looped = encode(vec![json!({"children":[1]}), json!({"children":[0]})])?;
        assert!(load(&looped).is_err());
        let n = 10000;
        let mut nodes: Vec<_> = (0..n).map(|i| json!({"children":[i+1]})).collect();
        nodes.push(json!({"children":[n+1,n+2],"translation":[1,0,0]}));
        nodes.push(json!({"mesh":0}));
        nodes.push(json!({"mesh":0,"translation":[2,0,0]}));
        let parts = load(&encode(nodes)?)?;
        assert_eq!(parts.len(), 2);
        assert_eq!(parts["base"].p[0].x, 1000.);
        assert_eq!(parts[&format!("base_{}", n + 2)].p[0].x, 3000.);
        Ok(())
    }

    #[test]
    fn finish_evidence_follows_content_across_directories() -> Result<()> {
        let (mut parts, project) = fixture();
        let dir = std::env::temp_dir().join(format!("qw-revision-{}", std::process::id()));
        for name in ["first", "second"] {
            let path = dir.join(name);
            fs::create_dir_all(&path)?;
            fs::write(path.join("recipe.json"), r#"{"size":16,"tile_mm":[2,2]}"#)?;
            fs::write(
                path.join("layout.json"),
                r#"[{"name":"mark","roughness":0.5,"region":{"mask_min":0.2},"include":["left"]},{"name":"paint","roughness":0.5,"surface":"recipe.json","include":["*"]}]"#,
            )?;
        }
        let revision = |parts: &Objects, sub: &str| {
            crate::gpu_material::revision(&prepare(
                parts,
                &project,
                Some(&dir.join(sub).join("layout.json")),
                None,
            )?)
        };
        parts.get_mut("left").unwrap().mask[2] = 1.;
        let first = revision(&parts, "first")?;
        assert_eq!(first, revision(&parts, "second")?);
        parts.get_mut("left").unwrap().mask.swap(2, 3);
        let moved = revision(&parts, "first")?;
        assert_ne!(first, moved);
        parts.get_mut("left").unwrap().colors[0] = Vec3::ZERO;
        assert_ne!(moved, revision(&parts, "first")?);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn directional_glb_round_trip() -> Result<()> {
        let (parts, _) = fixture();
        let mut pack = Prepared::default();
        let mesh = &parts["left"];
        let n = mesh.p.len();
        pack.streams.insert(
            "left".into(),
            Streams {
                uv: vec![glam::Vec2::ZERO; n],
                detail: vec![glam::Vec4::ONE; n],
                axis: vec![Vec3::X; n],
                normals: mesh.shading_normals(),
                tangents: vec![glam::Vec4::new(1., 0., 0., 1.); n],
            },
        );
        let mut bytes = vec![];
        encode(parts.iter(), &pack, vec![], std::iter::empty(), || {
            Ok(&mut bytes)
        })?;
        let doc = gltf::Gltf::from_slice(&bytes)?;
        let prim = doc.meshes().next().unwrap().primitives().next().unwrap();
        for key in ["QW_AXIS", "QW_DETAIL"] {
            assert_eq!(
                prim.get(&gltf::Semantic::Extras(key.into()))
                    .unwrap()
                    .count(),
                n
            );
        }
        assert_eq!(load(&bytes)?.len(), parts.len());
        Ok(())
    }

    fn fixture() -> (Objects, Project) {
        let m = Mesh {
            p: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            f: vec![[0, 1, 2], [0, 3, 1]],
            colors: vec![Vec3::new(0.4, 0.8, 0.6); 4],
            mask: vec![0.; 4],
            ..Default::default()
        };
        let project = Project {
            version: Project::VERSION,
            source: None,
            primitive: None,
            cursor: 0,
            history: vec![],
        };
        (
            Objects::from([
                ("left".into(), m.clone()),
                ("right".into(), m.clone()),
                ("tip".into(), m),
            ]),
            project,
        )
    }

    #[test]
    fn material_regions_preserve_normals_and_track_pins() -> Result<()> {
        let (mut parts, project) = fixture();
        let dir = std::env::temp_dir().join(format!("qw-regions-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let path = dir.join("layout.json");
        let pin = dir.join("patch.json");
        let a = crate::regions::pin(&parts["left"], "left", Vec3::new(0.33, 0.33, 0.), 0.1)?;
        fs::write(&pin, serde_json::to_vec(&a)?)?;
        fs::write(dir.join("tile.json"), r#"{"tile_mm":[2,2],"size":16}"#)?;
        fs::write(&path,json!([
          {"name":"detail","region":{"pin":"patch.json","color_min":[0.2,0.3,0.3]},"include":["left"],"roughness":0.4,"surface":"tile.json"},
          {"name":"base","include":["*"],"roughness":0.65}
       ]).to_string())?;
        assert!(layout_inputs(&path)?.contains(&pin));
        let opts = AuditOptions {
            max_anisotropy: 3.,
            max_density_ratio: 2.,
            target_texels_mm: None,
            fail_on_issues: false,
        };
        let a = audit(&parts, &project, &path, &opts)?;
        assert_eq!(a["textured_triangles"], 1);
        assert_eq!(a["catch_all_triangles"], 5);
        assert_eq!(a["constant_triangles"], 5);
        assert_eq!(a["split_objects"], 1);
        assert_eq!(a["assignments"][0]["mapping"]["texels_mm"], 8.);
        let p = prepare(&parts, &project, Some(&path), None)?;
        assert_eq!(p.meshes["base"].f.len(), 5);
        assert_eq!(p.meshes["detail"].f.len(), 1);
        assert_eq!(p.streams["base"].normals[0], p.streams["detail"].normals[0]);
        assert_eq!(p.streams["base"].normals[0], parts["left"].normals()[0]);
        arranged_export(&parts, &project, &path, &dir.join("split.glb"))?;
        assert_eq!(
            load(&fs::read(dir.join("split.glb"))?)?
                .values()
                .map(|m| m.f.len())
                .sum::<usize>(),
            6
        );
        for v in &mut parts.get_mut("left").unwrap().p {
            *v += Vec3::splat(10.);
        }
        assert_eq!(
            audit(&parts, &project, &path, &opts)?["textured_triangles"],
            1
        );
        parts.get_mut("left").unwrap().f.swap(0, 1);
        assert!(prepare(&parts, &project, Some(&path), None).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn audit_counts_partial_coverage_density_and_distortion() -> Result<()> {
        let (mut parts, project) = fixture();
        let dir = std::env::temp_dir().join(format!("qw-coverage-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let path = dir.join("layout.json");
        let left = parts.get_mut("left").unwrap();
        left.mask[2] = 1.;
        fs::write(dir.join("tile.json"), r#"{"tile_mm":[2,2],"size":16}"#)?;
        let mut layers = json!([
           {"name":"detail","region":{"center_mm":[0.3,0.3,0],"radii_mm":[1,1,0.1],"mask_min":0.2},"include":["left"],"roughness":0.4,"surface":"tile.json"},
           {"name":"unused","include":["ghost"],"roughness":0.4}
        ]);
        fs::write(&path, layers.to_string())?;
        let opts = AuditOptions {
            max_anisotropy: 2.,
            max_density_ratio: 2.,
            target_texels_mm: Some(2.),
            fail_on_issues: false,
        };
        let a = audit(&parts, &project, &path, &opts)?;
        assert_eq!(a["unassigned_triangles"], 5);
        assert_eq!(a["unused"], json!(["unused"]));
        assert_eq!(a["density_outliers"], 1);
        assert_eq!(a["passed"], false);
        assert!(prepare(&parts, &project, Some(&path), None).is_err());
        layers[0]["mapping"] = json!({"mode":"planar","axis":"y"});
        fs::write(&path, layers.to_string())?;
        assert_eq!(
            audit(&parts, &project, &path, &opts)?["invalid_triangles"],
            1
        );
        layers[0]["region"]["radii_mm"] = json!([0, 0, 0]);
        fs::write(&path, layers.to_string())?;
        assert!(audit(&parts, &project, &path, &opts).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn constant_material_preserves_vertices_and_colors() {
        let (parts, project) = fixture();
        let p = prepare(&parts, &project, None, None).unwrap();
        assert_eq!(p.meshes.len(), parts.len());
        assert!(p.streams.is_empty() && p.textures.is_empty());
        for (name, m) in &parts {
            assert_eq!(m.colors, p.meshes[name].colors);
            assert_eq!(m.p, p.meshes[name].p);
            assert_eq!(p.materials[name], default_material());
            assert_eq!(p.objects[name], [(name.clone(), m.p.len())]);
        }
    }

    #[test]
    fn canonical_recipe_reuse_and_object_ranges_match_glb() -> Result<()> {
        let (parts, project) = fixture();
        let dir = std::env::temp_dir().join(format!("qw-pbr-prepare-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let layout = dir.join("layout.json");
        let recipe = dir.join("finish.json");
        let file = dir.join("out.glb");
        fs::write(&recipe, json!({"tile_mm":[10,10],"size":16}).to_string())?;
        fs::write(&layout,json!([
            {"name":"face","include":["left","right"],"surface":"finish.json","roughness":0.36},
            {"name":"rim","include":["tip"],"surface":"./finish.json","roughness":0.8,"double_sided":true}
        ]).to_string())?;
        let p = prepare(&parts, &project, Some(&layout), None)?;
        assert_eq!(p.report["recipes"], 1);
        assert_eq!(p.textures.len(), 3);
        assert_eq!(
            p.objects["face"],
            [("left".to_owned(), 6), ("right".to_owned(), 6)]
        );
        assert_eq!(p.meshes["face"].p.len(), 12);
        assert_eq!(p.streams["face"].tangents.len(), 12);
        assert_eq!(
            p.materials["face"]["normalTexture"],
            p.materials["rim"]["normalTexture"]
        );
        assert!(p.textures[0].srgb && !p.textures[1].srgb && !p.textures[2].srgb);
        assert_eq!(p.report, arranged_export(&parts, &project, &layout, &file)?);
        let bytes = fs::read(file)?;
        let end = 20 + u32::from_le_bytes(bytes[12..16].try_into()?) as usize;
        let doc: Value = serde_json::from_slice(&bytes[20..end])?;
        for (i, mat) in p.materials.values().enumerate() {
            assert_eq!(&doc["materials"][i], mat);
        }
        assert!(prepare(&parts, &project, Some(&layout), Some(&layout)).is_err());
        assert!(prepare(&parts, &project, Some(&layout), Some(&recipe)).is_err());
        #[cfg(unix)]
        {
            let alias = dir.join("aliased.glb");
            fs::hard_link(&recipe, &alias)?;
            assert!(prepare(&parts, &project, Some(&layout), Some(&alias)).is_err());
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn layout_aliases_and_source_protection_survive_cache_reuse() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (parts, project) = fixture();
        let dir = std::env::temp_dir()
            .canonicalize()?
            .join(format!("qw-linked-layout-{}", std::process::id()));
        let recipes = dir.join("recipes");
        fs::create_dir_all(&recipes)?;
        let image = recipes.join("source.png");
        let linked_map = recipes.join("input.png");
        let alias = dir.join("finish.json");
        let recipe = recipes.join("tile.json");
        let path = dir.join("layout.json");
        let layout = recipes.join("materials.json");
        crate::reference_image::Image {
            width: 2,
            height: 2,
            rgba: vec![[88, 112, 172, 255]; 4],
        }
        .save(&image)?;
        symlink("source.png", &linked_map)?;
        symlink("recipes/tile.json", &alias)?;
        symlink("recipes/materials.json", &path)?;
        fs::write(
            &layout,
            json!([
                {"name":"a","include":["left","right"],"surface":"finish.json","roughness":0.6},
                {"name":"b","include":["tip"],"surface":"finish.json","roughness":0.8}
            ])
            .to_string(),
        )?;
        fs::write(&recipe,json!({"tile_mm":[2,4],"size":16,"maps":{"base_color":"input.png","roughness":"input.png","metallic":"input.png"}}).to_string())?;
        let inputs = layout_inputs(&path)?;
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[0], path);
        assert!(inputs.contains(&alias) && inputs.contains(&linked_map));
        let s = prepare(&parts, &project, Some(&path), None)?;
        assert_eq!(s.report["recipes"], 1);
        s.protect(&dir.join("render.png"))?;
        for source in [&layout, &recipe, &image, &alias, &path, &linked_map] {
            assert!(s.protect(source).is_err());
        }
        let out = dir.join("output.png");
        fs::hard_link(&image, &out)?;
        assert!(s.protect(&out).is_err());
        let other = dir.join("other.png");
        fs::copy(&image, &other)?;
        fs::remove_file(&linked_map)?;
        symlink(&other, &linked_map)?;
        assert!(s.protect(&image).is_err());
        assert!(s.protect(&other).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
