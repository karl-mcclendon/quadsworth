use crate::{
    appearance, glb, gpu_material,
    reference_image::Image,
    scene::Objects,
    studio::{Camera, Studio},
};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use glam::{Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
#[path = "resident.rs"]
mod resident;
pub use resident::Pool;
pub(crate) const REVIEW_SHADOW_SIZE: u32 = 2048;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wgpu::{self as w, util::DeviceExt};

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq)]
pub enum ShadowMode {
    Corrected,
    Raw,
    Off,
}
#[derive(Clone, Copy, Debug, ValueEnum, PartialEq)]
pub enum Channel {
    Beauty,
    Unshadowed,
    Clay,
    Albedo,
    Normals,
    Shadows,
    Specular,
    Roughness,
    Metallic,
    ShadowRisk,
}

#[derive(Args, Default)]
#[group(id = "PbrOptions")]
pub struct Options {
    #[arg(long, help = "Apply an export material layout to the original project")]
    pub layout: Option<PathBuf>,
    #[arg(long, help = "Studio JSON with directional lights and named cameras")]
    pub lighting: Option<PathBuf>,
    #[arg(long, help = "Width in pixels per square view (64 to 2048)")]
    pub size: Option<u32>,
    #[arg(
        long,
        help = "Depth texels per light side (256 to 8192, powers of two, default 8192 unless set by lighting)"
    )]
    pub shadow_size: Option<u32>,
    #[arg(long, value_enum)]
    pub shadow_mode: Option<ShadowMode>,
}
impl Options {
    pub fn protect(&self, out: &Path) -> Result<()> {
        if let Some(path) = &self.lighting {
            ensure!(
                !crate::output::same_file(out, path)?,
                "refusing to overwrite lighting"
            );
        }
        if let Some(path) = &self.layout {
            for input in glb::layout_inputs(path)? {
                ensure!(
                    !crate::output::same_file(out, &input)?,
                    "refusing to overwrite a material input"
                );
            }
        }
        Ok(())
    }
    pub fn rebase(&mut self, dir: &Path) {
        for p in [&mut self.lighting, &mut self.layout].into_iter().flatten() {
            *p = dir.join(&*p);
        }
    }
    pub fn active(&self) -> bool {
        self.layout.is_some()
            || self.lighting.is_some()
            || self.size.is_some()
            || self.shadow_size.is_some()
            || self.shadow_mode.is_some()
    }
}
pub enum Job<'a> {
    Render {
        output: &'a Path,
        channel: Channel,
    },
    Diagnose {
        passes: Option<&'a Path>,
        probe: Option<&'a [usize]>,
        limit: usize,
        region: Option<&'a crate::regions::Resolved>,
        isolate: Option<(&'a Camera, &'a str)>,
    },
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Sun {
    vp: Mat4,
    direction: [f32; 4],
    flux: [f32; 4],
    params: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    vp: Mat4,
    eye: [f32; 4],
    sky: [f32; 4],
    ground: [f32; 4],
    options: [f32; 4],
    lights: [Sun; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    p: [f32; 3],
    n: [f32; 3],
    c: [f32; 3],
    t: [f32; 4],
    uv: [f32; 2],
    object: u32,
}
struct Batch {
    vb: w::Buffer,
    ib: w::Buffer,
    count: u32,
    material: [w::BindGroup; 2],
    hash: blake3::Hash,
}
struct Gpu {
    dev: w::Device,
    queue: w::Queue,
    pipeline: w::RenderPipeline,
    batches: Rc<Vec<Batch>>,
    key: blake3::Hash,
    frames: Rc<RefCell<resident::Readbacks>>,
    frame_hits: Cell<u32>,
    shadows: w::TextureView,
    settings: Globals,
    size: u32,
    shadow_size: u32,
    diagnose: bool,
    background: Vec3,
    depth_span: f32,
    center: Vec3,
    names: Rc<Vec<String>>,
    surfaces: Rc<Vec<String>>,
    info: Value,
}
fn projection([r, u, f]: [Vec3; 3], center: Vec3, span: f32, depth: f32, offset: Vec2) -> Mat4 {
    let x = r * (2. / span);
    let y = u * (2. / span);
    let z = -f / depth;
    Mat4::from_cols(
        x.extend(offset.x - x.dot(center)),
        y.extend(offset.y - y.dot(center)),
        z.extend(0.5 - z.dot(center)),
        glam::Vec4::W,
    )
    .transpose()
}
fn light_frame(dir: Vec3, parts: &Objects) -> ([Vec3; 3], Vec3, f32, f32) {
    let right = if dir.y.abs() < 0.99 { Vec3::Y } else { Vec3::Z }
        .cross(dir)
        .normalize();
    let up = dir.cross(right);
    let basis = glam::Mat3::from_cols(right, up, dir);
    let axes = basis.transpose();
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for p in parts.values().flat_map(|m| m.p.iter()) {
        let local = axes * *p;
        lo = lo.min(local);
        hi = hi.max(local);
    }
    let extent = (hi - lo).max(Vec3::splat(0.01));
    let width = extent.x.max(extent.y) * 1.06;
    (
        [right, up, dir],
        basis * lo.midpoint(hi),
        width,
        extent.z + width * 0.1,
    )
}
fn setup(
    studio: &Studio,
    parts: &Objects,
    mode: ShadowMode,
    channel: Channel,
) -> (Globals, Vec<Value>, u32) {
    let mut settings = Globals {
        sky: studio.sky.extend(0.).to_array(),
        ground: studio.ground.extend(0.).to_array(),
        options: [
            mode as u32 as f32,
            studio.lights.len() as f32,
            channel as u32 as f32,
            0.,
        ],
        ..Default::default()
    };
    let mut reports = Vec::new();
    let mut layers = 0;
    for (i, light) in studio.lights.iter().enumerate() {
        let shadow = light.shadows && mode != ShadowMode::Off;
        let index = if shadow {
            layers += 1;
            (layers - 1) as f32
        } else {
            -1.
        };
        let (axes, center, span, d) = light_frame(light.direction, parts);
        let pitch = span / studio.shadow_size as f32;
        settings.lights[i] = Sun {
            vp: projection(axes, center, span, d, Vec2::ZERO),
            direction: light.direction.extend(index).to_array(),
            flux: light.color.extend(0.).to_array(),
            params: [
                studio.normal_bias * pitch,
                pitch / d,
                studio.bias,
                light.softness,
            ],
        };
        reports.push(json!({"direction":light.direction,"irradiance":light.color,"shadows":shadow,"softness":light.softness,"texel_mm":shadow.then_some(pitch)}));
    }
    (settings, reports, layers)
}
fn buffer(dev: &w::Device, contents: &[u8], usage: w::BufferUsages) -> w::Buffer {
    dev.create_buffer_init(&w::util::BufferInitDescriptor {
        label: None,
        usage,
        contents,
    })
}
fn uniforms(
    dev: &w::Device,
    pipeline: &w::RenderPipeline,
    data: &Globals,
    texture: Option<&w::TextureView>,
) -> w::BindGroup {
    let uniform = buffer(dev, bytemuck::bytes_of(data), w::BufferUsages::UNIFORM);
    let mut entries = vec![w::BindGroupEntry {
        binding: 0,
        resource: uniform.as_entire_binding(),
    }];
    if let Some(t) = texture {
        entries.push(w::BindGroupEntry {
            binding: 1,
            resource: w::BindingResource::TextureView(t),
        });
    }
    dev.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}
fn extent(size: u32, layers: u32) -> w::Extent3d {
    w::Extent3d {
        width: size,
        height: size,
        depth_or_array_layers: layers,
    }
}
fn texture(
    dev: &w::Device,
    size: w::Extent3d,
    samples: u32,
    format: w::TextureFormat,
    extra: w::TextureUsages,
) -> w::Texture {
    dev.create_texture(&w::TextureDescriptor {
        label: None,
        format,
        size,
        sample_count: samples,
        dimension: w::TextureDimension::D2,
        mip_level_count: 1,
        usage: w::TextureUsages::RENDER_ATTACHMENT | extra,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}
fn depth(view: &w::TextureView, store: w::StoreOp) -> w::RenderPassDepthStencilAttachment<'_> {
    w::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(w::Operations {
            load: w::LoadOp::Clear(1.),
            store,
        }),
        stencil_ops: None,
    }
}
const DEPTH: w::TextureFormat = w::TextureFormat::Depth32Float;
const RGB: w::TextureFormat = w::TextureFormat::Rgba8UnormSrgb;
const DATA: w::TextureFormat = w::TextureFormat::R32Uint;
fn pipeline(
    dev: &w::Device,
    shader: &w::ShaderModule,
    shadow: bool,
    diagnose: bool,
) -> w::RenderPipeline {
    let attrs = w::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x3,3=>Float32x4,4=>Float32x2,5=>Uint32];
    let targets = if diagnose {
        vec![Some(DATA.into()); 8]
    } else {
        vec![Some(RGB.into())]
    };
    dev.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: w::VertexState {
            module: shader,
            entry_point: Some(if shadow { "shadow_vertex" } else { "vertex" }),
            compilation_options: Default::default(),
            buffers: &[Some(w::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: w::VertexStepMode::Vertex,
                attributes: if shadow { &attrs[..1] } else { &attrs },
            })],
        },
        fragment: (!shadow).then_some(w::FragmentState {
            module: shader,
            entry_point: Some(if diagnose { "inspect" } else { "beauty" }),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(w::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: w::MultisampleState {
            count: if diagnose || shadow { 1 } else { 4 },
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}
fn draw(
    pass: &mut w::RenderPass<'_>,
    pipeline: &w::RenderPipeline,
    bind: &w::BindGroup,
    batches: &[Batch],
    diagnose: Option<bool>,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    for b in batches {
        if let Some(d) = diagnose {
            pass.set_bind_group(1, &b.material[usize::from(d)], &[]);
        }
        pass.set_vertex_buffer(0, b.vb.slice(..));
        pass.set_index_buffer(b.ib.slice(..), w::IndexFormat::Uint32);
        pass.draw_indexed(0..b.count, 0, 0..1);
    }
}

impl Gpu {
    fn capture(&self, camera: &Camera, shift: Vec2) -> Result<Vec<Vec<[u8; 4]>>> {
        let size = self.size;
        let n = if self.diagnose { 8 } else { 1 };
        let samples = if self.diagnose { 1 } else { 4 };
        let mut globals = self.settings;
        let bounds_center = self.center;
        let center =
            camera.center + camera.forward * camera.forward.dot(bounds_center - camera.center);
        globals.vp = projection(
            [camera.right, camera.up, camera.forward],
            center,
            camera.span,
            self.depth_span,
            shift * Vec2::new(2., -2.) / size as f32,
        );
        globals.eye = camera.forward.extend(self.settings.eye[3]).to_array();
        let key = blake3::Hasher::new()
            .update(self.key.as_bytes())
            .update(bytemuck::bytes_of(&globals))
            .update(&size.to_le_bytes())
            .update(&[self.diagnose as u8])
            .update(bytemuck::bytes_of(&self.background))
            .update(&self.shadow_size.to_le_bytes())
            .finalize();
        if let Some(data) = self.frames.borrow_mut().find(key) {
            self.frame_hits.set(self.frame_hits.get() + 1);
            return Ok(data);
        }
        let bind = uniforms(&self.dev, &self.pipeline, &globals, Some(&self.shadows));
        let dim = extent(size, 1);
        let targets: Vec<_> = (0..n)
            .map(|_| {
                texture(
                    &self.dev,
                    dim,
                    1,
                    if self.diagnose { DATA } else { RGB },
                    w::TextureUsages::COPY_SRC,
                )
            })
            .collect();
        let views: Vec<_> = targets
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        let aa = (!self.diagnose).then(|| {
            texture(&self.dev, dim, samples, RGB, w::TextureUsages::empty())
                .create_view(&Default::default())
        });
        let z = texture(&self.dev, dim, samples, DEPTH, w::TextureUsages::empty())
            .create_view(&Default::default());
        let mut encoder = self.dev.create_command_encoder(&Default::default());
        let clear = if self.diagnose {
            w::Color::TRANSPARENT
        } else {
            let [r, g, b] = self.background.as_dvec3().to_array();
            w::Color { r, g, b, a: 1. }
        };
        let attachments: Vec<_> = views
            .iter()
            .map(|v| {
                Some(w::RenderPassColorAttachment {
                    view: aa.as_ref().unwrap_or(v),
                    depth_slice: None,
                    resolve_target: aa.as_ref().map(|_| v),
                    ops: w::Operations {
                        load: w::LoadOp::Clear(clear),
                        store: if self.diagnose {
                            w::StoreOp::Store
                        } else {
                            w::StoreOp::Discard
                        },
                    },
                })
            })
            .collect();
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                color_attachments: &attachments,
                depth_stencil_attachment: Some(depth(&z, w::StoreOp::Discard)),
                ..Default::default()
            });
            draw(
                &mut pass,
                &self.pipeline,
                &bind,
                &self.batches,
                Some(self.diagnose),
            );
        }
        let stride = (size * 4).next_multiple_of(256);
        let len = u64::from(stride * size);
        let out = self.dev.create_buffer(&w::BufferDescriptor {
            label: None,
            size: len * n,
            usage: w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for (i, t) in targets.iter().enumerate() {
            encoder.copy_texture_to_buffer(
                t.as_image_copy(),
                w::TexelCopyBufferInfo {
                    buffer: &out,
                    layout: w::TexelCopyBufferLayout {
                        offset: i as u64 * len,
                        bytes_per_row: Some(stride),
                        rows_per_image: Some(size),
                    },
                },
                dim,
            );
        }
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        out.slice(..).map_async(w::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.dev.poll(w::PollType::wait_indefinitely())?;
        rx.recv()??;
        let data = out.slice(..).get_mapped_range()?;
        let pixels: Vec<Vec<[u8; 4]>> = data
            .chunks_exact(len as usize)
            .map(|pixels| {
                pixels
                    .chunks_exact(stride as usize)
                    .flat_map(|row| row[..size as usize * 4].as_chunks::<4>().0.iter().copied())
                    .collect()
            })
            .collect();
        self.frames.borrow_mut().put(key, &pixels);
        Ok(pixels)
    }
    fn inspect(&self, camera: &Camera, shift: Vec2) -> Result<(appearance::Frame, Vec<[u8; 4]>)> {
        let mut channels = self.capture(camera, shift)?.into_iter();
        let mut take = || channels.next().unwrap();
        let frame = appearance::Frame {
            size: self.size as usize,
            color: take(),
            unshadowed: take(),
            clay: take(),
            signals: take(),
            ids: take().into_iter().map(u32::from_le_bytes).collect(),
            normal: take(),
            albedo: take(),
        };
        Ok((frame, take()))
    }
    fn point(
        &self,
        frame: &appearance::Frame,
        z: &[[u8; 4]],
        camera: &Camera,
        x: usize,
        y: usize,
    ) -> Value {
        let i = y * frame.size + x;
        let Some(index) = frame.ids[i].checked_sub(1).map(|v| v as usize) else {
            return json!({"pixel":[x,y],"background":true});
        };
        let center = camera.center;
        let offset = |p: usize| ((p as f32 + 0.5) / frame.size as f32 - 0.5) * camera.span;
        let world = center + camera.right * offset(x) - camera.up * offset(y)
            + camera.forward * (f32::from_le_bytes(z[i]) - center.dot(camera.forward));
        let [nx, ny, nz, r] = frame.normal[i];
        let [red, green, blue, m] = frame.albedo[i];
        let [shadow, gloss, excess, risk] = frame.signals[i].map(|v| v as f32 / 255.);
        json!({"pixel":[x,y],"selection":{"object":self.names[index],"center_mm":world,"radius_mm":camera.span/frame.size as f32},"object":self.names[index],"material":self.surfaces[index],"world_mm":world,
 "normal":([nx,ny,nz].map(|v|v as f32/127.5-1.)),"albedo_srgb":[red,green,blue],"roughness":r as f32/255.,"metallic":m as f32/255.,
 "shadow_attenuation":shadow,"raw_attenuation":frame.clay[i][3]as f32/255.,"corrected_attenuation":frame.unshadowed[i][3]as f32/255.,"specular":gloss,"excess":excess,"raw_shadow_risk":risk,"color_srgb":&frame.color[i][..3],"unshadowed_srgb":&frame.unshadowed[i][..3]})
    }
}

fn save_passes(
    dir: &Path,
    frame: &appearance::Frame,
    shifted: &appearance::Frame,
) -> Result<Value> {
    fs::create_dir_all(dir)?;
    let mut paths = json!({});
    let n = frame.size;
    for (name, data, component) in [
        ("beauty", &frame.color, None),
        ("unshadowed", &frame.unshadowed, None),
        ("clay", &frame.clay, None),
        ("normal", &frame.normal, None),
        ("albedo", &frame.albedo, None),
        ("shifted", &shifted.color, None),
        ("shadow", &frame.signals, Some(0)),
        ("shadow-corrected", &frame.unshadowed, Some(3)),
        ("shadow-raw", &frame.clay, Some(3)),
        ("specular", &frame.signals, Some(1)),
        ("excess", &frame.signals, Some(2)),
        ("shadow-risk", &frame.signals, Some(3)),
        ("roughness", &frame.normal, Some(3)),
        ("metallic", &frame.albedo, Some(3)),
    ] {
        let path = dir.join(format!("{name}.png"));
        let mask = if name == "shifted" {
            &shifted.ids
        } else {
            &frame.ids
        };
        let rgba = data
            .iter()
            .zip(mask)
            .map(|(pixel, id)| {
                let mut v = if let Some(k) = component {
                    [pixel[k]; 4]
                } else {
                    *pixel
                };
                v[3] = if *id > 0 { 255 } else { 0 };
                v
            })
            .collect();
        Image {
            width: n,
            height: n,
            rgba,
        }
        .save(&path)?;
        paths[name] = json!(path);
    }
    Ok(paths)
}
pub(crate) struct Input<'a> {
    pub parts: &'a Objects,
    pub project: &'a crate::scene::Project,
    pub frame: crate::mesh::Frame,
    pub key: blake3::Hash,
    pub path: &'a Path,
}

pub fn preview(
    parts: &Objects,
    project: &crate::scene::Project,
    frame: crate::mesh::Frame,
    path: &Path,
    output: &Path,
) -> Result<()> {
    let mut hash = blake3::Hasher::new();
    serde_json::to_writer(&mut hash, project)?;
    let input = Input {
        parts,
        project,
        frame,
        path,
        key: hash.finalize(),
    };
    sheet(input, &mut Pool::default(), output)
}

pub(crate) fn sheet(input: Input<'_>, pool: &mut Pool, output: &Path) -> Result<()> {
    run(
        input,
        pool,
        &crate::Camera::default(),
        "sheet",
        &Options {
            shadow_size: Some(REVIEW_SHADOW_SIZE),
            ..Default::default()
        },
        Job::Render {
            output,
            channel: Channel::Beauty,
        },
    )?;
    Ok(())
}

pub fn run(
    model: Input<'_>,
    pool: &mut Pool,
    overrides: &crate::Camera,
    view: &str,
    opts: &Options,
    job: Job<'_>,
) -> Result<Value> {
    let frame = overrides.frame(model.frame)?;
    let mut studio = Studio::load(opts.lighting.as_deref())?;
    if let Some(n) = opts.shadow_size {
        ensure!(
            n.is_power_of_two() && (256..=8192).contains(&n),
            "shadow size must be a power of two in 256..=8192"
        );
        studio.shadow_size = n;
    }
    let size = opts.size.unwrap_or(1024);
    ensure!((64..=2048).contains(&size), "size must be 64..=2048");
    let mut cameras = match &job {
        Job::Diagnose {
            isolate: Some((camera, _)),
            ..
        } => vec![(*camera).clone()],
        _ => studio.cameras(view, frame)?,
    };
    for c in &mut cameras {
        c.center = overrides.center.unwrap_or(c.center);
        c.span = overrides.span.unwrap_or(c.span);
    }
    let (output, channel) = match job {
        Job::Render { output, channel } => {
            if let Some(p) = &opts.lighting {
                ensure!(
                    !crate::output::same_file(output, p)?,
                    "refusing to overwrite lighting"
                );
            }
            (Some(output), channel)
        }
        Job::Diagnose {
            probe,
            passes,
            limit,
            ..
        } => {
            ensure!(
                limit > 0 && limit <= 256,
                "appearance limit must be 1..=256"
            );
            ensure!(cameras.len() == 1, "inspect one view at a time");
            if let Some(p) = probe {
                ensure!(
                    p.len() == 2 && p.iter().all(|&k| k < size as usize),
                    "probe expects X,Y inside the image"
                );
            }
            if let Some(dir) = passes {
                ensure!(
                    !dir.try_exists()? || fs::read_dir(dir)?.next().is_none(),
                    "use an empty directory for diagnostic passes"
                );
            }
            (None, Channel::Beauty)
        }
    };
    let gpu = pool.open(&model, &studio, opts, output, channel)?;
    let mut report = gpu.info.clone();
    report["cameras"] = json!(cameras);
    match job {
        Job::Render { output, .. } => {
            let height = size as usize;
            let width = height * cameras.len();
            let mut rgba = vec![[0; 4]; width * height];
            for (i, c) in cameras.iter().enumerate() {
                let pixels = gpu.capture(c, Vec2::ZERO)?.pop().unwrap();
                for (row, src) in rgba
                    .chunks_exact_mut(width)
                    .zip(pixels.chunks_exact(height))
                {
                    row[i * height..(i + 1) * height].copy_from_slice(src);
                }
            }
            Image {
                width,
                height,
                rgba,
            }
            .save(output)?;
        }
        Job::Diagnose {
            passes,
            probe,
            limit,
            region,
            isolate,
        } => {
            let camera = &cameras[0];
            let (mut f, z) = gpu.inspect(camera, Vec2::ZERO)?;
            let shift = Vec2::new(0.375, 0.25);
            let (mut shifted, z2) = gpu.inspect(camera, shift)?;
            if let Some(r) = region {
                crate::regions::mask(&mut f, &z, &gpu.names, camera, Vec2::ZERO, r)?;
                crate::regions::mask(&mut shifted, &z2, &gpu.names, camera, shift, r)?;
            }
            let mut data = appearance::analyze_surfaces(&mut f, &mut shifted, &gpu.names, limit)?;
            if let Some((_, target)) = isolate {
                let ids: Vec<_> = std::iter::once(false)
                    .chain(gpu.names.iter().map(|n| crate::scene::matches(n, target)))
                    .collect();
                let visible = f.ids.iter().filter(|&&id| ids[id as usize]).count();
                data["coverage"]["target_px"] = json!(visible);
            }
            if let Some(metrics) = data["ranked"].as_object_mut() {
                for group in metrics.values_mut() {
                    if let Some(hits) = group["regions"].as_array_mut() {
                        for hit in hits {
                            if let Some([x, y]) = hit["peak_px"].as_array().map(Vec::as_slice) {
                                hit["sample"] = gpu.point(
                                    &f,
                                    &z,
                                    camera,
                                    x.as_u64().unwrap() as usize,
                                    y.as_u64().unwrap() as usize,
                                );
                                if let Some(s) = hit["sample"].get("selection").cloned() {
                                    hit["selection"] = s;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(p) = probe {
                data["probe"] = gpu.point(&f, &z, camera, p[0], p[1]);
            }
            if let Some(dir) = passes {
                data["passes"] = save_passes(dir, &f, &shifted)?;
            }
            report["cache"]["frame_hits"] = json!(gpu.frame_hits.get());
            data["render"] = report;
            return Ok(data);
        }
    }
    report["cache"]["frame_hits"] = json!(gpu.frame_hits.get());
    Ok(report)
}
