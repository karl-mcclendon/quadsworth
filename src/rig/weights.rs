use super::*;
use crate::mesh::Mesh;
use std::collections::BTreeSet;
type Ids = BTreeMap<String, usize>;

pub(super) fn normalize(mut row: Row) -> Result<Row> {
    row.retain(|&(_, w)| w > 0.);
    row.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    row.truncate(4);
    let sum = row.iter().map(|r| r.1).sum::<f32>();
    ensure!(sum.is_finite() && sum > 0., "invalid influence sum");
    for (_, w) in &mut row {
        *w /= sum;
    }
    Ok(row)
}
pub(super) fn parse(weights: &Weights, ids: &Ids) -> Result<Row> {
    ensure!(
        weights.len() <= 4
            && weights.values().all(|w| w.is_finite() && *w >= 0.)
            && (weights.values().sum::<f32>() - 1.).abs() < 1e-4,
        "expected up to four nonnegative weights summing to one"
    );
    let mut row = Vec::new();
    for (name, w) in weights {
        row.push((
            *ids.get(name)
                .with_context(|| format!("unknown influence {name}"))?,
            *w,
        ));
    }
    normalize(row)
}
fn auto(m: &Mesh, segments: &[(usize, Vec3, Vec3)], radius: f32, steps: u16) -> Result<Vec<Row>> {
    ensure!(
        radius.is_finite() && radius > 0. && !segments.is_empty(),
        "expected nonempty segments and positive radius_mm"
    );
    let mut links = vec![BTreeSet::new(); m.p.len()];
    for f in &m.f {
        for k in 0..3 {
            let (a, b) = (f[k] as usize, f[(k + 1) % 3] as usize);
            links[a].insert(b);
            links[b].insert(a);
        }
    }
    let mut rows = Vec::new();
    for &p in &m.p {
        let mut distances = BTreeMap::<usize, f32>::new();
        for &(id, start, end) in segments {
            let d = end - start;
            let t = ((p - start).dot(d) / d.length_squared()).clamp(0., 1.);
            let dist = p.distance_squared(start + t * d);
            let best = distances.entry(id).or_insert(dist);
            *best = best.min(dist);
        }
        let closest = distances.values().copied().fold(f32::INFINITY, f32::min);
        rows.push(normalize(
            distances
                .into_iter()
                .map(|(i, d)| (i, (-(d - closest) / (2. * radius * radius)).exp()))
                .collect(),
        )?);
    }
    for _ in 0..steps {
        let mut next = Vec::with_capacity(rows.len());
        for (v, neighbors) in links.iter().enumerate() {
            let mut mix = BTreeMap::<usize, f32>::new();
            for &u in neighbors {
                for &(i, w) in &rows[u] {
                    *mix.entry(i).or_default() += w / neighbors.len() as f32;
                }
            }
            for &(i, w) in &rows[v] {
                *mix.entry(i).or_default() += w;
            }
            next.push(normalize(mix.into_iter().collect())?);
        }
        rows = next;
    }
    Ok(rows)
}

pub(super) fn bind(
    recipe: &Recipe,
    parts: &Objects,
    ids: &Ids,
    transfers: &mut BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Vec<Row>>> {
    let mut fields = BTreeMap::new();
    let mut locked = BTreeSet::new();
    for b in &recipe.bindings {
        let patterns = match b {
            Binding::Rigid { objects, .. }
            | Binding::Field { objects, .. }
            | Binding::Auto { objects, .. } => objects,
            Binding::Transfer { .. } => continue,
        };
        let names = scene::selection(parts, patterns)?;
        ensure!(
            !matches!(b, Binding::Field { .. }) || names.len() == 1,
            "explicit weights require a single mesh"
        );
        for name in names {
            let m = &parts[name];
            ensure!(!fields.contains_key(name), "duplicate binding for {name}");
            let rows = match b {
                Binding::Transfer { .. } => unreachable!(),
                Binding::Rigid { rigid, .. } => {
                    locked.insert(name);
                    let joint = *ids
                        .get(rigid)
                        .with_context(|| format!("unknown joint {rigid}"))?;
                    vec![vec![(joint, 1.)]; m.p.len()]
                }
                Binding::Field { weights, .. } => {
                    ensure!(
                        weights.len() == m.p.len(),
                        "expected {} rows on {name}, got {}",
                        m.p.len(),
                        weights.len()
                    );
                    weights
                        .iter()
                        .enumerate()
                        .map(|(v, w)| parse(w, ids).with_context(|| format!("{name} vertex {v}")))
                        .collect::<Result<Vec<_>>>()?
                }
                Binding::Auto {
                    segments,
                    radius_mm,
                    iterations,
                    ..
                } => {
                    let mut bones = Vec::new();
                    for [start, end] in segments {
                        let i = *ids
                            .get(start)
                            .with_context(|| format!("unknown joint {start}"))?;
                        let k = *ids
                            .get(end)
                            .with_context(|| format!("unknown joint {end}"))?;
                        let a = Vec3::from(recipe.joints[i].position_mm);
                        let b = Vec3::from(recipe.joints[k].position_mm);
                        ensure!(
                            a.distance_squared(b) > 1e-12,
                            "degenerate segment {start} to {end}"
                        );
                        bones.push((i, a, b));
                    }
                    auto(m, &bones, *radius_mm, *iterations)?
                }
            };
            fields.insert(name.to_owned(), rows);
        }
    }
    let mut done = vec![false; recipe.corrections.len()];
    for b in recipe
        .bindings
        .iter()
        .filter(|b| matches!(b, Binding::Transfer { .. }))
        .map(Some)
        .chain([None])
    {
        for (i, edit) in recipe.corrections.iter().enumerate() {
            if done[i] {
                continue;
            }
            let area = edit.selection.area(parts)?;
            if !fields.contains_key(&area.object) {
                continue;
            }
            done[i] = true;
            ensure!(
                !locked.contains(area.object.as_str()),
                "correction on rigid part {}",
                area.object
            );
            ensure!(
                (0.0..=1.).contains(&edit.strength),
                "invalid correction strength"
            );
            let target = parse(&edit.target, ids)?;
            let rows = fields
                .get_mut(&area.object)
                .context("unknown correction object")?;
            for (row, w) in rows.iter_mut().zip(area.weights(parts, &[])?) {
                let t = w * edit.strength;
                if t == 0. {
                    continue;
                }
                let mut mix: BTreeMap<_, _> = row.iter().map(|&(i, v)| (i, v * (1. - t))).collect();
                for &(i, v) in &target {
                    *mix.entry(i).or_default() += v * t;
                }
                *row = normalize(mix.into_iter().collect())?;
            }
        }
        if let Some(Binding::Transfer { objects, transfer }) = b {
            for name in scene::selection(parts, objects)? {
                ensure!(!fields.contains_key(name), "duplicate binding for {name}");
                let (rows, stats) = transfer
                    .bind(parts, &fields, ids, &parts[name])
                    .with_context(|| format!("transfer on {name}"))?;
                transfers.insert(name.to_owned(), stats);
                fields.insert(name.to_owned(), rows);
            }
        }
    }
    for name in parts.keys() {
        ensure!(fields.contains_key(name), "unbound object {name}")
    }
    Ok(fields)
}
