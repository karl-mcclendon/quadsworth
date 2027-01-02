use super::*;
use crate::{
    glb::{Pixels, Texture},
    material::linear,
};
struct Layer<'a> {
    name: &'a str,
    mesh: &'a Mesh,
    stream: Option<&'a glb::Streams>,
    base: Option<&'a Texture>,
    normal: Option<&'a Texture>,
    orm: Option<&'a Texture>,
    factors: Vec3,
    plain: Vec<Vec3>,
    strength: f32,
    finish: Vec3,
    specular: Option<&'a Texture>,
    fiber: Option<crate::material::Fiber>,
}
pub(super) struct Library<'a> {
    layers: Vec<Layer<'a>>,
    faces: BTreeMap<String, Vec<(usize, usize)>>,
    pub families: BTreeMap<String, (String, usize)>,
    pub ids: BTreeMap<String, u32>,
    pub hashes: BTreeMap<String, blake3::Hash>,
}
#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub flow: Vec3,
    pub finish: Vec3,
    pub color: Vec3,
    pub normal: Vec3,
    pub orm: Vec3,
    pub curvature: f32,
    pub id: u32,
}
pub(super) fn basis(n: Vec3, t: Vec4) -> glam::Mat3 {
    let u = (t.truncate() - n * n.dot(t.truncate()))
        .try_normalize()
        .unwrap_or_else(|| n.any_orthonormal_vector());
    glam::Mat3::from_cols(u, n.cross(u) * t.w.signum(), n)
}
fn texture(t: &Texture, uv: Vec2) -> Vec3 {
    let p = uv.fract_gl() * t.size as f32 - Vec2::splat(0.5);
    let a = p.floor().as_ivec2();
    let frac = p - p.floor();
    let fetch = |x: i32, y: i32| {
        let i =
            y.rem_euclid(t.size as i32) as usize * t.size + x.rem_euclid(t.size as i32) as usize;
        let v = match &t.pixels {
            Pixels::Rgb(pixels) => Vec3::from(pixels[i].map(|v| v as f32 / 255.)),
            Pixels::Specular(v) => Vec3::splat(v[i] as f32 / 255.),
            Pixels::Rgba(_) => unreachable!(),
        };
        if t.srgb { v.map(linear) } else { v }
    };
    let row = |y| fetch(a.x, y).lerp(fetch(a.x + 1, y), frac.x);
    row(a.y).lerp(row(a.y + 1), frac.y)
}
impl<'a> Library<'a> {
    pub fn new(src: &'a Model, pack: &'a glb::Prepared) -> Result<Self> {
        let parts = &src.parts;
        let mut families = BTreeMap::new();
        for edit in src.project.history[..src.project.cursor]
            .iter()
            .flat_map(scene::Edit::steps)
        {
            if let scene::Edit::Groom(g) = edit {
                for (name, base, cols) in g.families() {
                    if let Some(m) = parts.get(&name)
                        && m.p.len() >= cols * 2 + 2
                        && (m.p.len() - 2).is_multiple_of(cols)
                    {
                        families.insert(name, (base, cols));
                    }
                }
            }
        }
        let mut layers = vec![];
        let mut faces: BTreeMap<_, _> = parts
            .iter()
            .map(|(n, m)| (n.clone(), vec![(usize::MAX, 0); m.f.len()]))
            .collect();
        let mut hashes: BTreeMap<_, _> = parts
            .iter()
            .map(|(n, m)| {
                let mut h = blake3::Hasher::new();
                h.update(m.geometry_hash().as_bytes());
                (n.clone(), h)
            })
            .collect();
        let digests: Vec<_> = pack
            .textures
            .iter()
            .map(|t| match &t.pixels {
                Pixels::Rgb(p) => blake3::hash(bytemuck::cast_slice(p)),
                Pixels::Rgba(p) => blake3::hash(bytemuck::cast_slice(p)),
                Pixels::Specular(p) => blake3::hash(p),
            })
            .collect();
        for (key, m) in &pack.meshes {
            let mat = &pack.materials[key];
            let pbr = &mat["pbrMetallicRoughness"];
            let mut hash = blake3::Hasher::new();
            hash.update(&serde_json::to_vec(&(mat, layers.len()))?);
            let mut get = |v: &Value| {
                let i = v["index"].as_u64()? as usize;
                hash.update(digests[i].as_bytes());
                Some(&pack.textures[i])
            };
            let s = pack.streams.get(key);
            let spec = &mat["extensions"]["KHR_materials_specular"];
            let sheen = &mat["extensions"]["KHR_materials_sheen"];
            let layer = Layer {
                name: key,
                finish: Vec3::new(
                    spec["specularFactor"].as_f64().unwrap_or(1.) as f32,
                    sheen["sheenColorFactor"][0].as_f64().unwrap_or_default() as f32,
                    sheen["sheenRoughnessFactor"].as_f64().unwrap_or_default() as f32,
                ),
                specular: get(&spec["specularTexture"]),
                fiber: mat["extras"]
                    .get("quadsworth_fiber")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()?,
                mesh: m,
                strength: mat["extensions"]["KHR_materials_anisotropy"]["anisotropyStrength"]
                    .as_f64()
                    .unwrap_or_default() as f32,
                plain: if s.is_none() {
                    m.shading_normals()
                } else {
                    vec![]
                },
                stream: s,
                base: get(&pbr["baseColorTexture"]),
                normal: get(&mat["normalTexture"]),
                orm: get(&pbr["metallicRoughnessTexture"]),
                factors: Vec3::new(
                    1.,
                    pbr["roughnessFactor"].as_f64().unwrap_or(1.) as f32,
                    pbr["metallicFactor"].as_f64().unwrap_or(1.) as f32,
                ),
            };
            let mut face = 0;
            let mut start = 0;
            for (idx, (name, count)) in pack.objects[key].iter().enumerate() {
                let map = faces.get_mut(name).unwrap();
                let subset = pack.source_faces.get(key).and_then(|v| v[idx].as_ref());
                let h = hashes.get_mut(name).unwrap();
                h.update(hash.finalize().as_bytes());
                let range = start..start + count;
                h.update(bytemuck::cast_slice(&m.colors[range.clone()]));
                if s.is_none() {
                    h.update(bytemuck::cast_slice(&layer.plain[range.clone()]));
                }
                if let Some(s) = s {
                    h.update(bytemuck::cast_slice(&s.uv[range.clone()]));
                    h.update(bytemuck::cast_slice(&s.normals[range.clone()]));
                    h.update(bytemuck::cast_slice(&s.tangents[range.clone()]));
                }
                for i in 0..subset.map_or(map.len(), Vec::len) {
                    let f = subset.map_or(i, |v| v[i]);
                    map[f] = (layers.len(), face);
                    ensure!(
                        m.f[face].map(|j| m.p[j as usize])
                            == parts[name].f[f].map(|j| parts[name].p[j as usize]),
                        "material face mismatch on {name}"
                    );
                    h.update(&(f as u64).to_le_bytes());
                    h.update(bytemuck::bytes_of(&m.f[face].map(|j| j - start as u32)));
                    face += 1;
                }
                start += count;
            }
            layers.push(layer);
        }
        ensure!(
            faces.values().flatten().all(|&(i, _)| i < layers.len()),
            "source layout leaves faces unassigned"
        );
        Ok(Self {
            layers,
            faces,
            families,
            ids: parts
                .keys()
                .enumerate()
                .map(|(i, k)| (k.clone(), i as u32))
                .collect(),
            hashes: hashes.into_iter().map(|(k, h)| (k, h.finalize())).collect(),
        })
    }
    pub fn sample(&self, name: &str, f: usize, hit: &Projection) -> Sample {
        self.interpolate(
            name,
            f,
            Vec3::from(hit.barycentric.map(|v| v as f32)),
            hit.normal.as_vec3(),
        )
    }
    pub fn fiber(&self, name: &str) -> Option<crate::material::Fiber> {
        self.layers[self.material(name)].fiber
    }
    pub fn dominant(&self, job: &Job, pixels: &[raster::Pixel]) -> Result<&str> {
        if pixels.is_empty() {
            let name = job
                .sources
                .first()
                .context("missing source for untextured part")?;
            return Ok(self.layers[self.material(name)].name);
        }
        let mut counts = BTreeMap::<u32, usize>::new();
        for p in pixels {
            let [lo, mid, hi] = p.id;
            *counts
                .entry(u32::from_le_bytes([lo, mid, hi, 0]))
                .or_default() += 1;
        }
        let (id, _) = counts
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .context("missing material")?;
        let layer = id
            .checked_sub(1)
            .and_then(|i| self.layers.get(i as usize))
            .context("invalid baked material index")?;
        Ok(layer.name)
    }
    pub fn material(&self, name: &str) -> usize {
        self.faces[name][0].0
    }
    pub fn interpolate(&self, name: &str, f: usize, b: Vec3, normal: Vec3) -> Sample {
        let (id, tri) = self.faces[name][f];
        let l = &self.layers[id];
        let [i, j, k] = l.mesh.f[tri].map(|v| v as usize);
        let [x, y, z] = b.to_array();
        let mix = |v: &[Vec3]| v[i] * x + v[j] * y + v[k] * z;
        let normals = l.stream.map_or(&l.plain, |s| &s.normals);
        let mut out = Sample {
            normal: mix(normals).try_normalize().unwrap_or(normal),
            flow: Vec3::ZERO,
            finish: l.finish,
            color: mix(&l.mesh.colors),
            orm: l.factors,
            curvature: 0.,
            id: id as u32 + 1,
        };
        if let Some(s) = l.stream {
            let uv = s.uv[i] * x + s.uv[j] * y + s.uv[k] * z;
            if let Some(t) = l.specular {
                out.finish.x *= texture(t, uv).x;
            }
            if l.strength > 0. {
                let tangent =
                    (s.tangents[i] * x + s.tangents[j] * y + s.tangents[k] * z).truncate();
                out.flow = tangent.normalize_or_zero() * l.strength;
            }
            if let Some(t) = l.base {
                out.color *= texture(t, uv);
            }
            if let Some(t) = l.orm {
                out.orm *= texture(t, uv);
            }

            if let Some(t) = l.normal {
                let frame = basis(
                    out.normal,
                    s.tangents[i] * x + s.tangents[j] * y + s.tangents[k] * z,
                );
                out.normal = (frame * (texture(t, uv) * 2. - Vec3::ONE)).normalize_or_zero();
            }
        }
        for (a, b) in [(i, j), (j, k), (k, i)] {
            let d = l.mesh.p[a] - l.mesh.p[b];
            out.curvature += d.dot(normals[a] - normals[b]) / d.length_squared().max(1e-8) / 3.;
        }
        out
    }
}
