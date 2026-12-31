use crate::{
    mesh::{CLAY, Mesh},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use serde_json::json;
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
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
    for node in scene.nodes() {
        visit(node, Mat4::IDENTITY, data, &mut out)?;
    }
    ensure!(!out.is_empty(), "no static meshes");
    Ok(out)
}
fn visit(node: gltf::Node, parent: Mat4, data: &[u8], out: &mut Objects) -> Result<()> {
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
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
    for child in node.children() {
        visit(child, world, data, out)?;
    }
    Ok(())
}

pub fn matches(name: &str, pattern: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or(name == pattern, |prefix| name.starts_with(prefix))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    name: String,
    include: Vec<String>,
    roughness: f32,
    #[serde(default)]
    metallic: f32,
    #[serde(default)]
    double_sided: bool,
}

pub fn arrange(parts: &Objects, path: &Path) -> Result<(Objects, Vec<serde_json::Value>)> {
    let layout: Vec<Layer> = serde_json::from_slice(&std::fs::read(path)?)?;
    let mut merged = Objects::new();
    let mut materials = std::collections::BTreeMap::new();
    for layer in &layout {
        ensure!(
            !layer.name.is_empty()
                && !layer.include.is_empty()
                && (0.0..=1.).contains(&layer.roughness)
                && (0.0..=1.).contains(&layer.metallic),
            "invalid material {}",
            layer.name
        );
        let material = json!({"name":layer.name,"doubleSided":layer.double_sided,"pbrMetallicRoughness":{"metallicFactor":layer.metallic,"roughnessFactor":layer.roughness}});
        ensure!(
            materials.insert(layer.name.clone(), material).is_none(),
            "duplicate material {}",
            layer.name
        );
    }
    for (name, mesh) in parts {
        let layer = layout
            .iter()
            .find(|layer| layer.include.iter().any(|pattern| matches(name, pattern)))
            .with_context(|| format!("unmapped mesh {name}"))?;
        merged.entry(layer.name.clone()).or_default().append(mesh);
    }
    materials.retain(|name, _| merged.contains_key(name));
    Ok((merged, materials.into_values().collect()))
}

pub fn export(parts: &Objects, path: &Path, materials: Option<&[serde_json::Value]>) -> Result<()> {
    let (mut nodes, mut meshes, mut accessors, mut views) = (vec![], vec![], vec![], vec![]);
    let mut bin = Vec::new();
    for (name, m) in parts {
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
                        normals = m.normals();
                        &normals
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
    }
    let mut json = serde_json::to_vec(&json!({
        "asset":{"version":"2.0","generator":"Quadsworth"},
        "scene":0,"scenes":[{"nodes":(0..nodes.len()).collect::<Vec<_>>()}],"nodes":nodes,
        "materials":materials.unwrap_or(&[json!({"pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":0.76}})]),
        "meshes":meshes,"accessors":accessors,"bufferViews":views,"buffers":[{"byteLength":bin.len()}]
    }))?;
    json.resize(json.len().next_multiple_of(4), b' ');
    let length = u32::try_from(28 + json.len() + bin.len())?;
    let mut f = BufWriter::new(File::create(path)?);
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
