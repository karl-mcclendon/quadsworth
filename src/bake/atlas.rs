use super::*;
use bevy_mikktspace::{Geometry, TangentSpace};
use xatlas_rs_v2::{IndexData, MeshData, MeshDecl, PackOptions, Xatlas};
#[derive(Serialize, Deserialize)]
pub(super) struct Atlas {
    signature: String,
    pub charts: usize,
    pub relocated: usize,
    pub uv: BTreeMap<String, Vec<[Vec2; 3]>>,
}
struct Patch {
    name: String,
    pos: Vec<Vec3>,
    normals: Vec<Vec3>,
    faces: Vec<[u32; 3]>,
    ids: Vec<usize>,
}
impl Atlas {
    fn signature(opts: &Options, parts: &Objects, plan: &Plan) -> Result<String> {
        let mut hash = blake3::Hasher::new();
        hash.update(&serde_json::to_vec(&(opts.size, opts.padding))?);
        for (name, m) in parts {
            hash.update(&serde_json::to_vec(&(name, m.p.len(), m.f.len()))?);
            hash.update(bytemuck::cast_slice(&m.render_split().f));
        }
        for r in &plan.rules {
            if r.density.is_some() || r.seam {
                hash.update(&serde_json::to_vec(&(
                    &r.objects,
                    r.center_mm,
                    r.radius_mm,
                    r.density,
                    r.seam,
                ))?);
            }
        }
        Ok(hash.finalize().to_hex().to_string())
    }
    pub fn refresh(&mut self, opts: &Options, parts: &Objects, plan: &Plan) -> Result<()> {
        self.signature = Self::signature(opts, parts, plan)?;
        Ok(())
    }
    pub fn load(opts: &Options, parts: &Objects, plan: &Plan) -> Result<Self> {
        let signature = Self::signature(opts, parts, plan)?;
        let path = opts.destination().join("atlas.json");
        if path.exists() && !opts.repack {
            let a: Self = serde_json::from_slice(&fs::read(path)?)?;
            ensure!(
                signature == a.signature,
                "topology, resolution or chart rules changed, use --repack to replace the UV layout"
            );
            for (name, m) in parts {
                ensure!(
                    a.uv.get(name).is_some_and(|v| v.len() == m.f.len()
                        && v.iter().flatten().all(|p| p.min_element() >= 0.
                            && p.max_element() <= 1.
                            && p.is_finite())),
                    "invalid atlas for {name}"
                );
            }
            return Ok(a);
        }
        let mut patches = vec![];
        let mut uv = BTreeMap::new();
        for (name, m) in parts {
            ensure!(!m.f.is_empty(), "empty mesh {name}");
            let mut groups = BTreeMap::<usize, Vec<usize>>::new();
            for (i, face) in m.f.iter().enumerate() {
                let p = face.iter().map(|&v| m.p[v as usize]).sum::<Vec3>() / 3.;
                let key = plan
                    .rules
                    .iter()
                    .rposition(|r| (r.seam || r.density.is_some()) && r.matches(name, p))
                    .map_or(0, |k| k + 1);
                groups.entry(key).or_default().push(i);
            }
            let m = m.render_split();
            let n = m.shading_normals();
            for (key, ids) in groups {
                let scale = if key == 0 {
                    1.
                } else {
                    plan.rules[key - 1].density.unwrap_or(1.)
                };
                let mut pos = vec![];
                let mut normals = vec![];
                let mut indices = BTreeMap::new();
                let faces = ids
                    .iter()
                    .map(|&i| {
                        m.f[i].map(|v| {
                            *indices.entry(v).or_insert_with(|| {
                                pos.push(m.p[v as usize] * scale);
                                normals.push(n[v as usize]);
                                (pos.len() - 1) as u32
                            })
                        })
                    })
                    .collect();
                patches.push(Patch {
                    name: name.clone(),
                    pos,
                    normals,
                    faces,
                    ids,
                });
            }
            uv.insert(name.clone(), vec![[Vec2::ZERO; 3]; m.f.len()]);
        }
        let decls: Vec<_> = patches
            .iter()
            .map(|p| MeshDecl {
                vertex_position_data: MeshData::Contiguous(bytemuck::cast_slice(&p.pos)),
                vertex_normal_data: Some(MeshData::Contiguous(bytemuck::cast_slice(&p.normals))),
                index_data: Some(IndexData::U32(bytemuck::cast_slice(&p.faces))),
                ..Default::default()
            })
            .collect();
        let mut a = Xatlas::new();
        for d in &decls {
            a.add_mesh(d)
                .map_err(|e| anyhow::anyhow!("atlas input: {e:?}"))?;
        }
        a.generate(
            &Default::default(),
            &PackOptions {
                resolution: opts.size as u32,
                padding: opts.padding as u32,
                bilinear: true,
                ..Default::default()
            },
        );
        ensure!(
            a.atlas_count() == 1 && a.width() > 0 && a.height() > 0,
            "could not pack a single atlas"
        );
        let extent = Vec2::new(a.width() as f32, a.height() as f32);
        let mut charts = 0;
        for (p, m) in patches.iter().zip(a.meshes()) {
            charts += m.chart_array.len();
            ensure!(p.ids.len() * 3 == m.index_array.len(), "atlas lost faces");
            for (i, &f) in p.ids.iter().enumerate() {
                for k in 0..3 {
                    let v = &m.vertex_array[m.index_array[i * 3 + k] as usize];
                    ensure!(
                        v.xref == p.faces[i][k] && v.atlas_index == 0,
                        "invalid or degenerate face {} {f}",
                        p.name
                    );
                    uv.get_mut(&p.name).unwrap()[f][k] = Vec2::from(v.uv) / extent;
                }
            }
        }
        let relocated = repair(&mut uv, parts, opts.size, opts.padding);
        Ok(Self {
            signature,
            charts,
            relocated,
            uv,
        })
    }
}
struct Frames<'a> {
    mesh: &'a Mesh,
    normals: Vec<Vec3>,
    uv: &'a [[Vec2; 3]],
    tangents: Vec<[Vec4; 3]>,
}
impl Geometry for Frames<'_> {
    fn num_faces(&self) -> usize {
        self.mesh.f.len()
    }
    fn num_vertices_of_face(&self, _: usize) -> usize {
        3
    }
    fn position(&self, f: usize, k: usize) -> [f32; 3] {
        self.mesh.p[self.mesh.f[f][k] as usize].to_array()
    }
    fn normal(&self, f: usize, k: usize) -> [f32; 3] {
        self.normals[self.mesh.f[f][k] as usize].to_array()
    }
    fn tex_coord(&self, f: usize, k: usize) -> [f32; 2] {
        self.uv[f][k].to_array()
    }
    fn set_tangent(&mut self, t: Option<TangentSpace>, f: usize, k: usize) {
        if let Some(t) = t {
            self.tangents[f][k] = Vec4::from(t.tangent_encoded());
        }
    }
}
pub(super) fn split(m: &Mesh, uv: &[[Vec2; 3]]) -> Result<(Mesh, glb::Streams)> {
    let rendered = m.render_split();
    let m = rendered.as_ref();
    let mut adapter = Frames {
        mesh: m,
        normals: m.shading_normals(),
        uv,
        tangents: vec![[Vec4::ZERO; 3]; m.f.len()],
    };
    bevy_mikktspace::generate_tangents(&mut adapter)
        .map_err(|e| anyhow::anyhow!("tangent generation: {e:?}"))?;
    let mut out = Mesh::default();
    let mut s = glb::Streams::default();
    let mut ids = BTreeMap::new();
    for (i, face) in m.f.iter().enumerate() {
        let mut tri = [0; 3];
        for k in 0..3 {
            let t = adapter.tangents[i][k];
            ensure!(
                t.is_finite() && t.w.abs() == 1.,
                "undefined tangent on face {i}"
            );
            let u = uv[i][k];
            let v = face[k] as usize;
            tri[k] = *ids
                .entry((
                    v,
                    u.to_array().map(f32::to_bits),
                    t.to_array().map(f32::to_bits),
                ))
                .or_insert_with(|| {
                    s.uv.push(u);
                    s.normals.push(adapter.normals[v]);
                    s.tangents.push(t);
                    out.p.push(m.p[v]);
                    out.colors.push(Vec3::ONE);
                    out.mask.push(0.);
                    (out.p.len() - 1) as u32
                });
        }
        out.f.push(tri);
    }
    Ok((out, s))
}

pub(super) fn samples([a, b, c]: [Vec2; 3], size: usize) -> impl Iterator<Item = (u32, [f32; 3])> {
    let min = a.min(b).min(c).floor().as_uvec2();
    let max = a
        .max(b)
        .max(c)
        .ceil()
        .as_uvec2()
        .min(glam::UVec2::splat(size as u32));
    let u = b - a;
    let v = c - a;
    let det = u.perp_dot(v);
    (min.y..max.y).flat_map(move |y| {
        (min.x..max.x).filter_map(move |x| {
            let d = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
            let j = d.perp_dot(v) / det;
            let k = u.perp_dot(d) / det;
            let i = 1. - j - k;
            (i >= 0. && j >= 0. && k >= 0.).then_some((y * size as u32 + x, [i, j, k]))
        })
    })
}

fn repair(
    uv: &mut BTreeMap<String, Vec<[Vec2; 3]>>,
    parts: &Objects,
    size: usize,
    padding: usize,
) -> usize {
    let mut taken = vec![false; size * size];
    let mut patches = vec![];
    let scale = size as f32;
    for (name, faces) in uv {
        let m = &parts[name];
        for (face, tri) in faces.iter_mut().enumerate() {
            let coords = tri.map(|u| u * scale);
            let mut count = 0;
            let mut conflict = false;
            for (idx, bary) in samples(coords, size) {
                let cell = &mut taken[idx as usize];
                if *cell && bary.iter().all(|&v| v > 1e-5) {
                    conflict = true;
                }
                *cell = true;
                count += 1;
            }
            if count != 0 && !conflict {
                continue;
            }
            let p = m.f[face].map(|i| m.p[i as usize]);
            let mut k = 0;
            let edge = |i: usize| p[(i + 1) % 3] - p[i];
            for i in 1..3 {
                if edge(i).length_squared() > edge(k).length_squared() {
                    k = i;
                }
            }
            let [a, b, c] = coords;
            let area = (b - a).perp_dot(c - a);
            let dir = edge(k);
            let cross = p[(k + 2) % 3] - p[k];
            let length = dir.length();
            let d = dir.cross(cross).length();
            if d <= 0. {
                continue;
            }
            let w = (length * (area.abs() / d).sqrt()).max(2.);
            let h = (w * d / (length * length)).max(1.5);
            let x = w * dir.dot(cross) / (length * length);
            let mut patch = [Vec2::ZERO; 3];
            patch[(k + 1) % 3] = Vec2::new(w, 0.);
            patch[(k + 2) % 3] = Vec2::new(x, h * area.signum());
            let center = patch.iter().sum::<Vec2>() / 3.;
            let offset = Vec2::splat(0.5) - center;
            let local = patch.map(|p| p + offset);
            let min = local.iter().copied().reduce(Vec2::min).unwrap().floor();
            let max = local.iter().copied().reduce(Vec2::max).unwrap().ceil();
            let extent = (max - min).as_uvec2();
            patches.push((extent, tri, local.map(|p| p - min)));
        }
    }
    patches.sort_by_key(|(extent, _, _)| std::cmp::Reverse(extent.x.max(extent.y)));
    let mut moved = 0;
    let pad = padding.max(1);
    for (extent, face, local) in patches {
        let w = extent.x as usize + 2 * pad;
        let h = extent.y as usize + 2 * pad;
        if w > size || h > size {
            continue;
        }
        'search: for y in 0..=size - h {
            let mut x = 0;
            while x <= size - w {
                let mut skip = 0;
                for row in y..y + h {
                    let i = row * size + x;
                    if let Some(hit) = taken[i..i + w].iter().rposition(|&v| v) {
                        skip = hit + 1;
                        break;
                    }
                }
                if skip == 0 {
                    let at = Vec2::new((x + pad) as f32, (y + pad) as f32);
                    *face = local.map(|p| (at + p) / scale);
                    for row in y..y + h {
                        taken[row * size + x..row * size + x + w].fill(true);
                    }
                    moved += 1;
                    break 'search;
                }
                x += skip;
            }
        }
    }
    moved
}
