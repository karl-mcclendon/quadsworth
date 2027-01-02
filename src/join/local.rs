use super::{Join, Mesh, Objects, Sample, closed, connected};
use crate::{collider::SolidProjector, crossings::Guard};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};

struct Band {
    segments: Vec<(Vec3, Vec3, f32)>,
    lo: Vec3,
    hi: Vec3,
    width: f32,
}
impl Band {
    fn new(a: &Mesh, b: &Mesh, op: &Join) -> Result<Self> {
        let guard = Guard::new(b, 0.);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        let mut segments = Vec::new();
        for &f in &a.f {
            guard.cuts(f.map(|i| a.p[i as usize]), |[p, q]| {
                let x = p.as_vec3();
                let v = q.as_vec3() - x;
                if v.length_squared() > 0. {
                    lo = lo.min(x).min(q.as_vec3());
                    hi = hi.max(x).max(q.as_vec3());
                    segments.push((x, v, v.length_squared().recip()));
                }
            });
        }
        ensure!(
            !segments.is_empty(),
            "localized join needs a transverse intersection"
        );
        let width = op.blend.max(op.local_blend.unwrap_or(0.)) + op.cell * 2.;
        Ok(Self {
            segments,
            lo,
            hi,
            width,
        })
    }
    fn fade(&self, p: Vec3, radius: f32) -> f32 {
        let d2 = self
            .segments
            .iter()
            .map(|&(a, v, k)| {
                let d = p - a;
                (d - v * (d.dot(v) * k).clamp(0., 1.)).length_squared()
            })
            .fold(radius * radius, f32::min);
        let t = ((1. - d2.sqrt() / radius) * 2.5).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
    fn near(&self, p: Vec3, margin: f32) -> bool {
        let r2 = (self.width + margin).powi(2);
        if p.distance_squared(p.clamp(self.lo, self.hi)) > r2 {
            return false;
        }
        self.segments.iter().any(|&(a, v, k)| {
            let d = p - a;
            (d - v * (d.dot(v) * k).clamp(0., 1.)).length_squared() <= r2
        })
    }
}

fn edge(i: u32, j: u32) -> (u32, u32) {
    (i.min(j), i.max(j))
}
fn edges([a, b, c]: [u32; 3]) -> [(u32, u32); 3] {
    [(a, b), (b, c), (c, a)]
}

fn refine(m: &mut Mesh, band: &Band, cell: f32) -> Result<()> {
    let mut candidates = std::mem::take(&mut m.f);
    let start = m.p.len();
    for _ in 0..24 {
        let mut split = HashMap::new();
        for &f in &candidates {
            for (i, j) in edges(f) {
                let (a, b) = (m.p[i as usize], m.p[j as usize]);
                let length = a.distance(b);
                if length <= cell || split.contains_key(&edge(i, j)) {
                    continue;
                }
                let p = a.midpoint(b);
                if !band.near(p, length * 0.5) {
                    continue;
                }
                ensure!(
                    m.p.len() - start < 2_000_000,
                    "local refinement exceeds two million added vertices, increase cell size"
                );
                split.insert(edge(i, j), m.p.len() as u32);
                m.p.push(p);
                m.colors
                    .push(m.colors[i as usize].midpoint(m.colors[j as usize]));
                m.mask.push((m.mask[i as usize] + m.mask[j as usize]) * 0.5);
            }
        }
        if split.is_empty() {
            m.f = candidates;
            return Ok(());
        }
        let mut next = Vec::with_capacity(candidates.len());
        for f in candidates {
            let mid = edges(f).map(|(i, j)| split.get(&edge(i, j)).copied());
            match mid.iter().flatten().count() {
                0 => next.push(f),
                3 => {
                    let [a, b, c] = f;
                    let [u, v, w] = mid.map(Option::unwrap);
                    next.extend([[a, u, w], [u, b, v], [w, v, c], [u, v, w]]);
                }
                1 => {
                    let i = mid.iter().position(Option::is_some).unwrap();
                    let (a, b, c) = (f[i], f[(i + 1) % 3], f[(i + 2) % 3]);
                    let u = mid[i].unwrap();
                    next.extend([[a, u, c], [u, b, c]]);
                }
                _ => {
                    let i = (mid.iter().position(Option::is_none).unwrap() + 1) % 3;
                    let (a, b, c) = (f[i], f[(i + 1) % 3], f[(i + 2) % 3]);
                    let u = mid[i].unwrap();
                    let v = mid[(i + 1) % 3].unwrap();
                    next.push([u, b, v]);
                    let d = |i: u32, j: u32| m.p[i as usize].distance_squared(m.p[j as usize]);
                    if d(a, v) < d(u, c) {
                        next.extend([[a, u, v], [a, v, c]]);
                    } else {
                        next.extend([[a, u, c], [u, v, c]]);
                    }
                }
            }
        }
        candidates = next;
    }
    anyhow::bail!("local refinement did not converge, increase cell size")
}

fn trim(
    source: &Mesh,
    other: &Solid,
    band: &Band,
    cell: f32,
    inside: bool,
    out: &mut Mesh,
) -> Result<Vec<u32>> {
    let mut m = source.clone();
    refine(&mut m, band, cell)?;
    if inside {
        for f in &mut m.f {
            f.swap(1, 2);
        }
    }
    let mut keep = Vec::with_capacity(m.p.len());
    let [lo, hi] = other.mesh.bounds();
    let margin = cell * 0.15;
    for &p in &m.p {
        if p.cmplt(lo - margin).any() || p.cmpgt(hi + margin).any() {
            keep.push(!inside);
            continue;
        }
        let (d, _) = other.projector.signed_sample(p.as_dvec3())?;
        let d = if inside { -d } else { d };
        keep.push(d > 0. && (d > margin as f64 || !band.near(p, 0.)));
    }
    let mut rim = BTreeMap::new();
    for round in 0..16 {
        let mut frontier = std::collections::BTreeSet::new();
        for &f in &m.f {
            if f.iter().all(|&i| keep[i as usize]) {
                continue;
            }
            for (i, j) in edges(f) {
                if keep[i as usize] && keep[j as usize] && !frontier.remove(&(j, i)) {
                    frontier.insert((i, j));
                }
            }
        }
        rim.clear();
        let mut remove = Vec::new();
        for (i, j) in frontier {
            if rim.insert(i, j).is_some() {
                remove.push(i);
            }
        }
        if remove.is_empty() {
            break;
        }
        ensure!(round < 15, "could not separate boundary fans");
        for i in remove {
            keep[i as usize] = false;
        }
    }
    let mut map = vec![u32::MAX; m.p.len()];
    for f in m.f {
        if !f.iter().all(|&i| keep[i as usize]) {
            continue;
        }
        let mapped = f.map(|id| {
            let i = id as usize;
            if map[i] == u32::MAX {
                map[i] = out.p.len() as u32;
                out.p.push(m.p[i]);
                out.colors.push(m.colors[i]);
                out.mask.push(m.mask[i]);
            }
            map[i]
        });
        out.f.push(mapped);
    }
    let start = *rim
        .keys()
        .next()
        .context("empty join boundary, reduce cell")?;
    let mut cursor = start;
    let mut ring = Vec::new();
    loop {
        let v = map[cursor as usize];
        ensure!(
            v != u32::MAX && band.near(m.p[cursor as usize], cell),
            "invalid cut boundary, reduce cell"
        );
        ring.push(v);
        cursor = rim
            .remove(&cursor)
            .context("branched cut boundary, reduce cell")?;
        if cursor == start {
            break;
        }
    }
    ensure!(
        ring.len() >= 3 && rim.is_empty(),
        "expected one closed crossing loop per attachment, {} edges followed, {} extra edges at {:?}",
        ring.len(),
        rim.len(),
        rim.keys().next().map(|&i| m.p[i as usize])
    );
    Ok(ring)
}

fn stitch(m: &mut Mesh, a: &[u32], mut b: Vec<u32>, cell: f32) -> Result<()> {
    let (n, k) = (a.len(), b.len());
    ensure!(
        n.saturating_mul(k) <= 32_000_000,
        "join perimeter too complex, increase cell"
    );
    let point = |i: u32| m.p[i as usize];
    b.reverse();
    let start = b
        .iter()
        .enumerate()
        .min_by(|(_, i), (_, j)| {
            point(**i)
                .distance_squared(point(a[0]))
                .total_cmp(&point(**j).distance_squared(point(a[0])))
        })
        .unwrap()
        .0;
    b.rotate_left(start);
    let mut back = vec![false; (n + 1) * (k + 1)];
    let mut cost = vec![f32::INFINITY; k + 1];
    cost[0] = 0.;
    for i in 0..=n {
        for j in 0..=k {
            if i + j == 0 {
                continue;
            }
            let d = point(a[i % n]).distance_squared(point(b[j % k]));
            let advance = j == 0 || (i > 0 && cost[j] < cost[j - 1]);
            back[i * (k + 1) + j] = advance;
            let prev = if advance { cost[j] } else { cost[j - 1] };
            cost[j] = prev + d;
        }
    }
    let (mut i, mut j) = (n, k);
    while i + j > 0 {
        let (x, y) = (a[i % n], b[j % k]);
        ensure!(
            point(x).distance(point(y)) <= cell * 12.,
            "cut boundaries diverged near {:?}, reduce cell",
            point(x)
        );
        if back[i * (k + 1) + j] {
            i -= 1;
            m.f.push([a[i], x, y]);
        } else {
            j -= 1;
            m.f.push([x, y, b[j]]);
        }
    }
    Ok(())
}

struct Solid<'a> {
    mesh: &'a Mesh,
    projector: SolidProjector,
}
impl<'a> Solid<'a> {
    fn new(mesh: &'a Mesh) -> Result<Self> {
        Ok(Self {
            mesh,
            projector: SolidProjector::new(mesh, "join")?,
        })
    }
    fn field(&self, p: Vec3) -> Result<Sample> {
        let (d, h) = self.projector.signed_sample(p.as_dvec3())?;
        let mut color = Vec3::ZERO;
        let mut mask = 0.;
        for (i, w) in self.mesh.f[h.face].into_iter().zip(h.barycentric) {
            color += self.mesh.colors[i as usize] * w as f32;
            mask += self.mesh.mask[i as usize] * w as f32;
        }
        Ok(Sample {
            d: d as f32,
            color,
            mask,
        })
    }
}

fn shape(m: &mut Mesh, a: &Solid, b: &Solid, band: &Band, op: &Join) -> Result<()> {
    let mut links = vec![Vec::new(); m.p.len()];
    for &face in &m.f {
        for (i, j) in edges(face) {
            links[i as usize].push(j as usize);
        }
    }
    let mut active = Vec::new();
    let mut seam = vec![0.; m.p.len()];
    for (i, &p) in m.p.iter().enumerate() {
        if !band.near(p, 0.) {
            continue;
        }
        let width = op.blend + (op.local_blend.unwrap_or(op.blend) - op.blend) * op.influence(p);
        let da = a.projector.signed_sample(p.as_dvec3())?.0;
        let db = b.projector.signed_sample(p.as_dvec3())?.0;
        let distance = if op.subtract { da + db } else { da - db }.abs() as f32;
        if distance < width + 2. * op.cell {
            let w = (1. - distance / (width + 2. * op.cell)).max(0.);
            let scale = ((width + 2. * op.cell) / band.width).powi(2);
            let fade = band.fade(p, width + 2. * op.cell);
            if fade > 0. {
                active.push((i, width, w * scale * fade, fade));
            }
        }
    }
    let mut next = m.p.clone();
    let passes = ((band.width / op.cell).powi(2) * 0.56).clamp(8., 512.) as usize;
    for _ in 0..passes {
        for &(i, _, w, _) in &active {
            let mut delta = Vec3::ZERO;
            for &j in &links[i] {
                delta += m.p[j] - m.p[i];
            }
            next[i] = m.p[i] + delta * (0.52 * w / links[i].len() as f32);
        }
        std::mem::swap(&mut m.p, &mut next);
    }
    for &(i, width, _, fade) in &active {
        let mut sa = a.field(m.p[i])?;
        if op.subtract {
            sa.d = -sa.d;
        }
        let sb = b.field(m.p[i])?;
        let (combined, t) = sa.combine(sb, width);
        m.colors[i] = m.colors[i]
            .lerp(combined.color, fade)
            .clamp(Vec3::ZERO, Vec3::ONE);
        m.mask[i] = (m.mask[i] + fade * (combined.mask - m.mask[i])).clamp(0., 1.);
        seam[i] = 4. * t * (1. - t) * fade;
    }
    if op.passes() > 0 {
        op.fair_seam(m, seam)?;
    }
    Ok(())
}

fn pair(base: &Mesh, other: &Mesh, op: &Join) -> Result<Mesh> {
    let band = Band::new(base, other, op)?;
    let mut result = Mesh::default();
    {
        let a = Solid::new(base)?;
        let b = Solid::new(other)?;
        let first = trim(base, &b, &band, op.cell, false, &mut result).context("base cut")?;
        let second =
            trim(other, &a, &band, op.cell, op.subtract, &mut result).context("attachment cut")?;
        stitch(&mut result, &first, second, op.cell)?;
        closed(&result)?;
        connected(&result)?;
        shape(&mut result, &a, &b, &band, op)?;
    }
    result.check()?;
    for &f in &result.f {
        let [x, y, z] = f.map(|i| result.p[i as usize].as_dvec3());
        ensure!(
            (y - x).cross(z - x).length_squared() > 1e-22,
            "collapsed join triangle at {x}"
        );
    }
    let (count, point, _) = Guard::new(&result, 0.).self_hits();
    ensure!(
        count == 0,
        "localized join has {count} self crossings near {point:?}, adjust blend or reduce cell"
    );
    Ok(result)
}

pub(super) fn join(objects: &Objects, op: &Join) -> Result<Mesh> {
    ensure!(op.blend > 0., "localized joining requires positive blend");
    for name in &op.objects {
        let mesh = &objects[name];
        mesh.check()?;
        connected(mesh).with_context(|| format!("join input {name}"))?;
        let origin = mesh.p[0].as_dvec3();
        let mut volume = 0.;
        for &f in &mesh.f {
            let [a, b, c] = f.map(|i| mesh.p[i as usize].as_dvec3() - origin);
            let normal = (b - a).cross(c - a);
            ensure!(
                normal.length_squared() > 1e-22,
                "collapsed triangle in {name}"
            );
            volume += a.dot(normal);
        }
        ensure!(volume > 0., "expected outward winding in {name}");
    }
    let mut result = objects[&op.objects[0]].clone();
    for name in &op.objects[1..] {
        result = pair(&result, &objects[name], op).with_context(|| format!("joining {name}"))?;
    }
    Ok(result)
}
