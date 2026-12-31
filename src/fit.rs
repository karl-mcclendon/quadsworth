use crate::{
    mesh::Mesh,
    scene::{Objects, select},
};
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    object: String,
    target: String,
    outline: Vec<Vec2>,
    profile: Vec<(f32, f32)>,
    lower_profile: Option<Vec<(f32, f32)>>,
    blend: f32,
    #[serde(default)]
    relax: u16,
    border: Option<Border>,
    #[serde(default)]
    mirror: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Border {
    width: f32,
    upper: Vec3,
    lower: Vec3,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
pub(crate) fn profile(stops: &[(f32, f32)], d: f32) -> f32 {
    let i = stops.partition_point(|s| s.0 < d);
    if i == 0 {
        return stops[0].1;
    }
    if i == stops.len() {
        return stops[i - 1].1;
    }
    let (a, b) = (stops[i - 1], stops[i]);
    let h = b.0 - a.0;
    let t = (d - a.0) / h;
    let slope = |k: usize| {
        let x = stops[k.saturating_sub(1)];
        let y = stops[(k + 1).min(stops.len() - 1)];
        (y.1 - x.1) / (y.0 - x.0)
    };
    a.1 + (b.1 - a.1) * smooth(t) + h * t * (1. - t) * (slope(i - 1) * (1. - t) - slope(i) * t)
}
fn curve(knots: &[Vec2]) -> Vec<Vec2> {
    let n = knots.len();
    let mut points = vec![];
    for i in 0..n {
        let [a, b, c, d] = [i + n - 1, i, i + 1, i + 2].map(|k| knots[k % n]);
        for j in 0..12 {
            let u = j as f32 / 12.;
            points.push(
                b + 0.5
                    * u
                    * ((c - a)
                        + u * ((2. * a - 5. * b + 4. * c - d) + u * (-a + 3. * b - 3. * c + d))),
            );
        }
    }
    points.push(points[0]);
    points
}
fn distance(p: Vec2, points: &[Vec2]) -> (f32, Vec2) {
    let mut inside = false;
    let mut best = f32::INFINITY;
    let mut closest = Vec2::ZERO;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let v = b - a;
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * v.x / v.y {
            inside = !inside;
        }
        let q = a + v * ((p - a).dot(v) / v.length_squared().max(1e-10)).clamp(0., 1.);
        let d = q.distance_squared(p);
        if d < best {
            best = d;
            closest = q;
        }
    }
    (best.sqrt() * if inside { -1. } else { 1. }, closest)
}

fn vertex(m: &mut Mesh, i: u32, j: u32, t: f32) -> u32 {
    let id = m.p.len() as u32;
    let (i, j) = (i as usize, j as usize);
    m.p.push(m.p[i].lerp(m.p[j], t));
    m.colors.push(m.colors[i].lerp(m.colors[j], t));
    m.mask.push(m.mask[i] + (m.mask[j] - m.mask[i]) * t);
    id
}
fn refine(m: &mut Mesh, near: impl Fn(Vec3) -> bool) {
    let split: Vec<_> = m.p.iter().copied().map(near).collect();
    let mut mid = HashMap::new();
    for tri in std::mem::take(&mut m.f) {
        let [a, b, c] = tri;
        let edge = [(a, b), (b, c), (c, a)].map(|(i, j)| {
            if !(split[i as usize] && split[j as usize]) {
                return None;
            }
            Some(
                *mid.entry((i.min(j), i.max(j)))
                    .or_insert_with(|| vertex(m, i, j, 0.5)),
            )
        });
        match edge {
            [None, None, None] => m.f.push(tri),
            [Some(u), Some(v), Some(w)] => m.f.extend([[a, u, w], [u, b, v], [w, v, c], [u, v, w]]),
            _ => {
                let k = (0..3)
                    .find(|&k| edge[k].is_some() && edge[(k + 2) % 3].is_none())
                    .unwrap();
                let (i, j, l) = (tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]);
                let x = edge[k].unwrap();
                m.f.push([i, x, l]);
                if let Some(y) = edge[(k + 1) % 3] {
                    m.f.extend([[x, j, y], [x, y, l]]);
                } else {
                    m.f.push([x, j, l]);
                }
            }
        }
    }
}
fn compact(m: &mut Mesh) {
    let mut id = vec![u32::MAX; m.p.len()];
    for &i in m.f.iter().flatten() {
        id[i as usize] = 0;
    }
    let mut k = 0;
    for (i, dst) in id.iter_mut().enumerate() {
        if *dst == 0 {
            *dst = k as u32;
            m.p[k] = m.p[i];
            m.mask[k] = m.mask[i];
            m.colors[k] = m.colors[i];
            k += 1;
        }
    }
    m.p.truncate(k);
    m.colors.truncate(k);
    m.mask.truncate(k);
    for i in m.f.iter_mut().flatten() {
        *i = id[*i as usize];
    }
    m.marks.retain(|_, i| {
        *i = id[*i as usize];
        *i != u32::MAX
    });
}

impl Fit {
    pub fn run(&self, parts: &mut Objects) -> Result<()> {
        ensure!(
            self.object != self.target && self.blend > 0. && self.outline.len() >= 3,
            "expected a closed contour and positive blend"
        );
        let (center, radius) = parts
            .get(&self.target)
            .and_then(|m| m.sphere)
            .context("target must be an undeformed sphere")?;
        for stops in std::iter::once(&self.profile).chain(&self.lower_profile) {
            ensure!(
                stops.len() >= 2 && stops[0].0 == 0. && stops.windows(2).all(|s| s[0].0 < s[1].0),
                "profile needs increasing distances from zero"
            );
        }
        let points = curve(&self.outline);
        ensure!(
            points
                .iter()
                .all(|p| p.distance(center.truncate()) < radius),
            "outline must lie within target projection"
        );
        if self.mirror {
            ensure!(
                parts
                    .values()
                    .any(|m| m.sphere == Some((center * Vec3::new(-1., 1., 1.), radius))),
                "missing reflected target"
            );
        }
        let m = select(parts, Some(&self.object))?;
        let relative = |p: Vec3| {
            Vec3::new(
                if self.mirror {
                    p.x.abs() * center.x.signum()
                } else {
                    p.x
                },
                p.y,
                p.z,
            ) - center
        };
        let near = |p: Vec3| {
            let q = relative(p);
            q.z >= 0.
                && q.z < radius + self.blend * 2.
                && q.truncate().length_squared() < (radius + self.blend).powi(2)
        };
        if self.relax > 0 {
            let mut neighbors = HashMap::<usize, Vec<usize>>::new();
            for tri in &m.f {
                for k in 0..3 {
                    let i = tri[k] as usize;
                    if near(m.p[i]) {
                        neighbors
                            .entry(i)
                            .or_default()
                            .push(tri[(k + 1) % 3] as usize);
                    }
                }
            }
            let active: Vec<_> = neighbors
                .into_iter()
                .filter_map(|(i, ring)| {
                    let xy = relative(m.p[i]).truncate() + center.truncate();
                    let d = distance(xy, &points).0;
                    let weight = 0.7 * smooth(1. - d / self.blend) * (1. - m.mask[i]);
                    (weight > 0.).then_some((i, ring, weight))
                })
                .collect();
            let mut changes = Vec::with_capacity(active.len());
            for _ in 0..self.relax {
                for (i, ring, w) in &active {
                    let mean = ring.iter().map(|&k| m.p[k].z).sum::<f32>() / ring.len() as f32;
                    changes.push((*i, (mean - m.p[*i].z) * w));
                }
                for (i, dz) in changes.drain(..) {
                    m.p[i].z += dz;
                }
            }
        }
        for _ in 0..2 {
            refine(m, near);
        }
        let mut distances = vec![f32::INFINITY; m.p.len()];
        let deform = |p: Vec3, d: f32, q: Vec2| {
            let v = relative(p);
            let radial = v.truncate().length();
            let sphere = center.z + (radius * radius - radial * radial).max(0.).sqrt();
            let upper = smooth(0.5 + (q.y - center.y) * 0.2);
            let h = profile(&self.profile, d);
            let bottom = self.lower_profile.as_ref().map_or(h, |s| profile(s, d));
            let offset = bottom + (h - bottom) * upper;
            let fade = smooth(
                (radius - radial)
                    / (radius - q.distance(center.truncate())).clamp(0.1, self.blend * 0.65),
            );
            let blend = (1. - smooth(d / self.blend)) * fade;
            let mut z = p.z + (sphere + offset - p.z) * blend;
            if radial < radius {
                let floor = sphere + offset.min(d * 0.5 + 0.02).min(0.75);
                let soft = (d * 0.4).min(1.0);
                z = z.max(floor)
                    + (soft - (z - floor).abs()).max(0.).powi(2) / (4. * soft.max(0.0001));
            }
            if d == 0. {
                z = sphere - 0.02;
            }
            Vec3::new(p.x, p.y, z)
        };
        for (i, &p) in m.p.iter().enumerate() {
            if !near(p) {
                continue;
            }
            let xy = relative(p).truncate() + center.truncate();
            let (d, _) = distance(xy, &points);
            distances[i] = if d.abs() < 1e-5 { 1e-5 } else { d };
        }
        let mut intersections = HashMap::new();
        for f in std::mem::take(&mut m.f) {
            if f.iter().all(|&i| distances[i as usize] >= 0.) {
                m.f.push(f);
                continue;
            }
            let mut poly = Vec::with_capacity(4);
            for k in 0..3 {
                let (i, j) = (f[k], f[(k + 1) % 3]);
                let (a, b) = (distances[i as usize], distances[j as usize]);
                if a >= 0. {
                    poly.push(i);
                }
                if (a < 0.) != (b < 0.) {
                    ensure!(
                        a.is_finite() && b.is_finite(),
                        "contour crosses the projection depth limit"
                    );
                    let id = *intersections
                        .entry((i.min(j), i.max(j)))
                        .or_insert_with(|| {
                            let id = vertex(m, i, j, a / (a - b));
                            distances.push(0.);
                            id
                        });
                    poly.push(id);
                }
            }
            for k in 2..poly.len() {
                m.f.push([poly[0], poly[k - 1], poly[k]]);
            }
        }
        ensure!(
            !intersections.is_empty(),
            "no opening cut, check placement or mesh density"
        );
        if let Some(b) = &self.border {
            ensure!(
                b.width > 0.
                    && [b.upper, b.lower]
                        .iter()
                        .all(|c| c.min_element() >= 0. && c.max_element() <= 1.),
                "expected positive border width and linear RGB"
            );
        }
        for (i, (p, &d)) in m.p.iter_mut().zip(&distances).enumerate() {
            if d >= 0. && d.is_finite() {
                let xy = relative(*p).truncate() + center.truncate();
                let (_, q) = distance(xy, &points);
                *p = deform(*p, d, q);
                if let Some(b) = &self.border {
                    let top = smooth(0.5 + (q.y - center.y) * 0.35);
                    let tint = b.lower.lerp(b.upper, top);
                    m.colors[i] = tint.lerp(m.colors[i], smooth(d / b.width));
                }
            }
        }
        if self.relax > 0 {
            let mut ring: Vec<[u32; 3]> = Vec::new();
            for &[a, b, c] in &m.f {
                if distances[a as usize].is_finite()
                    && distances[b as usize].is_finite()
                    && distances[c as usize].is_finite()
                {
                    ring.push([a, b, c]);
                }
            }
            let mut sum = vec![(0f32, 0u32); m.p.len()];
            let active: Vec<_> = distances
                .iter()
                .enumerate()
                .filter_map(|(i, &d)| {
                    if !d.is_finite() || d <= 0. {
                        return None;
                    }
                    let v = relative(m.p[i]);
                    let weight = 0.72
                        * smooth(d / 0.55)
                        * smooth(
                            (radius + self.blend - v.truncate().length()) / (self.blend * 0.5),
                        );
                    let cap = if v.truncate().length() < radius {
                        center.z
                            + (radius * radius - v.truncate().length_squared())
                                .max(0.)
                                .sqrt()
                    } else {
                        f32::NEG_INFINITY
                    };
                    Some((i, weight, cap))
                })
                .collect();
            for _ in 0..self.relax.min(9) {
                for tri in &ring {
                    for k in 0..3 {
                        let a = tri[k] as usize;
                        let b = tri[(k + 1) % 3] as usize;
                        sum[a].0 += m.p[b].z - m.p[a].z;
                        sum[a].1 += 1;
                    }
                }
                for &(i, weight, cap) in &active {
                    let (delta, count) = sum[i];
                    sum[i] = (0., 0);
                    if count >= 5 {
                        m.p[i].z = (m.p[i].z + weight * delta / count as f32).max(cap);
                    }
                }
            }
        }
        compact(m);
        m.sphere = None;
        m.check()
    }
}
