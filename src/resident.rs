use super::*;
use crate::session::digest;
use blake3::{Hash, Hasher};
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Instant};

type Pixels = Vec<Vec<[u8; 4]>>;
const MIB: u64 = 1024 * 1024;
#[derive(Default)]
pub(super) struct Readbacks {
    entries: VecDeque<(Hash, Pixels)>,
    bytes: u64,
    hits: u64,
    renders: u64,
}
impl Readbacks {
    pub(super) fn find(&mut self, key: Hash) -> Option<Pixels> {
        let i = self.entries.iter().position(|item| item.0 == key)?;
        let item = self.entries.remove(i)?;
        let pixels = item.1.clone();
        self.entries.push_front(item);
        self.hits += 1;
        Some(pixels)
    }
    pub(super) fn put(&mut self, key: Hash, data: &Pixels) {
        self.renders += 1;
        let bytes = |values: &Pixels| values.iter().map(|v| v.len() as u64 * 4).sum::<u64>();
        self.bytes += bytes(data);
        self.entries.push_front((key, data.clone()));
        while self.bytes > 256 * MIB || self.entries.len() > 64 {
            self.bytes -= bytes(&self.entries.pop_back().unwrap().1);
        }
    }
}
struct Device {
    dev: w::Device,
    queue: w::Queue,
    name: String,
    main: [w::RenderPipeline; 2],
    caster: w::RenderPipeline,
    textures: gpu_material::TextureCache,
}
impl Device {
    fn new() -> Result<Self> {
        let instance = w::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let name = adapter.get_info().name;
        let limits = adapter.limits();
        let (dev, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))?;
        let module = dev.create_shader_module(w::include_wgsl!("pbr.wgsl"));
        let main = [false, true].map(|diagnose| pipeline(&dev, &module, false, diagnose));
        let caster = pipeline(&dev, &module, true, false);
        Ok(Self {
            dev,
            queue,
            name,
            main,
            caster,
            textures: Default::default(),
        })
    }
}
struct Scene {
    bounds: crate::mesh::Frame,
    key: Hash,
    material: Hash,
    geometry: Hash,
    layout: Option<PathBuf>,
    project: PathBuf,
    batches: Rc<Vec<Batch>>,
    names: Rc<Vec<String>>,
    surfaces: Rc<Vec<String>>,
    info: Value,
    bytes: u64,
}
struct Atlas {
    geometry: Hash,
    size: u32,
    layers: u32,
    matrices: Vec<Mat4>,
    map: w::Texture,
}
impl Atlas {
    fn bytes(&self) -> u64 {
        u64::from(self.size).pow(2) * 4 * u64::from(self.layers.max(1))
    }
}

#[derive(Default)]
pub struct Pool {
    device: Option<Device>,
    scenes: VecDeque<Scene>,
    atlases: VecDeque<Atlas>,
    frames: Rc<RefCell<Readbacks>>,
    setups: VecDeque<(Hash, Globals, Vec<Value>, u32)>,
    uploads: u64,
    shadow_draws: u64,
    hits: u64,
    evictions: u64,
}
fn budget() -> u64 {
    std::env::var("QUADSWORTH_GPU_MB")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(1024)
        .min(65536)
        * MIB
}
fn stamp(path: Option<&Path>, output: Option<&Path>) -> Result<Hash> {
    let mut h = Hasher::new();
    if let Some(path) = path {
        for file in glb::layout_inputs(path)? {
            if let Some(out) = output {
                ensure!(
                    !crate::output::same_file(out, &file)?,
                    "refusing to overwrite a material input"
                );
            }
            let real = file.canonicalize()?;
            let bytes = real.as_os_str().as_encoded_bytes();
            h.update(&(bytes.len() as u64).to_le_bytes())
                .update(bytes)
                .update(digest(&real)?.as_bytes());
        }
    }
    Ok(h.finalize())
}
impl Pool {
    fn bytes(&self) -> u64 {
        self.scenes.iter().map(|s| s.bytes).sum::<u64>()
            + self.atlases.iter().map(Atlas::bytes).sum::<u64>()
            + self.device.as_ref().map_or(0, |d| d.textures.bytes())
    }
    pub fn stats(&self) -> Value {
        let frames = self.frames.borrow();
        json!({"scenes":self.scenes.len(),"gpu_budget_bytes":budget(),"estimated_gpu_bytes":self.bytes(),"evictions":self.evictions,"scene_hits":self.hits,
   "batch_uploads":self.uploads,"shadow_draws":self.shadow_draws,"texture_cache":self.device.as_ref().map(|d|d.textures.stats()),
   "frame_hits":frames.hits,"captures":frames.renders,"frame_bytes":frames.bytes,"device":self.device.as_ref().map(|d|&d.name)})
    }
    fn trim(&mut self) {
        let max = budget();
        while self.atlases.len() > 8 || (self.bytes() > max && self.atlases.len() > 1) {
            self.atlases.pop_back();
            self.evictions += 1;
        }
        while self.scenes.len() > 8 || (self.bytes() > max && self.scenes.len() > 1) {
            self.scenes.pop_back();
            self.evictions += 1;
        }
        if self.bytes() > max {
            self.atlases.clear();
            self.scenes.clear();
            self.evictions += 1;
            if let Some(d) = self.device.as_mut() {
                if max == 0 {
                    d.textures.clear()
                } else {
                    d.textures.trim(max / 2)
                }
            }
        }
    }
    fn prepare(
        &mut self,
        model: &Input<'_>,
        layout: Option<&Path>,
        output: Option<&Path>,
    ) -> Result<(Hash, bool)> {
        let material = stamp(layout, output)?;
        let mut h = Hasher::new();
        let key = h
            .update(model.key.as_bytes())
            .update(material.as_bytes())
            .finalize();
        if let Some(i) = self.scenes.iter().position(|s| s.key == key) {
            let s = self.scenes.remove(i).unwrap();
            self.scenes.push_front(s);
            self.hits += 1;
            return Ok((self.scenes[0].material, true));
        }
        let pack = glb::prepare(model.parts, model.project, layout, output)?;
        ensure!(
            material == stamp(layout, output)?,
            "material sources changed while baking"
        );
        let device = self.device.as_mut().unwrap();
        let dev = &device.dev;
        let limit = dev.limits().max_buffer_size;
        let mut bind = |index: usize| {
            gpu_material::upload(
                dev,
                &device.queue,
                &device.main[index].get_bind_group_layout(1),
                &pack,
                &mut device.textures,
            )
        };
        let mut beauty = bind(0)?;
        let mut inspection = bind(1)?;
        let material = gpu_material::revision(&pack)?;
        let mut geometry = Hasher::new();
        for m in model.parts.values() {
            geometry
                .update(&(m.p.len() as u64).to_le_bytes())
                .update(bytemuck::cast_slice(&m.p))
                .update(&(m.f.len() as u64).to_le_bytes())
                .update(bytemuck::cast_slice(&m.f));
        }
        let mut bytes = 0;
        let mut batches = vec![];
        let mut names = vec![];
        let mut surfaces = vec![];
        for (name, m) in &pack.meshes {
            let stream = pack.streams.get(name);
            let generated;
            let normals = if let Some(s) = stream {
                &s.normals
            } else {
                generated = m.shading_normals();
                &generated
            };
            let mut verts = Vec::with_capacity(m.p.len());
            for (object, n) in &pack.objects[name] {
                names.push(object.clone());
                surfaces.push(name.clone());
                let start = verts.len();
                for (i, v) in normals.iter().enumerate().skip(start).take(*n) {
                    let normal = v.try_normalize().unwrap_or(Vec3::Y);
                    let (t, uv) = stream.filter(|s| !s.uv.is_empty()).map_or_else(
                        || (normal.any_orthonormal_vector().extend(1.), Vec2::ZERO),
                        |s| (s.tangents[i], s.uv[i]),
                    );
                    verts.push(Vertex {
                        p: m.p[i].to_array(),
                        n: normal.to_array(),
                        c: m.colors[i].to_array(),
                        t: t.to_array(),
                        uv: uv.to_array(),
                        object: names.len() as u32,
                    });
                }
            }
            ensure!(verts.len() == m.p.len(), "incorrect object ranges");

            let vb = bytemuck::cast_slice(&verts);
            let ib = bytemuck::cast_slice(&m.f);
            ensure!(
                vb.len() as u64 <= limit
                    && ib.len() as u64 <= limit
                    && m.f.len() <= u32::MAX as usize / 3,
                "exceeded GPU mesh limits"
            );
            bytes += (vb.len() + ib.len()) as u64;
            let hash = Hasher::new()
                .update(&(vb.len() as u64).to_le_bytes())
                .update(vb)
                .update(ib)
                .finalize();
            let reuse = self
                .scenes
                .iter()
                .flat_map(|s| s.batches.iter())
                .find(|b| b.hash == hash);
            let (vb, ib) = if let Some(prev) = reuse {
                (prev.vb.clone(), prev.ib.clone())
            } else {
                self.uploads += 1;
                (
                    buffer(dev, vb, w::BufferUsages::VERTEX),
                    buffer(dev, ib, w::BufferUsages::INDEX),
                )
            };
            batches.push(Batch {
                vb,
                ib,
                count: (m.f.len() * 3) as u32,
                hash,
                material: [
                    beauty.remove(name).context("missing material")?,
                    inspection
                        .remove(name)
                        .context("missing channel material")?,
                ],
            });
        }
        self.scenes
            .retain(|s| s.layout.as_deref() != layout || s.project != model.path);
        self.scenes.push_front(Scene {
            key,
            material,
            geometry: geometry.finalize(),
            layout: layout.map(Path::to_owned),
            project: model.path.to_owned(),
            batches: Rc::new(batches),
            names: Rc::new(names),
            surfaces: Rc::new(surfaces),
            bounds: crate::scene::framing(model.parts),
            info: pack.report,
            bytes,
        });
        Ok((material, false))
    }
    fn lighting(
        &mut self,
        model: &Input<'_>,
        studio: &Studio,
        mode: ShadowMode,
        channel: Channel,
    ) -> Result<(Globals, Vec<Value>, u32, Hash)> {
        let mut h = Hasher::new();
        serde_json::to_writer(
            &mut h,
            &(
                &studio.lights,
                studio.sky,
                studio.ground,
                studio.background,
                studio.shadow_size,
                studio.exposure,
                studio.bias,
                studio.normal_bias,
            ),
        )?;
        let light_key = h.finalize();
        let key = h
            .update(self.scenes[0].geometry.as_bytes())
            .update(&[mode as u8, channel as u8])
            .finalize();
        let entry = if let Some(i) = self.setups.iter().position(|v| v.0 == key) {
            self.setups.remove(i).unwrap()
        } else {
            let (mut settings, lights, layers) = setup(studio, model.parts, mode, channel);
            settings.eye[3] = studio.exposure;
            (key, settings, lights, layers)
        };
        self.setups.push_front(entry.clone());
        self.setups.truncate(16);
        Ok((entry.1, entry.2, entry.3, light_key))
    }
    fn shadow(&mut self, settings: &Globals, shadow_size: u32, layers: u32) -> w::TextureView {
        let device = self.device.as_ref().unwrap();
        let (dev, queue, caster) = (&device.dev, &device.queue, &device.caster);
        let scene = &self.scenes[0];
        let mut atlas = if let Some(i) = self.atlases.iter().position(|a| {
            a.geometry == scene.geometry && a.size == shadow_size && a.layers == layers
        }) {
            self.atlases.remove(i).unwrap()
        } else {
            Atlas {
                geometry: scene.geometry,
                size: shadow_size,
                layers,
                matrices: vec![Mat4::ZERO; layers as usize],
                map: texture(
                    dev,
                    extent(shadow_size, layers.max(1)),
                    1,
                    DEPTH,
                    w::TextureUsages::TEXTURE_BINDING,
                ),
            }
        };
        let mut encoder = dev.create_command_encoder(&Default::default());
        let mut dirty = false;
        for light in &settings.lights[..settings.options[1] as usize] {
            if light.direction[3] < 0. {
                continue;
            }
            let slot = light.direction[3] as usize;
            if atlas.matrices[slot] == light.vp {
                continue;
            }
            dirty = true;
            atlas.matrices[slot] = light.vp;
            let view = atlas.map.create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::D2),
                base_array_layer: slot as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            let bind = uniforms(
                dev,
                caster,
                &Globals {
                    vp: light.vp,
                    ..Default::default()
                },
                None,
            );
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                depth_stencil_attachment: Some(depth(&view, w::StoreOp::Store)),
                ..Default::default()
            });
            draw(&mut pass, caster, &bind, &scene.batches, None);
            self.shadow_draws += 1;
        }
        if dirty {
            queue.submit([encoder.finish()]);
        }
        let view = atlas.map.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        self.atlases.push_front(atlas);
        view
    }
    pub(super) fn open(
        &mut self,
        model: &Input<'_>,
        studio: &Studio,
        opts: &Options,
        output: Option<&Path>,
        channel: Channel,
    ) -> Result<Gpu> {
        let start = Instant::now();
        let device_hit = self.device.is_some();
        if !device_hit {
            self.device = Some(Device::new()?);
        }
        let size = opts.size.unwrap_or(1024);
        let mode = opts.shadow_mode.unwrap_or(ShadowMode::Corrected);
        let diagnose = output.is_none();
        let before = (self.uploads, self.shadow_draws);
        let (material, scene_hit) = self.prepare(model, opts.layout.as_deref(), output)?;
        let (settings, lights, layers, light_key) = self.lighting(model, studio, mode, channel)?;
        let shadow_size = if layers == 0 { 1 } else { studio.shadow_size };
        let limits = self.device.as_ref().unwrap().dev.limits();
        ensure!(
            limits.max_texture_dimension_2d >= size.max(shadow_size)
                && limits.max_texture_array_layers >= layers,
            "requested render exceeds adapter limits"
        );
        let shadows = self.shadow(&settings, shadow_size, layers);
        let device = self.device.as_ref().unwrap();
        let scene = &self.scenes[0];
        let bounds = scene.bounds;
        let info = json!({"device":device.name,"lights":lights,"shadow_size":shadow_size,"shadow_mode":mode.to_possible_value().unwrap().get_name(),
 "shadow_memory_bytes":u64::from(shadow_size).pow(2)*4*u64::from(layers),"size":size,"exposure":studio.exposure,
 "sky":studio.sky,"ground":studio.ground,"background":studio.background,"bias":studio.bias,"normal_bias":studio.normal_bias,
 "materials":scene.info["meshes"],"textures":scene.info["textures"],"surfaces":scene.info["surfaces"],"channel":channel.to_possible_value().unwrap().get_name(),
 "geometry_revision":scene.geometry.to_hex().as_str(),"material_revision":format!("v2:{}",material.to_hex()),"lighting_revision":light_key.to_hex().as_str(),
 "cache":{"scene_hit":scene_hit,"device_hit":device_hit,"batch_uploads":self.uploads-before.0,"shadow_draws":self.shadow_draws-before.1,"prepare_ms":start.elapsed().as_secs_f64()*1000.}});
        let gpu = Gpu {
            dev: device.dev.clone(),
            queue: device.queue.clone(),
            pipeline: device.main[usize::from(diagnose)].clone(),
            batches: scene.batches.clone(),
            shadows,
            settings,
            size,
            shadow_size,
            diagnose,
            background: studio.background,
            depth_span: bounds.span * 2.,
            center: bounds.center,
            names: scene.names.clone(),
            surfaces: scene.surfaces.clone(),
            info,
            key: scene.key,
            frames: self.frames.clone(),
            frame_hits: std::cell::Cell::new(0),
        };
        self.trim();
        Ok(gpu)
    }
}
