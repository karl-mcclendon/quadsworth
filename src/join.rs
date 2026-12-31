use crate::{mesh::Mesh, scene::Objects};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use std::collections::BTreeSet;

#[derive(serde::Serialize, serde::Deserialize, Clone, clap::Args)]
#[serde(deny_unknown_fields)]
#[group(id = "JoinArgs")]
pub struct Join {
    pub name: String,
    #[arg(long, help = "Sampling grid spacing in millimeters")]
    pub cell: f32,
    #[arg(long, help = "Width of the smooth union in millimeters")]
    pub blend: f32,
    #[arg(
        long,
        help = "Use a C2-continuous smooth minimum across the blend band"
    )]
    #[serde(default, skip_serializing_if = "is_false")]
    pub c2: bool,
    #[arg(
        long,
        help = "Blend width in mm at the center of the transition region"
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_blend: Option<f32>,
    #[arg(
        long,
        default_value_t = 0,
        help = "Biharmonic fairing passes within the blend band"
    )]
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fair: u16,
    #[arg(long, help = "Maximum fairing displacement in mm, default one cell")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_shift: Option<f32>,
    #[arg(long, value_parser=crate::mesh::parse_vec,allow_hyphen_values=true,help="Center X,Y,Z of the optional transition region in mm")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<Vec3>,
    #[arg(long, value_parser=crate::mesh::parse_vec,allow_hyphen_values=true,help="Ellipsoid radii X,Y,Z in mm, fading to zero at the boundary")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radii: Option<Vec3>,
    #[arg(required=true,num_args=2..)]
    pub objects: Vec<String>,
}

fn is_false(x: &bool) -> bool {
    !*x
}
fn is_zero(x: &u16) -> bool {
    *x == 0
}

#[derive(Copy, Clone)]
struct Sample {
    d: f32,
    color: Vec3,
    mask: f32,
}

impl Sample {
    fn empty(d: f32) -> Self {
        Self {
            d,
            color: Vec3::ZERO,
            mask: 0.,
        }
    }
    fn combine(self, b: Self, k: f32, c2: f32) -> (Self, f32) {
        if b.d >= self.d + k {
            return (self, 0.);
        }
        if self.d >= b.d + k {
            return (b, 1.);
        }
        let mut t = 0.5 + 0.5 * (self.d - b.d) / k;
        let mut d = self.d + (b.d - self.d) * t - k * t * (1. - t);
        if c2 > 0. {
            let h = 1. - (self.d - b.d).abs() / k;
            let cubic = self.d.min(b.d) - k * h * h * h / 6.;
            let weight = 0.5 * h * h;
            let influence = if self.d <= b.d { weight } else { 1. - weight };
            d += (cubic - d) * c2;
            t += (influence - t) * c2;
        }
        (
            Self {
                d,
                color: self.color.lerp(b.color, t),
                mask: self.mask + (b.mask - self.mask) * t,
            },
            t,
        )
    }
}

fn closed(mesh: &Mesh) -> Result<()> {
    let mut edges = Vec::with_capacity(3 * mesh.f.len());
    for &[x, y, z] in &mesh.f {
        for (i, j) in [(x, y), (y, z), (z, x)] {
            edges.push((i.min(j), i.max(j), i < j));
        }
    }
    edges.sort_unstable();
    ensure!(
        edges
            .chunk_by(|a, b| a.0 == b.0 && a.1 == b.1)
            .all(|e| e.len() == 2 && e[0].2 != e[1].2),
        "expected a closed, consistently wound manifold surface"
    );
    Ok(())
}

fn closest(p: Vec3, u: Vec3, v: Vec3) -> (f32, f32) {
    let a = u.dot(p);
    let b = v.dot(p);
    if a <= 0. && b <= 0. {
        return (0., 0.);
    }
    let c = u.dot(p - u);
    let d = v.dot(p - u);
    if c >= 0. && d <= c {
        return (1., 0.);
    }
    let f = a * d - c * b;
    if f <= 0. && a >= 0. && c <= 0. {
        return (a / (a - c), 0.);
    }
    let g = u.dot(p - v);
    let h = v.dot(p - v);
    if h >= 0. && g <= h {
        return (0., 1.);
    }
    let j = g * b - a * h;
    if j <= 0. && b >= 0. && h <= 0. {
        return (0., b / (b - h));
    }
    let k = c * h - g * d;
    if k <= 0. && d >= c && g >= h {
        let t = (d - c) / ((d - c) + (g - h));
        return (1. - t, t);
    }
    (j / (k + j + f), f / (k + j + f))
}

struct Grid {
    origin: Vec3,
    cell: f32,
    dims: [usize; 3],
    data: Vec<Sample>,
    seam: Vec<u8>,
}

impl Grid {
    fn add(&mut self, m: &Mesh, k: f32, op: &Join) -> Result<()> {
        let [nx, ny, nz] = self.dims;
        let local = op.local_blend.unwrap_or(op.blend) / self.cell;
        let max_k = k.max(local);
        let band = max_k + 2.;
        let region = op
            .center
            .zip(op.radii)
            .filter(|_| local > k)
            .map(|(center, radii)| {
                (
                    (center - self.origin) / self.cell,
                    radii / self.cell + Vec3::splat(band),
                )
            });
        let points: Vec<_> = m.p.iter().map(|p| (*p - self.origin) / self.cell).collect();
        let mut winding = vec![0i32; self.data.len()];
        let mut field = vec![Sample::empty(band * band); self.data.len()];
        for tri in &m.f {
            let [i, j, l] = tri.map(|t| t as usize);
            let [a, b, c] = [points[i], points[j], points[l]];
            let lo = a.min(b).min(c);
            let hi = a.max(b).max(c);
            let u = b - a;
            let v = c - a;
            let normal = u.cross(v);
            if normal.length_squared() == 0. {
                continue;
            }
            let pa = a.as_dvec3();
            let pb = b.as_dvec3();
            let pc = c.as_dvec3();
            let det = (pb - pa).cross(pc - pa).x;
            if det != 0. {
                for z in lo.z.ceil() as usize..=hi.z as usize {
                    for y in lo.y.ceil() as usize..=hi.y as usize {
                        let q = glam::DVec3::new(0., y as f64, z as f64);
                        let side = |s: glam::DVec3, t: glam::DVec3| (s - q).cross(t - q).x;
                        let pass = |d: f64, s: glam::DVec3, t: glam::DVec3| {
                            if d == 0. {
                                ((s.z, s.y) < (t.z, t.y)) == (det > 0.)
                            } else {
                                (d > 0.) == (det > 0.)
                            }
                        };
                        let w = side(pb, pc);
                        let r = side(pc, pa);
                        let s = side(pa, pb);
                        if pass(w, pb, pc) && pass(r, pc, pa) && pass(s, pa, pb) {
                            let x = ((pa.x * w + pb.x * r + pc.x * s) / det).ceil() as usize;
                            ensure!(x < nx, "scan conversion failed, adjust cell size");
                            winding[x + nx * (y + ny * z)] += if det > 0. { 1 } else { -1 };
                        }
                    }
                }
            }
            let band = if region.is_some_and(|(center, radii)| {
                (center.clamp(lo, hi) - center).abs().cmpgt(radii).any()
            }) {
                k + 2.
            } else {
                band
            };
            let n = normal.normalize();
            let start = (lo - Vec3::splat(band))
                .ceil()
                .to_array()
                .map(|a| a as usize);
            let end = (hi + Vec3::splat(band))
                .floor()
                .to_array()
                .map(|a| a as usize);
            for z in start[2]..=end[2].min(nz - 1) {
                for y in start[1]..=end[1].min(ny - 1) {
                    let base = nx * (y + ny * z);
                    let row = Vec3::new(0., y as f32, z as f32) - a;
                    let dy = (lo.y - y as f32).max(y as f32 - hi.y).max(0.);
                    let dz = (lo.z - z as f32).max(z as f32 - hi.z).max(0.);
                    let yz = dy * dy + dz * dz;
                    if yz >= band * band {
                        continue;
                    }
                    for x in start[0]..=end[0].min(nx - 1) {
                        let sample = &mut field[base + x];
                        let dx = (lo.x - x as f32).max(x as f32 - hi.x).max(0.);
                        if dx * dx + yz >= sample.d {
                            continue;
                        }
                        let p = Vec3::new(x as f32 + row.x, row.y, row.z);
                        let plane = n.dot(p);
                        if plane * plane >= sample.d {
                            continue;
                        }
                        let (s, t) = closest(p, u, v);
                        let d = (p - s * u - t * v).length_squared();
                        if d < sample.d {
                            let w = 1. - s - t;
                            sample.d = d;
                            sample.color = (m.colors[i] * w + m.colors[j] * s + m.colors[l] * t)
                                .clamp(Vec3::ZERO, Vec3::ONE);
                            sample.mask =
                                (m.mask[i] * w + m.mask[j] * s + m.mask[l] * t).clamp(0., 1.);
                        }
                    }
                }
            }
        }
        let mut enclosed = false;
        for row in 0..ny * nz {
            let mut inside = 0;
            for i in row * nx..(row + 1) * nx {
                inside += winding[i];
                let mut s = field[i];
                if inside == 0 && s.d >= band * band {
                    continue;
                }
                let distance = s.d.sqrt().max(0.0001);
                s.d = if inside == 0 {
                    distance
                } else {
                    enclosed = true;
                    -distance
                };
                let influence = if (op.c2 || op.local_blend.is_some())
                    && (self.data[i].d - s.d).abs() < max_k
                {
                    let p = Vec3::new((i % nx) as f32, (row % ny) as f32, (row / ny) as f32);
                    op.influence(self.origin + p * self.cell)
                } else {
                    0.
                };
                let width = k + (local - k) * influence;
                let (sample, t) =
                    self.data[i].combine(s, width, if op.c2 { influence } else { 0. });
                self.data[i] = sample;
                if let Some(seam) = self.seam.get_mut(i) {
                    let old = (*seam as f32) * (1. - t);
                    *seam = old.max(255. * 4. * t * (1. - t)).round() as u8;
                }
            }
            ensure!(
                inside == 0,
                "unbalanced surface crossings, adjust cell size"
            );
        }
        ensure!(enclosed, "object too small for grid, reduce cell");
        Ok(())
    }

    fn resolve_ambiguities(&mut self) -> Result<()> {
        let [nx, ny, nz] = self.dims;
        let stride = nx * ny;
        let corners = [
            0,
            1,
            nx,
            nx + 1,
            stride,
            stride + 1,
            stride + nx,
            stride + nx + 1,
        ];
        for _ in 0..8 {
            let mut changes = 0;
            for z in 0..nz - 1 {
                for y in 0..ny - 1 {
                    let row = nx * (y + ny * z);
                    for i in row..row + nx - 1 {
                        if self.data[i].d.abs() > 1.8 {
                            continue;
                        }
                        let neg = self.data[i].d < 0.;
                        for [a, b] in [[1, nx], [nx, stride], [stride, 1]] {
                            if (self.data[i + a].d < 0.) == neg
                                || (self.data[i + b].d < 0.) == neg
                                || (self.data[i + a + b].d < 0.) != neg
                            {
                                continue;
                            }
                            let (p, q) = if neg { (i, i + a + b) } else { (i + a, i + b) };
                            let target = if self.data[p].d > self.data[q].d {
                                p
                            } else {
                                q
                            };
                            self.data[target].d = 0.01;
                            changes += 1;
                            break;
                        }
                        let mask = corners.iter().enumerate().fold(0u8, |bits, (j, c)| {
                            bits | (((self.data[i + c].d < 0.) as u8) << j)
                        });
                        let pair = if mask.count_ones() == 6 { !mask } else { mask };
                        if matches!(pair, 0x81 | 0x42 | 0x24 | 0x18) {
                            let p = i + corners[pair.trailing_zeros() as usize];
                            let q = i + corners[7 - pair.leading_zeros() as usize];
                            let target = if self.data[p].d.abs() < self.data[q].d.abs() {
                                p
                            } else {
                                q
                            };
                            self.data[target].d = if pair == mask { 0.01 } else { -0.01 };
                            changes += 1;
                        }
                    }
                }
            }
            if changes == 0 {
                return Ok(());
            }
        }
        anyhow::bail!("ambiguous grid corners, reduce cell size")
    }

    fn extract(mut self, op: &Join) -> Result<Mesh> {
        self.resolve_ambiguities()?;
        let [nx, ny, nz] = self.dims;
        let strides = [1, nx, nx * ny];
        let mut ids = vec![u32::MAX; self.data.len()];
        let mut m = Mesh::default();
        let mut weights = Vec::new();
        for z in 0..nz - 1 {
            for y in 0..ny - 1 {
                for x in 0..nx - 1 {
                    let i = x + nx * (y + ny * z);
                    let negative = self.data[i].d < 0.;
                    let idx = |corner: usize| {
                        i + (corner & 1) + ((corner >> 1) & 1) * nx + (corner >> 2) * nx * ny
                    };
                    if (1..8).all(|j| (self.data[idx(j)].d < 0.) == negative) {
                        continue;
                    }
                    let mut pos = Vec3::ZERO;
                    let mut color = Vec3::ZERO;
                    let mut mask = 0.;
                    let mut count = 0.;
                    let mut weight = 0.;
                    for (axis, &stride) in strides.iter().enumerate() {
                        for corner in 0..8 {
                            if corner & (1 << axis) != 0 {
                                continue;
                            }
                            let a = self.data[idx(corner)];
                            let b = self.data[idx(corner) + stride];
                            if (a.d < 0.) == (b.d < 0.) {
                                continue;
                            }
                            let t = (a.d / (a.d - b.d)).clamp(0.001, 0.999);
                            let mut q = Vec3::new(
                                (corner & 1) as f32,
                                ((corner >> 1) & 1) as f32,
                                (corner >> 2) as f32,
                            );
                            q[axis] = t;
                            pos += q;
                            color += a.color.lerp(b.color, t);
                            mask += a.mask + (b.mask - a.mask) * t;
                            if !self.seam.is_empty() {
                                let index = idx(corner);
                                weight += self.seam[index] as f32 * (1. - t)
                                    + self.seam[index + stride] as f32 * t;
                            }
                            count += 1.;
                        }
                    }
                    ids[i] = m.p.len() as u32;
                    let cell = Vec3::new(x as f32, y as f32, z as f32);
                    m.p.push(self.origin + (cell + pos / count) * self.cell);
                    m.colors.push((color / count).clamp(Vec3::ZERO, Vec3::ONE));
                    m.mask.push((mask / count).clamp(0., 1.));
                    if op.fair > 0 {
                        weights.push(weight / (255. * count));
                    }
                    for axis in 0..3 {
                        if (self.data[i + strides[axis]].d < 0.) == negative {
                            continue;
                        }
                        let j = strides[(axis + 1) % 3];
                        let k = strides[(axis + 2) % 3];
                        ensure!(i >= j + k, "surface clipped by grid");
                        let [a, b, c, d] = [ids[i], ids[i - j], ids[i - j - k], ids[i - k]];
                        ensure!(![b, c, d].contains(&u32::MAX), "surface clipped by grid");
                        let (b, d) = if negative { (b, d) } else { (d, b) };
                        let diag =
                            |s: u32, t: u32| m.p[s as usize].distance_squared(m.p[t as usize]);
                        if diag(a, c) < diag(b, d) {
                            m.f.extend([[a, b, c], [a, c, d]]);
                        } else {
                            m.f.extend([[a, b, d], [b, c, d]]);
                        }
                    }
                }
            }
        }
        relax(&mut m);
        if op.fair > 0 {
            op.fair_seam(&mut m, weights)?;
        }
        m.check()?;
        closed(&m).context("ambiguous union, use a smaller cell size")?;
        connected(&m)?;
        Ok(m)
    }
}

fn relax(mesh: &mut Mesh) {
    let mut delta = vec![Vec3::ZERO; mesh.p.len()];
    let mut count = vec![0u32; mesh.p.len()];
    for &i in mesh.f.iter().flatten() {
        count[i as usize] += 1;
    }
    for _ in 0..3 {
        for amount in [0.54, -0.56] {
            delta.fill(Vec3::ZERO);
            for &f in &mesh.f {
                let [a, b, c] = f.map(|i| i as usize);
                for (i, j) in [(a, b), (b, c), (c, a)] {
                    delta[i] += mesh.p[j] - mesh.p[i];
                }
            }
            for ((point, d), n) in mesh.p.iter_mut().zip(&delta).zip(&count) {
                *point += *d * (amount / (*n).max(1) as f32);
            }
        }
    }
}

fn connected(mesh: &Mesh) -> Result<()> {
    fn root(ids: &mut [usize], mut i: usize) -> usize {
        while ids[i] != i {
            ids[i] = ids[ids[i]];
            i = ids[i];
        }
        i
    }
    let mut ids: Vec<_> = (0..mesh.p.len()).collect();
    for face in &mesh.f {
        let [a, b, c] = face.map(|i| root(&mut ids, i as usize));
        ids[b] = a;
        ids[c] = a;
    }
    let first = root(&mut ids, 0);
    ensure!(
        (1..ids.len()).all(|i| root(&mut ids, i) == first),
        "union has disconnected surfaces, check overlap or resolution"
    );
    Ok(())
}

impl Join {
    fn influence(&self, p: Vec3) -> f32 {
        let (Some(c), Some(r)) = (self.center, self.radii) else {
            return 1.;
        };
        let t = (2. - 2. * ((p - c) / r).length()).clamp(0., 1.);
        (t * t * t * (10. + t * (6. * t - 15.))).clamp(0., 1.)
    }
    fn fair_seam(&self, m: &mut Mesh, mut weights: Vec<f32>) -> Result<()> {
        let limit = self.max_shift.unwrap_or(self.cell);
        let mut degree = vec![0_u32; m.p.len()];
        for i in m.f.iter().flatten() {
            degree[*i as usize] += 1;
        }
        for (i, w) in weights.iter_mut().enumerate() {
            *w *= self.influence(m.p[i]) * (1. - m.mask[i]);
        }
        let laplacian = |points: &[Vec3], result: &mut [Vec3]| {
            result.fill(Vec3::ZERO);
            for &face in &m.f {
                let [a, b, c] = face.map(|i| i as usize);
                for (i, j) in [(a, b), (b, c), (c, a)] {
                    result[i] += points[j] - points[i];
                }
            }
            for (p, n) in result.iter_mut().zip(&degree) {
                *p /= (*n).max(1) as f32;
            }
        };
        let mut points = m.p.clone();
        let mut curvature = vec![Vec3::ZERO; points.len()];
        let mut change = curvature.clone();
        for _ in 0..self.fair {
            laplacian(&points, &mut curvature);
            laplacian(&curvature, &mut change);
            for (i, p) in points.iter_mut().enumerate() {
                if weights[i] > 0. {
                    let delta = (*p - m.p[i]) - 0.22 * weights[i] * change[i];
                    *p = m.p[i] + delta.clamp_length_max(limit * weights[i]);
                }
            }
        }
        m.deform(points)?;
        Ok(())
    }
    pub fn run(&self, objects: &mut Objects) -> Result<()> {
        ensure!(
            self.objects.len() >= 2 && !self.name.is_empty(),
            "join requires an output name and at least two inputs"
        );
        ensure!(
            self.cell.is_finite() && self.cell > 0. && self.blend.is_finite() && self.blend >= 0.,
            "invalid grid spacing or blend"
        );
        ensure!(
            !objects.contains_key(&self.name) || self.objects.contains(&self.name),
            "output name already exists"
        );
        ensure!(
            !(self.c2 || self.fair > 0) || self.blend > 0.,
            "transition controls require a positive blend"
        );
        ensure!(self.fair <= 512, "fair must be in 0..=512");
        if let Some(limit) = self.max_shift {
            ensure!(
                self.fair > 0 && limit.is_finite() && limit > 0.,
                "max_shift requires fair and a positive finite distance"
            );
        }
        if let Some(local) = self.local_blend {
            ensure!(
                local.is_finite() && local > 0. && (local / self.cell).is_finite(),
                "local_blend must be a positive finite distance"
            );
        }
        if self.center.is_some() || self.radii.is_some() || self.local_blend.is_some() {
            ensure!(
                (self.c2 || self.fair > 0 || self.local_blend.is_some())
                    && self.center.is_some_and(Vec3::is_finite)
                    && self
                        .radii
                        .is_some_and(|r| r.is_finite() && r.min_element() > 0.),
                "transition region requires c2, fair or local_blend, a finite center and positive radii"
            );
        }
        let mut seen = BTreeSet::new();
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for name in &self.objects {
            ensure!(seen.insert(name), "duplicate input {name}");
            let m = objects
                .get(name)
                .with_context(|| format!("unknown object {name}"))?;
            ensure!(
                m.marks.is_empty(),
                "join changes topology; remove marks on {name} first"
            );
            closed(m).with_context(|| format!("join input {name}"))?;
            let [a, b] = m.bounds();
            lo = lo.min(a);
            hi = hi.max(b);
        }
        let k = self.blend / self.cell;
        let max_k = k.max(self.local_blend.unwrap_or(self.blend) / self.cell);
        let mut pad = Vec3::new(3.173, 3.341, 3.571) + Vec3::splat(k);
        if let Some((center, radii)) = self.center.zip(self.radii).filter(|_| max_k > k) {
            let margin = ((center + radii - hi).max(lo - center + radii) / self.cell)
                .min(Vec3::splat(max_k));
            pad += (margin - Vec3::splat(k)).ceil().max(Vec3::ZERO);
        }
        let origin = lo - pad * self.cell;
        let dims = ((hi - lo) / self.cell + pad * 2.)
            .ceil()
            .to_array()
            .map(|d| d as usize);
        let count = dims
            .iter()
            .try_fold(1usize, |n, d| n.checked_mul(*d))
            .context("grid size overflow")?;
        ensure!(
            count > 0 && count <= 24_000_000,
            "grid exceeds 24M samples, increase cell size or join a smaller region"
        );
        let mut grid = Grid {
            cell: self.cell,
            origin,
            dims,
            data: vec![Sample::empty(2. * max_k + 4.); count],
            seam: if self.fair > 0 {
                vec![0; count]
            } else {
                Vec::new()
            },
        };
        for name in &self.objects {
            grid.add(&objects[name], k, self)
                .with_context(|| format!("sampling {name}"))?;
        }
        let result = grid.extract(self)?;
        for name in &self.objects {
            objects.remove(name);
        }
        objects.insert(self.name.clone(), result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{probe, scene::Sphere};

    fn pair(offset: f32) -> Objects {
        let sphere = |x: f32, color| {
            Sphere {
                center: Vec3::X * x,
                radius: 5.,
                segments: 32,
                color: Some(color),
            }
            .build(32)
            .unwrap()
        };
        let mut b = sphere(offset, Vec3::Z);
        b.mask.fill(1.);
        Objects::from([("a".into(), sphere(-offset, Vec3::X)), ("b".into(), b)])
    }
    fn join() -> Join {
        Join {
            name: "body".into(),
            objects: vec!["a".into(), "b".into()],
            cell: 0.4,
            blend: 2.,
            c2: false,
            local_blend: None,
            fair: 0,
            max_shift: None,
            center: None,
            radii: None,
        }
    }
    #[test]
    fn blended_shell_is_closed_and_reproducible() {
        let mut solids = pair(3.);
        let mut replay = solids.clone();
        let op = join();
        op.run(&mut solids).unwrap();
        op.run(&mut replay).unwrap();
        assert_eq!(solids.len(), 1);
        let output = &solids["body"];
        assert_eq!(output.p, replay["body"].p);
        assert_eq!(output.f, replay["body"].f);
        assert_eq!(probe::audit(&solids)["findings"], serde_json::json!({}));
        let [low, high] = output.bounds();
        assert!((low.x + 8.).abs() < op.cell && (high.x - 8.).abs() < op.cell);
        let seam = probe::project(&solids, &[Vec3::ZERO], Vec3::Y).unwrap();
        let height = seam[0]["offset_mm"].as_f64().unwrap();
        assert!((4.35..4.8).contains(&height));
        assert!(output.mask.iter().any(|v| *v > 0.2 && *v < 0.8));
        for (w, color) in output.mask.iter().zip(&output.colors) {
            assert!(color.abs_diff_eq(Vec3::X.lerp(Vec3::Z, *w), 1e-5));
        }
    }

    #[test]
    fn rejected_joins_leave_operands_unchanged() {
        let mut solids = pair(9.);
        let op = join();
        assert!(op.run(&mut solids).is_err());
        assert_eq!(solids.len(), 2);
        let mut solids = pair(3.);
        let mut bad = join();
        bad.cell = 0.00001;
        assert!(bad.run(&mut solids).is_err());
        let mut bad = join();
        bad.objects[1] = "a".into();
        assert!(bad.run(&mut solids).is_err());
        solids.get_mut("a").unwrap().f.pop();
        assert!(op.run(&mut solids).is_err());
        assert!(solids.contains_key("a") && solids.contains_key("b"));
    }
    #[test]
    fn smooth_minimum_matches_curvature_at_band_edges() {
        let value = |d, c2| Sample::empty(0.).combine(Sample::empty(d), 1., c2).0.d;
        let second = |x: f32, c2: f32| {
            let h = 0.01;
            (value(x + h, c2) - 2. * value(x, c2) + value(x - h, c2)) / (h * h)
        };
        assert!((value(0., 1.) + 1. / 6.).abs() < 1e-6);
        for edge in [-1., 1.] {
            assert!(second(edge, 1.).abs() < 0.01);
            assert!(second(edge, 0.).abs() > 0.2);
            assert_eq!(value(edge * 2., 1.), value(edge * 2., 0.));
        }
        assert!((second(-0.01, 1.) - second(0.01, 1.)).abs() < 0.002);
    }

    #[test]
    fn local_fairing_reduces_curvature_error_and_respects_limits() {
        let mut raw = pair(3.);
        let mut refined = raw.clone();
        let mut op = join();
        op.c2 = true;
        op.center = Some(Vec3::Y * 4.);
        op.radii = Some(Vec3::splat(4.));
        op.run(&mut raw).unwrap();
        op.fair = 12;
        op.max_shift = Some(0.03);
        op.run(&mut refined).unwrap();
        let before = &raw["body"];
        let after = &refined["body"];
        assert_eq!(before.colors, after.colors);
        assert_eq!(before.mask, after.mask);
        assert_eq!(before.f, after.f);
        let mut moved = 0;
        for (i, p) in before.p.iter().enumerate() {
            let shift = p.distance(after.p[i]);
            if p.y <= 0. || before.mask[i] == 1. {
                assert_eq!(shift, 0.);
            }
            assert!(shift <= 0.03 * (1. - before.mask[i]) + 1e-6);
            if shift > 1e-4 {
                moved += 1;
            }
        }
        assert!(moved > 20);
        let roughness = |mesh: &Mesh| {
            let mut curvature = vec![Vec3::ZERO; mesh.p.len()];
            let mut count = vec![0f32; mesh.p.len()];
            for &face in &mesh.f {
                let [a, b, c] = face.map(|i| i as usize);
                for (i, j) in [(a, b), (b, c), (c, a)] {
                    curvature[i] += mesh.p[j] - mesh.p[i];
                    count[i] += 1.;
                }
            }
            curvature
                .iter()
                .zip(count)
                .map(|(v, n)| v.length_squared() / n)
                .sum::<f32>()
        };
        assert!(roughness(after) < roughness(before));
        assert_eq!(probe::audit(&refined)["findings"], serde_json::json!({}));
    }

    #[test]
    fn local_width_changes_one_side_of_a_seam() {
        let mut base = pair(3.);
        let mut local = base.clone();
        let mut op = join();
        op.run(&mut base).unwrap();
        op.local_blend = Some(3.2);
        op.center = Some(Vec3::Y * 4.4);
        op.radii = Some(Vec3::splat(3.));
        op.run(&mut local).unwrap();
        let measure = |objects: &Objects, d| {
            probe::project(objects, &[Vec3::ZERO], d).unwrap()[0]["offset_mm"]
                .as_f64()
                .unwrap()
        };
        assert!(measure(&local, Vec3::Y) - measure(&base, Vec3::Y) > 0.15);
        assert!((measure(&local, -Vec3::Y) - measure(&base, -Vec3::Y)).abs() < 1e-5);
    }

    #[test]
    fn transition_options_are_opt_in_and_atomic() {
        let legacy = serde_json::json!({"name":"body","objects":["a","b"],"cell":0.5,"blend":2.});
        let mut op: Join = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&op).unwrap(), legacy);
        let mut objects = pair(3.);
        op.center = Some(Vec3::ZERO);
        op.c2 = true;
        assert!(op.run(&mut objects).is_err());
        op.radii = Some(Vec3::ZERO);
        assert!(op.run(&mut objects).is_err());
        op.radii = Some(Vec3::ONE);
        op.max_shift = Some(1.);
        assert!(op.run(&mut objects).is_err());
        op.fair = 1;
        op.max_shift = Some(-1.);
        assert!(op.run(&mut objects).is_err());
        assert_eq!(objects.len(), 2);
    }
}
