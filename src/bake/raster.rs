use super::*;
use crate::material::{byte, srgb};
#[derive(Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Pixel {
    pub index: u32,
    pub source_id: u32,
    pub flow: [u8; 3],
    pub finish: [u8; 4],
    pub detail: u8,
    pub color: [u8; 3],
    pub normal: [u8; 3],
    pub orm: [u8; 3],
    pub id: [u8; 3],
    pub curvature: u8,
    pub thickness: u8,
    pub rejected: u8,
    pub missed: u8,
    pub pos: [f32; 3],
    pub reference: [f32; 3],
    pub geometric: [f32; 3],
    pub face: u32,
    pub chart: u32,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Stats {
    pub uncovered_faces: usize,
    pub missed: usize,
    pub rejected: usize,
    pub repaired: usize,
    pub guided: usize,
    pub correspondence_reused: bool,
    pub field_key: String,
    pub details: usize,
    pub contributions: BTreeMap<String, f64>,
    pub subrays: usize,
    pub rejected_subrays: usize,
    pub detail_reoriented: usize,
    pub detail_conflicts: usize,
    pub light_error: f64,
    pub max_stretch: f32,
    pub max_distance_mm: f32,
    pub worst_mm: Option<Vec3>,
    pub zero_area: usize,
    pub thickness_open: usize,
    pub pixels_per_mm: f32,
}
pub(super) struct Tile {
    pub pixels: Vec<Pixel>,
    pub stats: Stats,
    pub reused: bool,
}
impl ContextData<'_> {
    pub fn tile(&self, job: &Job) -> Result<Tile> {
        let mut hash = blake3::Hasher::new();
        hash.update(env!("QUADSWORTH_BUILD").as_bytes());
        hash.update(&serde_json::to_vec(&(
            job.name,
            &job.sources,
            &job.extras,
            &job.rules,
            self.opts.size,
            self.opts.ao_rays,
        ))?);
        for &name in job.sources.iter().chain(&job.extras) {
            hash.update(self.library.hashes[name].as_bytes());
            hash.update(&self.library.ids[name].to_le_bytes());
        }
        if self.opts.ao_rays > 0 {
            hash.update(self.geometry.as_bytes());
        }
        hash.update(&[u8::from(self.repair.is_some())]);
        hash.update(job.mesh.geometry_hash().as_bytes());
        hash.update(bytemuck::cast_slice(&job.stream.uv));
        hash.update(bytemuck::cast_slice(&job.stream.normals));
        hash.update(bytemuck::cast_slice(&job.stream.tangents));
        if let Some(v) = &job.offsets {
            hash.update(bytemuck::cast_slice(v));
        }
        let key = hash.finalize().to_hex().to_string();
        let file = Path::new(".cache").join(&key);
        let old = self.opts.destination().join(&file);
        let new = self.stage.join(&file);
        if !self.no_cache && old.exists() {
            let data = fs::read(old)?;
            ensure!(
                data.len() >= 36 && blake3::hash(&data[32..]).as_bytes() == &data[..32],
                "cache checksum failed, use --no-cache"
            );
            let end = 36 + u32::from_le_bytes(data[32..36].try_into()?) as usize;
            let mut stats: Stats =
                serde_json::from_slice(data.get(36..end).context("invalid tile header")?)?;
            let field = Path::new(".cache")
                .join(blake3::Hash::from_hex(&stats.field_key)?.to_hex().as_str());
            let source = self.opts.destination().join(&field);
            stats.correspondence_reused = source.try_exists()?;
            if stats.correspondence_reused {
                fs::copy(source, self.stage.join(field))?;
            }
            let pixels = data[end..]
                .as_chunks::<{ size_of::<Pixel>() }>()
                .0
                .iter()
                .map(|v| bytemuck::pod_read_unaligned(v))
                .collect();
            fs::write(new, &data)?;
            return Ok(Tile {
                pixels,
                stats,
                reused: true,
            });
        }
        let tile = self.trace(job)?;
        let meta = serde_json::to_vec(&tile.stats)?;
        let mut data = vec![0; 32];
        data.extend((meta.len() as u32).to_le_bytes());
        data.extend(meta);
        data.extend(bytemuck::cast_slice::<Pixel, u8>(&tile.pixels));
        let digest = blake3::hash(&data[32..]);
        data[..32].copy_from_slice(digest.as_bytes());
        fs::write(new, data)?;
        Ok(tile)
    }
    fn trace<'a>(&self, job: &Job<'a>) -> Result<Tile> {
        let s = &job.stream;
        let size = self.opts.size;
        let mut stats = Stats::default();
        let mut pixels = vec![];
        let join = |names: &BTreeSet<&'a str>| {
            let mut combined = Mesh::default();
            let mut lookup = vec![];
            for &name in names {
                let m = &self.parts[name];
                combined.append(m);
                lookup.extend((0..m.f.len()).map(|i| (name, i)));
            }
            (combined, lookup)
        };
        let mut ranges = BTreeMap::new();
        for names in [&job.sources, &job.extras] {
            let mut start = 0;
            for &name in names {
                let end = start + self.parts[name].f.len();
                ranges.insert(name, (start, end));
                start = end;
            }
        }
        let (base, base_faces) = join(&job.sources);
        let proj = Projector::new(&base, job.name)?;
        let field = self.field(job, &proj)?;
        stats.correspondence_reused = field.reused;
        stats.field_key = field.key;
        let (combined, lookup) = join(&job.extras);
        let detail = if lookup.is_empty() {
            None
        } else {
            Some(Projector::new(&combined, "details")?)
        };
        let directional = job
            .extras
            .iter()
            .any(|s| self.library.families.contains_key(*s));
        let scale = job
            .extras
            .iter()
            .map(|s| {
                let [a, b] = self.parts[*s].bounds();
                (b - a).min_element()
            })
            .fold(f32::INFINITY, f32::min);
        let rays: Vec<_> = (0..self.opts.ao_rays)
            .map(|i| {
                let r = ((i as f32 + 0.5) / self.opts.ao_rays as f32).sqrt();
                let (a, b) = (i as f32 * 2.3999631).sin_cos();
                Vec3::new(r * a, r * b, (1. - r * r).sqrt())
            })
            .collect();
        let mut area = 0.;
        let mut texels = 0.;
        let mut worst = 0.;
        for (face, t) in job.mesh.f.iter().enumerate() {
            let [i, j, k] = t.map(|v| v as usize);
            let [a, b, c] = [i, j, k].map(|v| s.uv[v] * size as f32);
            let [p, q, r] = [i, j, k].map(|v| job.mesh.p[v]);
            let du = b - a;
            let dv = c - a;
            let det = du.perp_dot(dv);
            if det.abs() < 1e-9 {
                stats.zero_area += 1;
                continue;
            }
            let u = ((q - p) * dv.y - (r - p) * du.y) / det;
            let v = ((r - p) * du.x - (q - p) * dv.x) / det;
            let (xx, yy, xy) = (u.length_squared(), v.length_squared(), u.dot(v));
            let ratio = (xx + yy + ((xx - yy).powi(2) + 4. * xy * xy).sqrt())
                / (2. * u.cross(v).length().max(1e-12));
            stats.max_stretch = stats.max_stretch.max(ratio);
            area += (q - p).cross(r - p).length();
            texels += det.abs();
            let adaptive = ((p.distance(q) + p.distance(r) + q.distance(r)) * 0.15).max(0.5);
            let start = pixels.len();
            for (index, [b0, b1, b2]) in atlas::samples([a, b, c], size) {
                let pos = p * b0 + q * b1 + r * b2;
                let n = (s.normals[i] * b0 + s.normals[j] * b1 + s.normals[k] * b2)
                    .try_normalize()
                    .context("undefined smooth normal")?;
                let frame = source::basis(
                    n,
                    s.tangents[i] * b0 + s.tangents[j] * b1 + s.tangents[k] * b2,
                );
                let mut blend = 0.;
                let mut axis = None;
                let mut detail_limit = 0.15;
                let mut cage = adaptive;
                let mut strength = 1.;
                for rule in &job.rules {
                    if rule.matches(job.name, pos) {
                        blend = rule.face_blend.unwrap_or(blend);
                        axis = rule.direction.or(axis);
                        if let Some(a) = rule.detail_angle_deg {
                            detail_limit = a.to_radians().cos();
                        }
                        cage = rule.cage_mm.unwrap_or(cage);
                        strength = rule.normal_strength.unwrap_or(strength);
                    }
                }
                let [l, m, h] = job.original.f[face].map(|v| field.offsets[v as usize]);
                let predicted = l * b0 + m * b1 + h * b2;
                let seed = pos + predicted;
                let origin = pos.as_dvec3();
                let face_n = (q - p).cross(r - p).normalize_or_zero();
                let dir = axis
                    .unwrap_or(n.lerp(face_n, blend))
                    .try_normalize()
                    .context("degenerate projection direction")?
                    .as_dvec3();
                let mut hit = proj.anchor(origin)?;
                let score = |v: &Projection| {
                    let d = v.point.distance(origin) as f32;
                    let delta = v.point.distance(seed.as_dvec3()) as f32;
                    let penalty = if d > cage { 10. } else { 0. };
                    (d + 0.75 * delta) / adaptive + 0.55 * (1. - v.normal.dot(dir) as f32) + penalty
                };
                if predicted.length_squared() > 1e-8 {
                    let guided = proj.anchor(seed.as_dvec3())?;
                    if score(&guided) + 0.01 < score(&hit) {
                        hit = guided;
                        stats.guided += 1;
                    }
                }
                let shading = n.as_dvec3();
                let mut alignment = hit.normal.dot(shading);
                if alignment < 0.65 || hit.point.distance(origin) > cage as f64 {
                    for side in [1., -1.] {
                        if let Some(point) =
                            proj.ray(origin + dir * (cage as f64 * side), -dir * side)
                            && point.distance(origin) <= cage as f64
                        {
                            let alt = proj.anchor(point)?;
                            if score(&alt) < score(&hit)
                                || (alignment < 0.15 && alt.normal.dot(shading) > 0.4)
                                || hit.point.distance(origin) > cage as f64
                            {
                                alignment = alt.normal.dot(shading);
                                hit = alt;
                                if alignment >= 0.65 {
                                    stats.repaired += 1;
                                    break;
                                }
                            }
                        }
                    }
                }
                if alignment < 0.3
                    && let Some(alt) = proj.aligned(
                        origin,
                        shading,
                        (cage as f64).min(2. * hit.point.distance(origin) + 1.),
                    )
                    && alt.normal.dot(shading) > 0.4
                {
                    hit = alt;
                    stats.repaired += 1;
                }
                let (mut name, mut f) = base_faces[hit.face];
                let base_name = name;
                let base_face = f;
                let base_point = hit.point;
                let mut surface = &proj;
                if let Some(d) = &detail
                    && let Some(point) = d.ray(origin + dir * cage as f64, -dir)
                    && point.distance(origin) <= cage as f64
                    && dir.dot(point - hit.point) >= -0.01
                {
                    let candidate = d.anchor(point)?;
                    if candidate.normal.dot(dir) > 0.0 {
                        hit = candidate;
                        (name, f) = lookup[hit.face];
                        surface = d;
                        stats.details += 1;
                    }
                }
                let mut sample = self.library.sample(name, f, &hit);
                let overlay = !std::ptr::eq(surface, &proj);
                let limit = if overlay { detail_limit } else { 0.15 };
                if overlay && sample.normal.dot(n) <= limit {
                    let radius = adaptive.min(cage).min(u.length().max(v.length()) * 2.);
                    let valid = |candidate: &Projection| {
                        if lookup[candidate.face].0 != name
                            || candidate.point.distance(origin) > cage as f64
                        {
                            return false;
                        }
                        let other = self
                            .library
                            .sample(name, lookup[candidate.face].1, candidate);
                        other.id == sample.id && other.normal.dot(n) > limit
                    };
                    if let Some(alt) =
                        surface.oriented_sample(hit.point, shading, radius as f64, valid)
                    {
                        let other = self.library.sample(name, lookup[alt.face].1, &alt);
                        sample.normal = other.normal;
                        stats.detail_reoriented += 1;
                    }
                }
                if self.repair.is_some() && !overlay && sample.normal.dot(n) < 0.35 {
                    for shift in [0.3, 0.7] {
                        let radius = cage.min(adaptive * 0.55 + hit.point.distance(origin) as f32);
                        if let Some(alt) = surface.aligned(
                            origin + dir * (shift * radius as f64),
                            shading,
                            radius as f64,
                        ) && alt.point.distance(origin) <= radius as f64
                        {
                            let (obj, idx) = base_faces[alt.face];
                            let other = self.library.sample(obj, idx, &alt);
                            if other.normal.dot(n) > sample.normal.dot(n) + 0.15
                                && other.normal.dot(n) > 0.35
                                && other.id == sample.id
                                && score(&alt) < score(&hit) + 0.5
                            {
                                hit = alt;
                                sample = other;
                                stats.repaired += 1;
                                break;
                            }
                        }
                    }
                }
                let distance = hit.point.distance(origin) as f32;
                stats.max_distance_mm = stats.max_distance_mm.max(distance);
                let missed = distance > cage;
                if missed {
                    stats.missed += 1;
                }
                let mut axis_flow = mip::axial(
                    (frame.transpose() * sample.flow).truncate(),
                    sample.flow.length(),
                );
                let mut coverage = f32::from(overlay);
                let mut credit = |key: &str, value: f64| {
                    if let Some(total) = stats.contributions.get_mut(key) {
                        *total += value;
                    } else {
                        stats.contributions.insert(key.to_owned(), value);
                    }
                };
                if let Some(d) = &detail {
                    let footprint = u.length().max(v.length());
                    let side = if scale < footprint || directional {
                        5
                    } else {
                        3
                    };
                    let base_sample = if overlay {
                        self.library
                            .sample(base_name, base_face, &proj.anchor(base_point)?)
                    } else {
                        sample
                    };
                    let center_normal = sample.normal;
                    if center_normal.dot(n) <= limit {
                        sample.normal = Vec3::ZERO;
                    }
                    let mut total = 1.;
                    let mut hits = coverage;
                    let mut weights = [name; 25];
                    let mut count = 1;
                    for y in 0..side {
                        for x in 0..side {
                            if x == side / 2 && y == side / 2 {
                                continue;
                            }
                            let delta = (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5))
                                / side as f32
                                - Vec2::splat(0.5);
                            let db = delta.perp_dot(dv) / det;
                            let dc = du.perp_dot(delta) / det;
                            if (b0 - db - dc).min(b1 + db).min(b2 + dc) < 0. {
                                continue;
                            }
                            let shift = (u * delta.x + v * delta.y).as_dvec3();
                            let o = origin + shift;
                            let mut sub = base_sample;
                            let mut key = base_name;
                            if let Some(point) = d.segment(
                                o + dir * cage as f64,
                                -dir,
                                2. * cage as f64,
                                (0, usize::MAX),
                            ) && dir.dot(point - base_point - shift) >= -0.01
                            {
                                let candidate = d.anchor(point)?;
                                if candidate.normal.dot(dir) > 0. {
                                    let (obj, face) = lookup[candidate.face];
                                    sub = self.library.sample(obj, face, &candidate);
                                    key = obj;
                                    hits += 1.;
                                }
                            }
                            weights[count] = key;
                            count += 1;
                            sample.color += sub.color;
                            sample.orm += sub.orm;
                            sample.finish += sub.finish;
                            sample.curvature += sub.curvature;
                            if key == base_name && sub.normal.dot(n) <= 0.15 {
                                let neighbor = proj.anchor(o)?;
                                if neighbor.point.distance(o) <= cage as f64 {
                                    let (neighbor_name, neighbor_face) = base_faces[neighbor.face];
                                    let alternate = self.library.sample(
                                        neighbor_name,
                                        neighbor_face,
                                        &neighbor,
                                    );
                                    if alternate.id == sub.id && neighbor_name == base_name {
                                        sub.normal = alternate.normal;
                                    }
                                }
                            }
                            let threshold = if key == base_name { 0.15 } else { detail_limit };
                            if sub.normal.dot(n) > threshold {
                                sample.normal += sub.normal;
                            } else {
                                stats.rejected_subrays += 1;
                            }
                            axis_flow += mip::axial(
                                (frame.transpose() * sub.flow).truncate(),
                                sub.flow.length(),
                            );
                            total += 1.;
                        }
                    }
                    stats.subrays += count - 1;
                    for key in &weights[..count] {
                        credit(key, 1. / total as f64);
                    }
                    coverage = hits / total;
                    sample.color /= total;
                    sample.orm /= total;
                    sample.finish /= total;
                    sample.curvature /= total;
                    sample.normal = sample.normal.normalize_or(center_normal);
                    axis_flow /= total;
                    if !overlay && hits > 0. {
                        stats.details += 1;
                    }
                } else {
                    credit(name, 1.);
                }
                let dot = sample.normal.dot(n);
                let score = if missed {
                    distance / cage + 1.
                } else {
                    1. - dot
                };
                if score > worst {
                    worst = score;
                    stats.worst_mm = Some(pos);
                }
                let mut tangent = frame.transpose() * sample.normal;
                if dot <= limit || missed {
                    stats.detail_conflicts += usize::from(overlay);
                    stats.rejected += 1;
                    tangent = Vec3::Z;
                } else {
                    let amount = strength * ((dot - 0.15) / 0.35).clamp(0., 1.);
                    tangent = Vec3::Z.lerp(tangent, amount).normalize();
                }
                let normal = (tangent * 0.5 + Vec3::splat(0.5)).to_array().map(byte);
                let decoded = frame * Vec3::from(normal.map(|v| v as f32 / 127.5 - 1.)).normalize();
                for l in [Vec3::X, Vec3::Y, Vec3::Z] {
                    stats.light_error += ((decoded - sample.normal).dot(l)).abs() as f64 / 3.;
                }
                let hn = hit.normal.as_vec3();
                let bias = hit.normal * 0.002;
                let thickness = surface
                    .segment(hit.point - bias, -hit.normal, f64::INFINITY, ranges[name])
                    .map_or_else(
                        || {
                            stats.thickness_open += 1;
                            0.
                        },
                        |p| p.distance(hit.point) as f32,
                    );
                if !rays.is_empty() {
                    let (u, v) = hn.any_orthonormal_pair();
                    let mut occ = 0.;
                    for ray in &rays {
                        let direction = (u * ray.x + v * ray.y + hn * ray.z).as_dvec3();
                        if let Some(h) =
                            self.scene
                                .segment(hit.point + bias, direction, 20., (0, usize::MAX))
                        {
                            occ += (1. - h.distance(hit.point) as f32 / 20.).max(0.);
                        }
                    }
                    sample.orm.x *= 1. - occ / rays.len() as f32;
                }

                let [l, m, h, _] = sample.id.to_le_bytes();
                pixels.push(Pixel {
                    index,
                    source_id: self.library.ids[name] + 1,
                    flow: mip::flow(axis_flow),
                    finish: sample.finish.extend(0.).to_array().map(byte),
                    detail: byte(coverage),
                    color: sample.color.to_array().map(srgb),
                    normal,
                    orm: sample.orm.to_array().map(byte),
                    id: [l, m, h],
                    curvature: byte(0.5 + sample.curvature * 5.),
                    thickness: byte(thickness / 100.),
                    rejected: u8::from(dot <= limit || missed),
                    missed: u8::from(missed),
                    pos: pos.to_array(),
                    reference: sample.normal.to_array(),
                    geometric: hit.normal.as_vec3().to_array(),
                    face: face as u32,
                    chart: 0,
                });
            }
            if start == pixels.len() {
                stats.uncovered_faces += 1;
            }
        }
        stats.pixels_per_mm = (texels / area.max(1e-10)).sqrt();
        stats.light_error /= pixels.len().max(1) as f64;
        Ok(Tile {
            stats,
            pixels,
            reused: false,
        })
    }
}
