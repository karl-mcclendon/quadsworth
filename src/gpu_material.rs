use crate::{glb, material};
use anyhow::{Context, Result, ensure};
use glam::Vec4;
use serde_json::Value;
use std::collections::BTreeMap;
use wgpu::{
    self as w,
    util::{DeviceExt, TextureDataOrder},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    digest: [u8; 32],
    size: usize,
    srgb: bool,
}

pub(super) fn revision(pack: &glb::Prepared) -> Result<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    serde_json::to_writer(&mut h, &(&pack.materials, &pack.objects))?;
    h.update(pack.assignments.finalize().as_bytes());
    for texture in &pack.textures {
        let key = Key::new(texture, &mut None);
        h.update(&key.digest)
            .update(&(key.size as u64).to_le_bytes())
            .update(&[key.srgb as u8]);
    }
    for (name, mesh) in &pack.meshes {
        h.update(bytemuck::cast_slice(&mesh.colors));
        if let Some(stream) = pack.streams.get(name) {
            h.update(bytemuck::cast_slice(&stream.uv));
        }
    }
    Ok(h.finalize())
}
impl Key {
    fn new(texture: &glb::Texture, rgba: &mut Option<Vec<[u8; 4]>>) -> Self {
        let digest = *texture.digest.get_or_init(|| {
            let bytes = rgba.insert(texture.pixels.rgba());
            *blake3::hash(bytemuck::cast_slice(bytes)).as_bytes()
        });
        Self {
            digest,
            size: texture.size,
            srgb: texture.srgb,
        }
    }
    fn bytes(self) -> u64 {
        let texels = (self.size as u64).pow(2);
        (texels + texels / 3) * 4
    }
}

struct Entry {
    view: w::TextureView,
    used: u64,
}

#[derive(Default)]
pub(crate) struct TextureCache {
    views: BTreeMap<Key, Entry>,
    bytes: u64,
    uploaded: u64,
    hits: u64,
    evicted: u64,
}

impl TextureCache {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn clear(&mut self) {
        self.evicted += self.views.len() as u64;
        self.views.clear();
        self.bytes = 0;
    }
    pub fn trim(&mut self, budget: u64) {
        if self.bytes <= budget {
            return;
        }
        if budget == 0 {
            self.clear();
            return;
        }
        let mut order = self
            .views
            .iter()
            .map(|(&k, v)| (v.used, k))
            .collect::<Vec<_>>();
        order.sort_unstable();
        for (_, key) in order {
            self.views.remove(&key);
            self.bytes -= key.bytes();
            self.evicted += 1;
            if self.bytes <= budget {
                break;
            }
        }
    }
    pub fn stats(&self) -> Value {
        serde_json::json!({"uploaded":self.uploaded,"hits":self.hits,"evicted":self.evicted,"bytes":self.bytes(),"entries":self.views.len()})
    }
    fn view(
        &mut self,
        dev: &w::Device,
        queue: &w::Queue,
        t: &glb::Texture,
    ) -> Result<w::TextureView> {
        let mut rgba = None;
        let key = Key::new(t, &mut rgba);
        let used = self.uploaded + self.hits;
        if let Some(entry) = self.views.get_mut(&key) {
            entry.used = used;
            self.hits += 1;
            return Ok(entry.view.clone());
        }
        let view = upload_tile(
            dev,
            queue,
            key.size,
            rgba.unwrap_or_else(|| t.pixels.rgba()),
            key.srgb,
        )?;
        self.views.insert(
            key,
            Entry {
                view: view.clone(),
                used,
            },
        );
        self.uploaded += 1;
        self.bytes += key.bytes();
        Ok(view)
    }
}

fn solid(rgb: [u8; 3]) -> glb::Texture {
    glb::Texture {
        size: 1,
        pixels: glb::Pixels::Rgb(vec![rgb]),
        srgb: false,
        digest: Default::default(),
    }
}

fn uniforms(mat: &Value) -> [f32; 12] {
    let scalar = |value: &Value, fallback: f32| value.as_f64().map_or(fallback, |x| x as f32);
    let pbr = &mat["pbrMetallicRoughness"];
    let ext = &mat["extensions"];
    let sheen = &ext["KHR_materials_sheen"];
    let fiber = &mat["extras"]["quadsworth_fiber"];
    [
        scalar(&pbr["roughnessFactor"], 1.),
        scalar(&pbr["metallicFactor"], 1.),
        scalar(&sheen["sheenColorFactor"][0], 0.),
        scalar(&sheen["sheenRoughnessFactor"], 0.),
        scalar(&ext["KHR_materials_anisotropy"]["anisotropyStrength"], 0.),
        scalar(&ext["KHR_materials_specular"]["specularFactor"], 1.),
        u8::from(mat["normalTexture"]["index"].is_u64()) as f32,
        u8::from(mat["doubleSided"].as_bool().unwrap_or(false)) as f32,
        u8::from(fiber.is_object()) as f32,
        scalar(&fiber["secondary"], 0.),
        scalar(&fiber["backlight"], 0.),
        scalar(&fiber["shift_deg"], 0.).to_radians(),
    ]
}

fn quarter(n: usize, get: impl Fn(usize) -> Vec4) -> Vec<Vec4> {
    let mut smaller = Vec::with_capacity(n * n / 4);
    for y in (0..n).step_by(2) {
        for x in (0..n).step_by(2) {
            let i = y * n + x;
            smaller.push((get(i) + get(i + 1) + get(i + n) + get(i + n + 1)) * 0.25);
        }
    }
    smaller
}

fn mip_chain(n: usize, mut pixels: Vec<[u8; 4]>, srgb: bool) -> Result<Vec<[u8; 4]>> {
    ensure!(
        n.is_power_of_two() && n.checked_mul(n) == Some(pixels.len()),
        "invalid texture dimensions"
    );
    if n == 1 {
        return Ok(pixels);
    }
    let lut: [f32; 256] = std::array::from_fn(|i| {
        let x = i as f32 / 255.;
        if srgb { material::linear(x) } else { x }
    });
    let mut level = quarter(n, |i| {
        let [r, g, b, a] = pixels[i];
        Vec4::new(
            lut[r as usize],
            lut[g as usize],
            lut[b as usize],
            a as f32 / 255.,
        )
    });
    pixels.reserve(n * n / 3);
    let mut width = n / 2;
    let rgb = if srgb { material::srgb } else { material::byte };
    loop {
        pixels.extend(
            level
                .iter()
                .map(|v| [rgb(v.x), rgb(v.y), rgb(v.z), material::byte(v.w)]),
        );
        if width == 1 {
            break;
        }
        level = quarter(width, |i| level[i]);
        width /= 2;
    }
    Ok(pixels)
}

fn upload_tile(
    dev: &w::Device,
    queue: &w::Queue,
    size: usize,
    data: Vec<[u8; 4]>,
    srgb: bool,
) -> Result<w::TextureView> {
    ensure!(
        size <= dev.limits().max_texture_dimension_2d as usize,
        "material texture exceeds device limit"
    );
    let levels = mip_chain(size, data, srgb)?;
    let desc = w::TextureDescriptor {
        label: Some("Material texture"),
        size: w::Extent3d {
            width: size as u32,
            height: size as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: size.ilog2() + 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: if srgb {
            w::TextureFormat::Rgba8UnormSrgb
        } else {
            w::TextureFormat::Rgba8Unorm
        },
        usage: w::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    let texture = dev.create_texture_with_data(
        queue,
        &desc,
        TextureDataOrder::MipMajor,
        bytemuck::cast_slice(&levels),
    );
    Ok(texture.create_view(&Default::default()))
}

pub(crate) fn upload(
    dev: &w::Device,
    queue: &w::Queue,
    layout: &w::BindGroupLayout,
    s: &glb::Prepared,
    cache: &mut TextureCache,
) -> Result<BTreeMap<String, w::BindGroup>> {
    let sampler = dev.create_sampler(&w::SamplerDescriptor {
        label: Some("Repeat material sampler"),
        address_mode_u: w::AddressMode::Repeat,
        address_mode_v: w::AddressMode::Repeat,
        address_mode_w: w::AddressMode::Repeat,
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        mipmap_filter: w::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    });
    let white = cache.view(dev, queue, &solid([255; 3]))?;
    let flat = cache.view(dev, queue, &solid([128, 128, 255]))?;
    let textures = s
        .textures
        .iter()
        .map(|t| cache.view(dev, queue, t))
        .collect::<Result<Vec<_>>>()?;
    let mut groups = BTreeMap::new();
    for (name, mat) in &s.materials {
        let buffer = dev.create_buffer_init(&w::util::BufferInitDescriptor {
            label: Some(name),
            contents: bytemuck::cast_slice(&uniforms(mat)),
            usage: w::BufferUsages::UNIFORM,
        });
        let bind = |binding, texture: &Value| -> Result<_> {
            let view = if texture.is_null() {
                if binding == 3 { &flat } else { &white }
            } else {
                let id = texture["index"].as_u64().context("invalid texture index")?;
                textures
                    .get(usize::try_from(id)?)
                    .context("missing baked texture")?
            };
            Ok(w::BindGroupEntry {
                binding,
                resource: w::BindingResource::TextureView(view),
            })
        };
        let pbr = &mat["pbrMetallicRoughness"];
        let entries = [
            w::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            w::BindGroupEntry {
                binding: 1,
                resource: w::BindingResource::Sampler(&sampler),
            },
            bind(2, &pbr["baseColorTexture"])?,
            bind(3, &mat["normalTexture"])?,
            bind(4, &pbr["metallicRoughnessTexture"])?,
            bind(
                5,
                &mat["extensions"]["KHR_materials_specular"]["specularTexture"],
            )?,
        ];
        let group = dev.create_bind_group(&w::BindGroupDescriptor {
            label: Some(name),
            layout,
            entries: &entries,
        });
        groups.insert(name.clone(), group);
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn key_covers_pixels_format_and_dimensions() {
        let mut white = solid([255; 3]);
        let mut rgba = None;
        let base = Key::new(&white, &mut rgba);
        assert_eq!(rgba.unwrap(), [[255; 4]]);
        let mut reuse = None;
        assert_eq!(Key::new(&white, &mut reuse), base);
        assert!(reuse.is_none());
        assert_ne!(Key::new(&solid([254; 3]), &mut None), base);
        let opaque = glb::Texture {
            pixels: glb::Pixels::Specular(vec![255]),
            ..solid([0; 3])
        };
        assert_eq!(Key::new(&opaque, &mut None), base);
        white.srgb = true;
        assert_ne!(Key::new(&white, &mut None), base);
        assert_ne!(Key { size: 2, ..base }, base);
        assert_eq!(base.bytes(), 4);
        assert_eq!(Key { size: 4, ..base }.bytes(), (16 + 4 + 1) * 4);
    }

    #[test]
    #[ignore = "requires a WebGPU adapter"]
    fn reuse_trim_and_reupload() -> Result<()> {
        let instance = w::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (dev, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let mut cache = TextureCache::default();
        let a = solid([1, 2, 3]);
        let b = solid([4, 5, 6]);
        let first = cache.view(&dev, &queue, &a)?;
        let second = cache.view(&dev, &queue, &b)?;
        assert_eq!(first, cache.view(&dev, &queue, &solid([1, 2, 3]))?);
        assert_eq!(cache.bytes(), 8);
        cache.trim(4);
        assert_eq!(first, cache.view(&dev, &queue, &a)?);
        assert_ne!(second, cache.view(&dev, &queue, &b)?);
        assert_eq!(cache.stats()["uploaded"], 3);
        assert_eq!(cache.stats()["hits"], 2);
        assert_eq!(cache.stats()["evicted"], 1);
        cache.clear();
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.stats()["entries"], 0);
        Ok(())
    }

    #[test]
    fn mip_filters_light_and_alpha_in_linear_space() {
        let input = vec![[255; 4], [255; 4], [0; 4], [0; 4]];
        let levels = mip_chain(2, input.clone(), true).unwrap();
        assert_eq!(&levels[..4], &input);
        assert_eq!(levels[4], [188, 188, 188, 128]);
        assert_eq!(mip_chain(2, input, false).unwrap()[4], [128; 4]);
        assert!(mip_chain(3, vec![[255; 4]; 9], false).is_err());
    }
    #[test]
    fn coarse_normals_preserve_subpixel_variance() {
        let a = [255, 128, 128, 255];
        let b = [128, 128, 255, 255];
        let levels = mip_chain(4, [a, a, b, b].repeat(4), false).unwrap();
        assert_eq!(levels.len(), 21);
        assert_eq!(&levels[16..20], &[a, b, a, b]);
        assert_eq!(levels[20], [192, 128, 192, 255]);
    }
    #[test]
    fn uniform_order_matches_finish_and_optical_vectors() {
        let constant = json!({"pbrMetallicRoughness":{"roughnessFactor":0.76,"metallicFactor":0}});
        assert_eq!(
            uniforms(&constant),
            [0.76, 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0.]
        );
        let textured = json!({
            "pbrMetallicRoughness":{"metallicRoughnessTexture":{"index":2}},
            "normalTexture":{"index":1},"doubleSided":true,
            "extras":{"quadsworth_fiber":{"secondary":0.4,"backlight":0.2,"shift_deg":5}},
            "extensions":{
                "KHR_materials_sheen":{"sheenColorFactor":[0.33,0.33,0.33],"sheenRoughnessFactor":0.45},
                "KHR_materials_specular":{"specularFactor":0.7},
                "KHR_materials_anisotropy":{"anisotropyStrength":0.09}
            }
        });
        assert_eq!(
            uniforms(&textured),
            [
                1.,
                1.,
                0.33,
                0.45,
                0.09,
                0.7,
                1.,
                1.,
                1.,
                0.4,
                0.2,
                5f32.to_radians()
            ]
        );
    }
}
