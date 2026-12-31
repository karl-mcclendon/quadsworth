use crate::mesh::{Frame, Mesh, SIZE, View};
use anyhow::{Result, ensure};
use glam::Vec3;
use std::path::Path;
use wgpu::{self as w, util::DeviceExt};

const COLOR: w::TextureFormat = w::TextureFormat::Rgba8UnormSrgb;
const DEPTH: w::TextureFormat = w::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;

struct Renderer {
    dev: w::Device,
    queue: w::Queue,
    pipeline: w::RenderPipeline,
}
impl Renderer {
    fn new() -> Result<Self> {
        let instance = w::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let limits = adapter.limits();
        let (dev, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))?;
        let shader = dev.create_shader_module(w::include_wgsl!("clay.wgsl"));
        let vertices = w::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32, 3 => Float32, 8 => Float32x3];
        let instances = w::vertex_attr_array![4 => Float32x3, 5 => Float32x3, 6 => Float32x3, 7 => Float32, 9 => Float32x4];
        let pipeline = dev.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: w::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(w::VertexBufferLayout {
                        array_stride: 44,
                        step_mode: w::VertexStepMode::Vertex,
                        attributes: &vertices,
                    }),
                    Some(w::VertexBufferLayout {
                        array_stride: 56,
                        step_mode: w::VertexStepMode::Instance,
                        attributes: &instances,
                    }),
                ],
            },
            fragment: Some(w::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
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
                count: SAMPLES,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });

        Ok(Self {
            dev,
            queue,
            pipeline,
        })
    }
    fn encode(
        &self,
        mesh: &Mesh,
        view: View,
        frame: Frame,
        key: Vec3,
        clay: bool,
    ) -> Result<Vec<u8>> {
        let Self {
            dev,
            queue,
            pipeline,
        } = self;
        let limits = dev.limits();
        ensure!(
            mesh.p.len() as u64 * 44 <= limits.max_buffer_size
                && mesh.f.len() as u64 * 12 <= limits.max_buffer_size,
            "mesh exceeds this device's render buffer limits"
        );
        ensure!(
            mesh.f.len() <= u32::MAX as usize / 3,
            "index count exceeds GPU draw range"
        );
        ensure!(
            key.is_finite()
                && key.length() > 0.
                && frame.center.is_finite()
                && frame.span > 0.
                && frame.span.is_finite(),
            "invalid camera or light"
        );
        let depth_scale = 0.46
            / mesh
                .p
                .iter()
                .map(|p| (*p - frame.center).length())
                .fold(1.0_f32, f32::max);
        let angles = if view == View::Sheet {
            vec![View::Front, View::Three, View::Profile]
        } else {
            vec![view]
        };
        let width = SIZE * angles.len() as u32;
        let normals = mesh.normals();
        let mut cavity = vec![[0f32; 2]; mesh.p.len()];
        for &[a, b, c] in &mesh.f {
            for [i, j] in [[a, b], [b, c], [c, a]] {
                let (i, j) = (i as usize, j as usize);
                let edge = mesh.p[j] - mesh.p[i];
                let len2 = edge.length_squared();
                cavity[i][0] += edge.dot(normals[i]);
                cavity[j][0] -= edge.dot(normals[j]);
                cavity[i][1] += len2;
                cavity[j][1] += len2;
            }
        }
        let verts: Vec<[f32; 11]> = mesh
            .p
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let n = normals[i];
                let curvature = cavity[i][0] * 1.2 / cavity[i][1].max(0.001);
                let c = if clay {
                    crate::mesh::CLAY
                } else {
                    mesh.colors[i]
                };
                let p = p - frame.center;
                [
                    p.x,
                    p.y,
                    p.z,
                    n.x,
                    n.y,
                    n.z,
                    mesh.mask[i],
                    curvature,
                    c.x,
                    c.y,
                    c.z,
                ]
            })
            .collect();
        let cameras: Vec<[f32; 14]> = angles
            .iter()
            .map(|v| {
                let [r, u, f] = v.axes();
                [
                    r.x,
                    r.y,
                    r.z,
                    u.x,
                    u.y,
                    u.z,
                    f.x,
                    f.y,
                    f.z,
                    2. / frame.span,
                    key.x,
                    key.y,
                    key.z,
                    depth_scale,
                ]
            })
            .collect();
        let buffer = |contents: &[u8], usage| {
            dev.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                usage,
                contents,
            })
        };
        let vb = buffer(bytemuck::cast_slice(&verts), w::BufferUsages::VERTEX);
        let cb = buffer(bytemuck::cast_slice(&cameras), w::BufferUsages::VERTEX);
        let ib = buffer(bytemuck::cast_slice(&mesh.f), w::BufferUsages::INDEX);
        let size = w::Extent3d {
            width,
            height: SIZE,
            depth_or_array_layers: 1,
        };
        let texture = |format, sample_count| {
            dev.create_texture(&w::TextureDescriptor {
                label: None,
                format,
                size,
                sample_count,
                dimension: w::TextureDimension::D2,
                mip_level_count: 1,
                usage: w::TextureUsages::RENDER_ATTACHMENT
                    | if sample_count == 1 {
                        w::TextureUsages::COPY_SRC
                    } else {
                        w::TextureUsages::empty()
                    },
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let image = texture(COLOR, 1);
        let target = image.create_view(&Default::default());
        let msaa = texture(COLOR, SAMPLES).create_view(&Default::default());
        let z = texture(DEPTH, SAMPLES).create_view(&Default::default());
        let out = dev.create_buffer(&w::BufferDescriptor {
            label: None,
            size: u64::from(width * SIZE * 4),
            usage: w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = dev.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &msaa,
                    depth_slice: None,
                    resolve_target: Some(&target),
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color {
                            r: 0.017,
                            g: 0.023,
                            b: 0.036,
                            a: 1.,
                        }),
                        store: w::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &z,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.),
                        store: w::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_vertex_buffer(1, cb.slice(..));
            pass.set_index_buffer(ib.slice(..), w::IndexFormat::Uint32);
            for i in 0..angles.len() as u32 {
                pass.set_viewport((i * SIZE) as f32, 0., SIZE as f32, SIZE as f32, 0., 1.);
                pass.draw_indexed(0..mesh.f.len() as u32 * 3, 0, i..i + 1);
            }
        }
        encoder.copy_texture_to_buffer(
            image.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &out,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(SIZE),
                },
            },
            size,
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        out.slice(..).map_async(w::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        dev.poll(w::PollType::wait_indefinitely())?;
        rx.recv()??;
        let bytes = out.slice(..).get_mapped_range()?;
        let mut encoded = Vec::new();
        let mut png = png::Encoder::new(&mut encoded, width, SIZE);
        png.set_color(png::ColorType::Rgba);
        png.set_compression(png::Compression::Fast);
        let mut writer = png.write_header()?;
        writer.write_image_data(&bytes)?;
        writer.finish()?;

        Ok(encoded)
    }
}
pub fn render(
    mesh: &Mesh,
    view: View,
    path: &Path,
    frame: Frame,
    key: Vec3,
    clay: bool,
) -> Result<()> {
    std::fs::write(path, Renderer::new()?.encode(mesh, view, frame, key, clay)?)?;
    Ok(())
}

#[derive(Default)]
pub struct Preview {
    renderer: Option<Renderer>,
    last: Option<(blake3::Hash, Vec<u8>)>,
}
impl Preview {
    pub fn save(
        &mut self,
        model: &crate::session::Model,
        view: View,
        path: &Path,
        frame: Frame,
        key: Vec3,
        clay: bool,
    ) -> Result<bool> {
        let hash = blake3::Hasher::new()
            .update(model.key.as_bytes())
            .update(&[view as u8, clay as u8])
            .update(bytemuck::bytes_of(&frame.center))
            .update(&frame.span.to_le_bytes())
            .update(bytemuck::bytes_of(&key))
            .finalize();
        if let Some((previous, png)) = &self.last
            && *previous == hash
        {
            std::fs::write(path, png)?;
            return Ok(true);
        }
        if self.renderer.is_none() {
            self.renderer = Some(Renderer::new()?);
        }
        let png = self.renderer.as_ref().unwrap().encode(
            &crate::merge(&model.parts),
            view,
            frame,
            key,
            clay,
        )?;
        std::fs::write(path, &png)?;
        self.last = Some((hash, png));
        Ok(false)
    }
}
