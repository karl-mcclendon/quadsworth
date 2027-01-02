use super::*;
use crate::material::Fiber;
use std::f32::consts::TAU;

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub(super) struct Micro {
    pub period_mm: f32,
    pub contrast: f32,
    pub slope: f32,
    #[serde(default)]
    pub axis: Option<Vec3>,
}
impl Micro {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.period_mm > 0.
                && self.period_mm.is_finite()
                && (0.0..=1.).contains(&self.contrast)
                && (0.0..=1.).contains(&self.slope)
                && self.axis.is_none_or(|v| v.try_normalize().is_some()),
            "expected positive micro period_mm, contrast and slope in 0..1, and a nonzero axis"
        );
        Ok(())
    }
}
#[derive(Serialize, Clone, Copy)]
pub(super) struct Finish {
    pub fiber: Option<Fiber>,
    pub micro: Option<Micro>,
}
impl Finish {
    pub fn new(ctx: &ContextData, j: &Job) -> Self {
        let fiber = j
            .rules
            .iter()
            .rev()
            .find_map(|r| r.fiber)
            .or_else(|| j.sources.iter().find_map(|s| ctx.library.fiber(s)));
        let micro = j.rules.iter().rev().find_map(|r| r.micro);
        Self { fiber, micro }
    }
    fn attrs(&self, ctx: &ContextData, j: &Job, s: &mut glb::Streams) -> Result<()> {
        let period = self.micro.map_or(1., |m| m.period_mm);
        let fixed = self.micro.and_then(|m| m.axis);
        if fixed.is_none()
            && j.sources.len() == 1
            && let Some(&name) = j.sources.first()
            && let Some(&(_, cols)) = ctx.library.families.get(name)
        {
            let source = &ctx.parts[name];
            let rows: Vec<_> = source.p.chunks_exact(cols).collect();
            let centers: Vec<_> = rows
                .iter()
                .map(|r| r.iter().copied().sum::<Vec3>() / cols as f32)
                .collect();
            let length: Vec<_> = centers
                .iter()
                .enumerate()
                .scan(0., |len, (i, p)| {
                    if i > 0 {
                        *len += p.distance(centers[i - 1]);
                    }
                    Some(*len)
                })
                .collect();
            let width = rows
                .iter()
                .map(|r| {
                    r.iter()
                        .enumerate()
                        .map(|(k, p)| p.distance(r[(k + 1) % cols]))
                        .sum::<f32>()
                })
                .sum::<f32>()
                / rows.len() as f32;
            let repeats = (width / period).round().clamp(1., 65536.);
            let proj = Projector::new(source, name)?;
            for p in &j.mesh.p {
                let hit = proj.anchor(p.as_dvec3())?;
                let mut detail = Vec4::ZERO;
                let mut axis = Vec3::ZERO;
                for (index, w) in source.f[hit.face].into_iter().zip(hit.barycentric) {
                    let vertex = index as usize;
                    let row = (vertex / cols).min(rows.len() - 1);
                    let (sin, cos) = (TAU * (vertex % cols) as f32 / cols as f32).sin_cos();
                    let radial = if vertex < rows.len() * cols { 1. } else { 0. };
                    detail +=
                        Vec4::new(cos * radial, sin * radial, length[row], repeats) * w as f32;
                    axis += (centers[(row + 1).min(rows.len() - 1)]
                        - centers[row.saturating_sub(1)])
                    .normalize_or_zero()
                        * w as f32;
                }
                s.detail.push(detail);
                s.axis
                    .push(axis.try_normalize().context("undefined flow axis")?);
            }
        } else {
            let axis = fixed
                .unwrap_or_else(|| {
                    j.stream.normals[0].cross(j.stream.tangents[0].truncate())
                        * j.stream.tangents[0].w
                })
                .normalize();
            let across = j.stream.normals[0]
                .cross(axis)
                .normalize_or(axis.any_orthonormal_vector());
            for &p in &j.mesh.p {
                s.detail.push(Vec4::new(p.dot(across), 0., p.dot(axis), 0.));
                s.axis.push(axis);
            }
        }
        Ok(())
    }
    pub fn append(
        self,
        ctx: &ContextData,
        j: &Job,
        surface: &str,
        out: &mut glb::Prepared,
    ) -> Result<String> {
        let detailed = self.fiber.is_some() || self.micro.is_some();
        let mut key = surface.to_owned();
        let finish = if detailed { json!(self) } else { Value::Null };
        if let Some(previous) = out.materials.get(surface)
            && previous["extras"]["quadsworth_directional"] != finish
        {
            let hash = blake3::hash(&serde_json::to_vec(&finish)?);
            key = format!("{surface}-{}", &hash.to_hex()[..16]);
        }
        ensure!(
            out.materials
                .get(&key)
                .is_none_or(|m| m["extras"]["quadsworth_directional"] == finish),
            "material name collision on {key}"
        );
        let mat=out.materials.entry(key.clone()).or_insert_with(||json!({"name":key,"doubleSided":true,"pbrMetallicRoughness":{"baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":2}},"normalTexture":{"index":1},"occlusionTexture":{"index":2}}));
        out.meshes.entry(key.clone()).or_default().append(&j.mesh);
        let stream = out.streams.entry(key.clone()).or_default();
        stream.normals.extend(&j.stream.normals);
        stream.tangents.extend(&j.stream.tangents);
        stream.uv.extend(&j.stream.uv);
        if detailed {
            mat["extras"]["quadsworth_directional"] = finish;
            self.attrs(ctx, j, stream)?;
        }
        Ok(key)
    }
}

#[derive(Default)]
pub(super) struct Features {
    anisotropy: bool,
    sheen: bool,
    specular: bool,
}
impl Features {
    pub fn include(&mut self, pixels: &[raster::Pixel]) {
        for p in pixels {
            self.anisotropy |= p.flow[2] > 0;
            self.sheen |= p.finish[1] > 0;
            self.specular |= p.finish[0] != 255;
        }
    }
}
pub(super) fn bind(
    out: &mut glb::Prepared,
    features: &BTreeMap<String, Features>,
    report: &mut Value,
) -> Vec<usize> {
    let mut maps = vec![0, 1, 2];
    let mut extensions = json!({});
    if features.values().any(|f| f.anisotropy) {
        out.extensions.insert("KHR_materials_anisotropy");
        extensions["KHR_materials_anisotropy"] =
            json!({"anisotropyStrength":1.0,"anisotropyTexture":{"index":maps.len()}});
        maps.push(3);
    }
    let spec = features.values().any(|f| f.specular);
    let sheen = features.values().any(|f| f.sheen);
    if spec {
        out.extensions.insert("KHR_materials_specular");
        extensions["KHR_materials_specular"] = json!({"specularTexture":{"index":maps.len()}});
    }
    if sheen {
        out.extensions.insert("KHR_materials_sheen");
        extensions["KHR_materials_sheen"] = json!({"sheenColorFactor":[1,1,1],"sheenColorTexture":{"index":maps.len()},"sheenRoughnessFactor":1.0,"sheenRoughnessTexture":{"index":2}});
    }
    if spec || sheen {
        maps.push(4);
    }
    if !out.extensions.is_empty() {
        for (key, mat) in &mut out.materials {
            let f = &features[key];
            for (used, name) in [
                (f.anisotropy, "KHR_materials_anisotropy"),
                (f.sheen, "KHR_materials_sheen"),
                (f.specular, "KHR_materials_specular"),
            ] {
                if used {
                    mat["extensions"][name] = extensions[name].clone();
                }
            }
        }
        report["source_extensions_excluded"]
            .as_array_mut()
            .unwrap()
            .retain(|v| !out.extensions.contains(v.as_str().unwrap()));
    }
    report["materials"] = json!(out.materials);
    maps
}
