use crate::scene::Objects;
use anyhow::{Result, ensure};
use glam::Vec3;
use serde_json::{Value, json};

pub fn project(parts: &Objects, points: &[Vec3], along: Vec3) -> Result<Value> {
    let best = hits(parts.iter(), points, along)?;
    let n = along.normalize();
    Ok(Value::Array(
        best.into_iter()
            .enumerate()
            .map(|(i, hit)| match hit {
                None => Value::Null,
                Some((offset, name)) => {
                    json!({"object":name,"point":points[i]+n*offset,"offset_mm":offset})
                }
            })
            .collect(),
    ))
}

pub fn hits<'a>(
    parts: impl Iterator<Item = (&'a String, &'a crate::mesh::Mesh)>,
    points: &[Vec3],
    along: Vec3,
) -> Result<Vec<Option<(f32, &'a String)>>> {
    let mut best = vec![None; points.len()];
    visit_hits(parts, points, along, |i, name, _, _, offset, _| {
        if best[i].is_none_or(|(prev, _)| offset > prev) {
            best[i] = Some((offset, name))
        }
    })?;
    Ok(best)
}

pub fn visit_hits<'a>(
    parts: impl Iterator<Item = (&'a String, &'a crate::mesh::Mesh)>,
    points: &[Vec3],
    along: Vec3,
    mut emit: impl FnMut(usize, &'a String, usize, [f32; 3], f32, bool),
) -> Result<()> {
    let n = along.normalize_or_zero();
    ensure!(
        n.is_normalized() && !points.is_empty() && points.iter().all(|p| p.is_finite()),
        "supply a nonzero direction and finite query points"
    );
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let local = |p: Vec3| Vec3::new(p.dot(u), p.dot(v), p.dot(n));
    let mut queries: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, local(*p)))
        .collect();
    queries.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));
    for (name, m) in parts {
        let projected: Vec<_> = m.p.iter().copied().map(local).collect();
        for (triangle, f) in m.f.iter().enumerate() {
            let [a, b, c] = f.map(|i| projected[i as usize]);
            let min = a.min(b).min(c);
            let max = a.max(b).max(c);
            let first = queries.partition_point(|(_, p)| p.x < min.x);
            let ab = (b - a).truncate();
            let ac = (c - a).truncate();
            let det = ab.perp_dot(ac);
            if det.abs() < 1e-12 {
                continue;
            }
            for &(i, p) in &queries[first..] {
                if p.x > max.x {
                    break;
                }
                if p.y < min.y || p.y > max.y {
                    continue;
                }
                let d = (p - a).truncate();
                let y = d.perp_dot(ac) / det;
                let z = ab.perp_dot(d) / det;
                if y.min(z).min(1. - y - z) < -1e-5 {
                    continue;
                }
                let depth = a.z + y * (b.z - a.z) + z * (c.z - a.z);
                let offset = depth - p.z;
                emit(i, name, triangle, [1. - y - z, y, z], offset, det > 0.);
            }
        }
    }
    Ok(())
}

pub fn audit(parts: &Objects) -> Value {
    let mut issues = serde_json::Map::new();
    let mut totals = [0usize; 5];
    for (name, m) in parts {
        let mut volume = 0.;
        let mut edges = Vec::with_capacity(m.f.len() * 3);
        let mut collapsed = 0;
        let origin = m.p[0].as_dvec3();
        for &f in &m.f {
            let [a, b, c] = f.map(|i| m.p[i as usize].as_dvec3() - origin);
            let cross = (b - a).cross(c - a);
            if cross.length_squared() <= 1e-22 {
                collapsed += 1;
            }
            volume += a.dot(cross);
            let [x, y, z] = f;
            for (i, j) in [(x, y), (y, z), (z, x)] {
                edges.push((i.min(j), i.max(j), i < j));
            }
        }
        edges.sort_unstable();
        let mut boundary = 0;
        let mut nonmanifold = 0;
        let mut inconsistent = 0;
        for group in edges.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
            match group.len() {
                1 => boundary += 1,
                2 => inconsistent += usize::from(group[0].2 == group[1].2),
                _ => nonmanifold += 1,
            }
        }
        let inverted = boundary == 0 && inconsistent == 0 && nonmanifold == 0 && volume < 0.;
        let counts = [
            collapsed,
            boundary,
            nonmanifold,
            inconsistent,
            usize::from(inverted),
        ];
        for (total, count) in totals.iter_mut().zip(counts) {
            *total += count;
        }
        if counts.iter().any(|&n| n > 0) {
            issues.insert(name.clone(),json!({"degenerate_faces":collapsed,"boundary_edges":boundary,"nonmanifold_edges":nonmanifold,"inconsistent_edges":inconsistent,"inverted":inverted}));
        }
    }
    json!({"checked":parts.len(),"degenerate_faces":totals[0],"boundary_edges":totals[1],"nonmanifold_edges":totals[2],"inconsistent_edges":totals[3],"inverted_objects":totals[4],"findings":issues})
}
