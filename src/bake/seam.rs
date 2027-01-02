use super::*;
use glam::Mat3;
use mip::{Level, decode, encode, taps};
use raster::Pixel;

#[derive(Clone, Copy)]
struct Side {
    a: usize,
    b: usize,
    face: usize,
}
pub(super) struct Edges {
    pairs: Vec<[Side; 2]>,
    pub charts: Vec<u32>,
}
#[derive(Clone, Copy)]
struct Point {
    uv: Vec2,
    frame: Mat3,
    chart: u32,
}
#[derive(Default, Clone, Copy, Serialize)]
pub(super) struct Metrics {
    pub pairs: usize,
    pub persistent: usize,
    pub raw_persistent: usize,
    pub flagged_samples: usize,
    pub unsampled: usize,
    pub midpoint_over_30: usize,
    pub source_breaks: usize,
    pub contaminated: usize,
    pub source_error_deg: f32,
    pub max_jump_deg: f32,
}
#[derive(Clone, Copy)]
struct Reading {
    normal: Vec3,
    source: Vec3,
    geometry: Vec3,
    material: [u8; 3],
    foreign: bool,
}
fn degrees(a: Vec3, b: Vec3) -> f32 {
    a.dot(b).clamp(-1., 1.).acos().to_degrees()
}
impl Point {
    fn read(&self, pixels: &[Pixel], size: usize, level: Option<&Level>) -> Option<Reading> {
        let mut source = Vec3::ZERO;
        let mut geometry = Vec3::ZERO;
        let mut material = [0; 3];
        let mut most = 0.;
        let mut local = Vec3::ZERO;
        let mut foreign = false;
        for (i, w) in taps(self.uv, size) {
            let p = &pixels[i];
            if level.is_none() {
                local += decode(p.normal) * w;
                foreign |= p.chart != self.chart && w > 0.01;
            }
            if p.chart != self.chart {
                continue;
            }
            if w > most {
                most = w;
                material = p.id;
            }
            source += Vec3::from(p.reference) * w;
            geometry += Vec3::from(p.geometric) * w;
        }
        if let Some(l) = level {
            for (i, w) in taps(self.uv, l.size) {
                let p = &l.texels[i];
                local += decode(p.channels[1]) * w;
                foreign |= p.chart != self.chart && w > 0.01;
            }
        }
        Some(Reading {
            normal: self.frame * local.try_normalize()?,
            source: source.try_normalize()?,
            geometry: geometry.try_normalize()?,
            material,
            foreign,
        })
    }
}
impl Edges {
    pub fn new(job: &Job, next: &mut u32) -> Self {
        let mut pairs = vec![];
        let mut edges = BTreeMap::<(u32, u32), Side>::new();
        let mut adj = vec![vec![]; job.mesh.f.len()];
        let s = &job.stream;
        for (face, (orig, split)) in job.original.f.iter().zip(&job.mesh.f).enumerate() {
            for (mut i, mut j) in [(0, 1), (1, 2), (2, 0)] {
                if orig[i] > orig[j] {
                    std::mem::swap(&mut i, &mut j);
                }
                let side = Side {
                    a: split[i] as usize,
                    b: split[j] as usize,
                    face,
                };
                if let Some(old) = edges.insert((orig[i], orig[j]), side) {
                    if s.uv[old.a] == s.uv[side.a] && s.uv[old.b] == s.uv[side.b] {
                        adj[old.face].push(face);
                        adj[face].push(old.face);
                    } else {
                        pairs.push([old, side]);
                    }
                }
            }
        }
        let mut charts = vec![0; adj.len()];
        for root in 0..charts.len() {
            if charts[root] != 0 {
                continue;
            }
            *next += 1;
            let mut stack = vec![root];
            charts[root] = *next;
            while let Some(v) = stack.pop() {
                for &other in &adj[v] {
                    if charts[other] == 0 {
                        charts[other] = *next;
                        stack.push(other);
                    }
                }
            }
        }
        Self { pairs, charts }
    }
    pub fn border(&self, j: &Job, pixels: &mut [Pixel], opts: &Options, distances: &mut [f32]) {
        if opts.padding == 0 {
            return;
        }
        let size = opts.size;
        let center = |i: usize| Vec2::new((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
        for side in self.pairs.iter().flatten() {
            let chart = self.charts[side.face];
            let [a, b] = [side.a, side.b].map(|v| j.stream.uv[v] * size as f32);
            let coords = j.mesh.f[side.face].map(|i| j.stream.uv[i as usize] * size as f32);
            let interior: Vec<_> = atlas::samples(coords, size)
                .map(|(i, _)| i as usize)
                .filter(|&i| pixels[i].chart == chart && pixels[i].face == side.face as u32)
                .collect();
            let steps = (a.distance(b) * 2.).ceil().max(1.) as usize;
            for k in 0..=steps {
                let at = a.lerp(b, k as f32 / steps as f32);
                let x = at.x as usize;
                let y = at.y as usize;
                let mut best = f32::INFINITY;
                let mut source = None;
                for dy in y.saturating_sub(2)..=(y + 2).min(size - 1) {
                    for dx in x.saturating_sub(2)..=(x + 2).min(size - 1) {
                        let i = dy * size + dx;
                        if pixels[i].chart == chart && pixels[i].index as usize == i {
                            let d = at.distance_squared(center(i));
                            if d < best {
                                best = d;
                                source = Some(i);
                            }
                        }
                    }
                }
                if best > 4. {
                    for &i in &interior {
                        let d = at.distance_squared(center(i));
                        if d < best {
                            best = d;
                            source = Some(i);
                        }
                    }
                }
                let Some(src) = source else { continue };
                for (i, w) in taps(at / size as f32, size) {
                    if w < 0.0001 || pixels[i].chart != 0 && pixels[i].index as usize == i {
                        continue;
                    }
                    let d = at.distance_squared(center(i));
                    if d < distances[i] {
                        distances[i] = d;
                        pixels[i] = pixels[src];
                    }
                }
            }
        }
    }
    fn point(&self, side: Side, s: &glb::Streams, t: f32) -> Point {
        let Side { a, b, face } = side;
        let n = s.normals[a]
            .lerp(s.normals[b], t)
            .normalize_or(s.normals[a].normalize_or(Vec3::Z));
        Point {
            frame: source::basis(n, s.tangents[a].lerp(s.tangents[b], t)),
            uv: s.uv[a].lerp(s.uv[b], t),
            chart: self.charts[face],
        }
    }
    fn scan(
        &self,
        job: &Job,
        pixels: &[Pixel],
        opts: &Options,
        level: Option<&Level>,
        mut updates: Option<&mut BTreeMap<usize, (Vec3, f32)>>,
    ) -> (Metrics, Vec<Value>) {
        let mut m = Metrics {
            pairs: self.pairs.len(),
            ..Default::default()
        };
        let mut regions = vec![];
        let mut valid = 0;
        for pair in &self.pairs {
            let mut flags = 0;
            let mut raw = 0;
            let face_normals = pair.map(|side| {
                let [a, b, c] = job.mesh.f[side.face].map(|i| job.mesh.p[i as usize]);
                (b - a).cross(c - a).normalize_or_zero()
            });
            let mut peak = 0.0f32;
            for step in 1..10 {
                let points = pair.map(|side| self.point(side, &job.stream, step as f32 / 10.));
                let [Some(a), Some(b)] = points.map(|p| p.read(pixels, opts.size, level)) else {
                    m.unsampled += 1;
                    continue;
                };
                valid += 1;
                let angle = degrees(a.normal, b.normal);
                m.max_jump_deg = m.max_jump_deg.max(angle);
                if step == 5 && angle > 30. {
                    m.midpoint_over_30 += 1;
                }
                m.contaminated += usize::from(a.foreign || b.foreign);
                m.source_error_deg +=
                    0.5 * (degrees(a.normal, a.source) + degrees(b.normal, b.source));
                raw += usize::from(angle > opts.max_normal_error_deg);
                if a.material != b.material
                    || degrees(a.geometry, b.geometry) > 40.
                        && degrees(a.source, b.source) > 30.
                        && degrees(face_normals[0], face_normals[1]) > 35.
                        && a.geometry.dot(face_normals[0]) > 0.7
                        && b.geometry.dot(face_normals[1]) > 0.7
                {
                    m.source_breaks += 1;
                    continue;
                }
                if angle > opts.max_normal_error_deg {
                    flags += 1;
                    m.flagged_samples += 1;
                    peak = peak.max(angle);
                }
                if let Some(map) = updates.as_deref_mut()
                    && angle > 1.
                {
                    let Some(common) = (a.normal + b.normal).try_normalize() else {
                        continue;
                    };
                    for (point, reading) in points.into_iter().zip([a, b]) {
                        let correction = point.frame.transpose() * (common - reading.normal);
                        for (i, w) in taps(point.uv, opts.size) {
                            if pixels[i].chart == point.chart && w > 0.001 {
                                let entry = map.entry(i).or_default();
                                entry.0 += correction * w;
                                entry.1 += w;
                            }
                        }
                    }
                }
            }
            m.raw_persistent += usize::from(raw >= 5);
            if flags >= 5 {
                m.persistent += 1;
                let Side { a, b, .. } = pair[0];
                let (u, v) = (job.mesh.p[a], job.mesh.p[b]);
                regions.push((peak,json!({"peak_deg":peak,"samples":flags,"rule":{"objects":[job.name],"center_mm":u.midpoint(v),"radius_mm":u.distance(v)*0.6,"density":1.5,"seam":true}})));
            }
        }
        m.source_error_deg /= valid.max(1) as f32;
        regions.sort_by(|a, b| b.0.total_cmp(&a.0));
        (m, regions.into_iter().take(8).map(|v| v.1).collect())
    }
    pub fn solve(
        &self,
        job: &Job,
        pixels: &mut [Pixel],
        opts: &Options,
        row: &mut Value,
    ) -> Metrics {
        let mut updates = BTreeMap::new();
        let (baseline, mut regions) = self.scan(job, pixels, opts, None, Some(&mut updates));
        let mut best = baseline;
        let mut trials = vec![];
        for gain in [0.8, 1.0, 1.2, 0.5, 0.25] {
            if updates.is_empty() {
                break;
            }
            let mut old = vec![];
            for (&i, &(v, w)) in &updates {
                let p = &mut pixels[i];
                old.push((i, p.normal));
                let new = decode(p.normal) + v * (gain / w.max(0.25));
                if new.z > 0.05 {
                    p.normal = encode(new);
                }
            }
            let (candidate, found) = self.scan(job, pixels, opts, None, None);
            let keep = candidate.unsampled <= best.unsampled
                && candidate.persistent <= best.persistent
                && candidate.raw_persistent <= best.raw_persistent
                && candidate.flagged_samples <= best.flagged_samples
                && candidate.source_error_deg <= baseline.source_error_deg + 2.
                && (candidate.persistent < best.persistent
                    || candidate.flagged_samples < best.flagged_samples
                    || candidate.max_jump_deg + 0.1 < best.max_jump_deg);
            trials.push(json!({"gain":gain,"kept":keep,"metrics":candidate}));
            if keep {
                best = candidate;
                regions = found;
            } else {
                for (i, n) in old {
                    pixels[i].normal = n;
                }
            }
            updates.clear();
            self.scan(job, pixels, opts, None, Some(&mut updates));
        }
        row["seams"] = json!({"before":baseline,"after":best,"trials":trials,"findings":regions});
        best
    }
    pub fn measure(&self, job: &Job, pixels: &[Pixel], opts: &Options, level: &Level) -> Metrics {
        self.scan(job, pixels, opts, Some(level), None).0
    }
}

pub(super) fn trial_ok(
    original: &Job,
    before: &raster::Tile,
    next: &Job,
    after: &raster::Tile,
    opts: &Options,
) -> bool {
    let covered = |tile: &raster::Tile| {
        let mut indices: Vec<_> = tile.pixels.iter().map(|p| p.index).collect();
        indices.sort_unstable();
        indices
    };
    if covered(before) != covered(after) {
        return false;
    }
    let score = |job: &Job, tile: &raster::Tile| {
        let mut pixels = vec![Pixel::default(); opts.size * opts.size];
        let edge = Edges::new(job, &mut 0);
        for &p in &tile.pixels {
            pixels[p.index as usize] = Pixel {
                chart: edge.charts[p.face as usize],
                ..p
            };
        }
        edge.border(
            job,
            &mut pixels,
            opts,
            &mut vec![f32::INFINITY; opts.size * opts.size],
        );
        output::dilate(&mut pixels, opts.size, opts.padding);
        edge.solve(job, &mut pixels, opts, &mut json!({}))
    };
    let a = score(original, before);
    let b = score(next, after);
    b.persistent <= a.persistent
        && b.flagged_samples <= a.flagged_samples
        && b.unsampled <= a.unsampled
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samples_bilinear_in_the_local_tangent_frame() {
        let mut pixels = vec![
            Pixel {
                chart: 1,
                geometric: Vec3::Z.to_array(),
                reference: Vec3::Z.to_array(),
                normal: encode(Vec3::Z),
                ..Default::default()
            };
            4
        ];
        pixels[0].normal = encode(Vec3::X);
        pixels[1].normal = encode(-Vec3::X);
        let point = Point {
            uv: Vec2::splat(0.5),
            frame: Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2),
            chart: 1,
        };
        let r = point.read(&pixels, 2, None).unwrap();
        assert!(r.normal.dot(-Vec3::Y) > 0.999);
        assert!(!r.foreign);
        pixels[0].chart = 2;
        assert!(point.read(&pixels, 2, None).unwrap().foreign);
        for p in &mut pixels {
            p.chart = 2;
        }
        assert!(point.read(&pixels, 2, None).is_none());
    }
}
