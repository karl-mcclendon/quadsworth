use super::{oriented, reduce::adjacency};
use crate::{collider::Projector, mesh::Mesh};
use anyhow::Result;
use glam::Vec3;

fn normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a).normalize_or_zero()
}
fn quality([a, b, c]: [Vec3; 3]) -> f32 {
    (b - a).cross(c - a).length() * 12f32.sqrt()
        / (a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a))
}
fn flip(m: &mut Mesh, locked: &[bool], guards: &[crate::crossings::Guard]) -> usize {
    let incident = adjacency(m);
    let mut used = locked.to_vec();
    let mut count = 0;
    for i in 0..m.f.len() {
        let f = m.f[i];
        if f.iter().any(|&v| used[v as usize]) {
            continue;
        }
        for k in 0..3 {
            let [a, b, c] = [f[k], f[(k + 1) % 3], f[(k + 2) % 3]];
            let Some(&j) = incident[a as usize]
                .iter()
                .find(|&&j| j > i && m.f[j].contains(&b))
            else {
                continue;
            };
            let Some(&d) = m.f[j].iter().find(|&&v| v != a && v != b) else {
                continue;
            };
            if used[d as usize] || incident[c as usize].iter().any(|&t| m.f[t].contains(&d)) {
                continue;
            }
            let points = |tri: [u32; 3]| tri.map(|v| m.p[v as usize]);
            let [x, y] = [points(f), points(m.f[j])];
            if normal(x).dot(normal(y)) < 0.996 {
                continue;
            }
            let new = [[c, d, b], [d, c, a]];
            let [u, v] = new.map(points);
            if normal(u).dot(normal(x)) < 0.99
                || normal(v).dot(normal(y)) < 0.99
                || !oriented(x, u)
                || !oriented(y, v)
            {
                continue;
            }
            if guards.iter().any(|g| g.rejects(u) || g.rejects(v)) {
                continue;
            }
            let gain = quality(u).min(quality(v)) - quality(x).min(quality(y));
            let [da, db, dc, dd] = [a, b, c, d].map(|v| incident[v as usize].len() as i32);
            if gain > 0.02 && (da + db >= dc + dd + 2 || gain > 0.16) {
                [m.f[i], m.f[j]] = new;
                for v in [a, b, c, d] {
                    used[v as usize] = true;
                }
                count += 1;
                break;
            }
        }
    }
    count
}

fn relax(
    m: &mut Mesh,
    locked: &[bool],
    surface: &Projector,
    guards: &[crate::crossings::Guard],
) -> Result<usize> {
    let incident = adjacency(m);
    let normals = m.normals();
    let mut count = 0;
    for (i, star) in incident.iter().enumerate() {
        if locked[i] || star.len() < 3 {
            continue;
        }
        let p = m.p[i];
        let n = normals[i];
        let mut radius = f32::INFINITY;
        let mut center = Vec3::ZERO;
        let mut worst = 1f32;
        for &t in star {
            let f = m.f[t];
            let tri = f.map(|v| m.p[v as usize]);
            if normal(tri).dot(n) < 0.96 {
                radius = 0.;
                break;
            }
            worst = worst.min(quality(tri));
            for v in f {
                if v as usize != i {
                    let delta = m.p[v as usize] - p;
                    radius = radius.min(delta.length());
                    center += delta;
                }
            }
        }
        if radius == 0. {
            continue;
        }
        let offset = (center - n * n.dot(center)) * (0.25 / (2 * star.len()) as f32);
        let goal = p + offset.clamp_length_max(radius * 0.18);
        let q = surface.sample(goal.as_dvec3())?.0.as_vec3();
        if p.distance(q) > radius * 0.25 || goal.distance(q) > radius * 0.06 || p == q {
            continue;
        }
        if star.iter().all(|&t| {
            let f = m.f[t];
            let new = f.map(|v| if v as usize == i { q } else { m.p[v as usize] });
            guards.iter().all(|g| !g.rejects(new))
                && quality(new) >= worst
                && oriented(f.map(|v| m.p[v as usize]), new)
        }) {
            m.p[i] = q;
            count += 1;
        }
    }
    Ok(count)
}

#[derive(Default)]
pub(super) struct Check {
    pub transferred: usize,
    pub flips: usize,
    pub moves: usize,
}
pub(super) fn finish(
    name: &str,
    source: &Mesh,
    m: &mut Mesh,
    locked: &[bool],
    guards: &[crate::crossings::Guard],
) -> Result<Check> {
    let mut check = Check::default();
    let original = Projector::new(source, name)?;
    if !locked.is_empty() {
        for _ in 0..2 {
            check.flips += flip(m, locked, guards);
            check.moves += relax(m, locked, &original, guards)?;
        }
    }
    let mut normals = m.normals();
    for (&p, n) in m.p.iter().zip(&mut normals) {
        let (_, guide) = original.sample(p.as_dvec3())?;
        let dot = guide.as_vec3().dot(*n);
        if dot > 0.25 {
            *n = n
                .lerp(guide.as_vec3(), ((dot - 0.25) * 2.).min(1.))
                .normalize();
            check.transferred += 1;
        }
    }
    m.shading = Some((m.geometry_hash(), normals));
    Ok(check)
}
