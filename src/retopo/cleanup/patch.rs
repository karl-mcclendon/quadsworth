use super::*;

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    region: Region,
    #[schemars(with = "[f32; 3]")]
    corner_mm: Vec3,
    columns: usize,
    max_snap_mm: f32,
}
fn edge(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}
fn perimeter(m: &Mesh, region: &Region) -> Result<(BTreeSet<usize>, Vec<u32>)> {
    let center = region.center_mm;
    let mut by_edge = BTreeMap::<_, Vec<_>>::new();
    let mut distances = vec![];
    for (i, &t) in m.f.iter().enumerate() {
        let [a, b, c] = t.map(|v| m.p[v as usize]);
        let d = center.distance((a + b + c) / 3.);
        if d > region.radius_mm {
            continue;
        }
        distances.push((i, d));
        for k in 0..3 {
            by_edge
                .entry(edge(t[k], t[(k + 1) % 3]))
                .or_default()
                .push(i);
        }
    }
    let seed = distances
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .context("empty patch region")?
        .0;
    let mut pending = vec![seed];
    let mut faces = BTreeSet::new();
    let mut next = BTreeMap::new();
    let mut vertices = BTreeSet::new();
    while let Some(i) = pending.pop() {
        if !faces.insert(i) {
            continue;
        }
        let t = m.f[i];
        vertices.extend(t);
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            match by_edge[&edge(a, b)].as_slice() {
                [_] => ensure!(next.insert(a, b).is_none(), "branched patch border"),
                &[l, r] => pending.push(if l == i { r } else { l }),
                _ => anyhow::bail!("nonmanifold patch"),
            }
        }
    }
    let mut chain = vec![];
    let start = *next.keys().next().context("patch has no boundary")?;
    let mut at = start;
    loop {
        chain.push(at);
        at = next.remove(&at).context("open patch boundary")?;
        if at == start {
            break;
        }
    }
    ensure!(
        next.is_empty() && 2 * vertices.len() == faces.len() + chain.len() + 2,
        "expected a single disk"
    );
    Ok((faces, chain))
}

impl Patch {
    pub(super) fn rebuild(&self, m: &Mesh, surface: &Projector) -> Result<Mesh> {
        ensure!(
            self.max_snap_mm > 0. && self.region.radius_mm > 0.,
            "positive projection limit and radius required"
        );
        let (faces, mut ring) = perimeter(m, &self.region)?;
        let n = ring.len();
        let w = self.columns;
        ensure!(
            n.is_multiple_of(2) && w > 0 && w < n / 2,
            "patch has {n} boundary edges, need an even count and 0 < columns < half the count"
        );
        let h = n / 2 - w;
        ensure!(w * h <= 1_000_000, "patch too large");
        let first = (0..n)
            .min_by(|&a, &b| {
                let key = |i: usize| self.corner_mm.distance_squared(m.p[ring[i] as usize]);
                key(a).total_cmp(&key(b))
            })
            .unwrap();
        ring.rotate_left(first);
        let mut out = m.clone();
        let mut keep = BTreeSet::from_iter(ring.iter().copied());
        let mut remove = BTreeSet::new();
        out.f.clear();
        for (i, &t) in m.f.iter().enumerate() {
            if faces.contains(&i) {
                remove.extend(t);
            } else {
                out.f.push(t);
                keep.extend(t);
            }
        }
        let deleted: BTreeSet<_> = remove.difference(&keep).copied().collect();
        ensure!(
            deleted
                .iter()
                .all(|&i| m.mask[i as usize] == 0. && !m.marks.values().any(|&v| v == i)),
            "patch removes protected vertices"
        );
        let mut grid = vec![0; (w + 1) * (h + 1)];
        let index = |i: usize, j: usize| j * (w + 1) + i;
        for i in 0..=w {
            grid[index(i, 0)] = ring[i];
            grid[index(i, h)] = ring[w + h + w - i];
        }
        for j in 0..=h {
            grid[index(0, j)] = ring[(n - j) % n];
            grid[index(w, j)] = ring[w + j];
        }
        let normal = faces
            .iter()
            .map(|&f| {
                let [a, b, c] = m.f[f].map(|v| m.p[v as usize]);
                (b - a).cross(c - a)
            })
            .sum::<Vec3>()
            .try_normalize()
            .context("ambiguous patch orientation")?;
        for i in 1..w {
            for j in 1..h {
                let u = i as f32 / w as f32;
                let v = j as f32 / h as f32;
                let coons = |points: &[Vec3]| {
                    let p = |x, y| points[grid[index(x, y)] as usize];
                    let along = |y| p(0, y).lerp(p(w, y), u);
                    along(j) + p(i, 0).lerp(p(i, h), v) - along(0).lerp(along(h), v)
                };
                let point = coons(&m.p);
                let color = coons(&m.colors).clamp(Vec3::ZERO, Vec3::ONE);
                let hit = surface
                    .aligned(point.as_dvec3(), normal.as_dvec3(), self.max_snap_mm as f64)
                    .context("no oriented patch projection within tolerance")?;
                grid[index(i, j)] = out.p.len() as u32;
                out.p.push(hit.point.as_vec3());
                out.colors.push(color);
                out.mask.push(0.);
            }
        }
        for j in 0..h {
            for i in 0..w {
                let [a, b, c, d] = [
                    index(i, j),
                    index(i + 1, j),
                    index(i + 1, j + 1),
                    index(i, j + 1),
                ]
                .map(|id| grid[id]);
                let quality = |pair: [[u32; 3]; 2]| {
                    pair.map(|t| {
                        let [x, y, z] = t.map(|id| out.p[id as usize]);
                        (y - x).cross(z - x).dot(normal)
                    })
                    .into_iter()
                    .fold(f32::INFINITY, f32::min)
                };
                let choices = [[[a, b, c], [a, c, d]], [[a, b, d], [b, c, d]]];
                let pair = if quality(choices[0]) >= quality(choices[1]) {
                    choices[0]
                } else {
                    choices[1]
                };
                ensure!(
                    quality(pair) > 1e-10,
                    "folded patch, adjust corner, width or selection"
                );
                out.f.extend(pair);
            }
        }
        let mut ids = vec![0; out.p.len()];
        let mut len = 0;
        for (i, id) in ids.iter_mut().enumerate() {
            if !deleted.contains(&(i as u32)) {
                *id = len as u32;
                out.p[len] = out.p[i];
                out.colors[len] = out.colors[i];
                out.mask[len] = out.mask[i];
                len += 1;
            }
        }
        out.p.truncate(len);
        out.colors.truncate(len);
        out.mask.truncate(len);
        for v in out.f.iter_mut().flatten().chain(out.marks.values_mut()) {
            *v = ids[*v as usize];
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn patch_retains_border_and_protects_marks() {
        let mut src = crate::surface::finish(
            (0..9)
                .map(|i| Vec3::new((i % 3) as f32, (i / 3) as f32, 0.))
                .collect(),
            3,
            false,
            false,
            false,
            false,
            Vec3::Y,
        )
        .unwrap();
        let projector = Projector::new(&src, "plane").unwrap();
        let p:Patch=serde_json::from_value(json!({"region":{"center_mm":[1,1,0],"radius_mm":2},"corner_mm":[0,0,0],"columns":2,"max_snap_mm":1})).unwrap();
        src.p[4].z = 0.2;
        src.marks.insert("rim".into(), 8);
        let m = p.rebuild(&src, &projector).unwrap();
        assert_eq!(m.p.len(), 9);
        assert_eq!(m.f.len(), 8);
        assert_eq!(m.p[m.marks["rim"] as usize], src.p[8]);
        assert!(m.p.iter().all(|p| p.z.abs() < 1e-5));
        src.mask[4] = 1.;
        assert!(p.rebuild(&src, &projector).is_err());
    }
}
