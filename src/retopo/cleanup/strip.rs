use super::*;
use crate::uv::flow::Grid;

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Strip {
    rows: usize,
    section: Option<Vec<f32>>,
    thickness_mm: Option<f32>,
    offset_mm: Option<f32>,
    span: Option<[usize; 2]>,
    #[serde(default)]
    uniform: bool,
}

struct Rails {
    rows: usize,
    sides: usize,
    inner: Option<usize>,
    reverse: bool,
}
impl Rails {
    fn detect(m: &Mesh) -> Option<Self> {
        let g = Grid::infer(m).ok()?;
        if !g.looped || !g.wrapped {
            return None;
        }
        let n = m.p.len();
        let width = g.sides;
        let reverse = m.f[0][1] != 1;
        let cell = |i: usize, j: usize| {
            let a = i * width + j;
            let b = i * width + (j + 1) % width;
            let c = (b + width) % n;
            let d = (a + width) % n;
            let mut pair = if m.f[2 * a].contains(&(d as u32)) {
                [[a, b, d], [b, c, d]]
            } else {
                [[a, b, c], [a, c, d]]
            }
            .map(|t| t.map(|x| x as u32));
            if reverse {
                for t in &mut pair {
                    t.swap(1, 2)
                }
            }
            pair
        };
        let regular =
            |count: usize| (0..count).all(|x| m.f[2 * x..2 * x + 2] == cell(x / width, x % width));
        if regular(n) {
            return Some(Self {
                rows: g.rows,
                sides: width,
                inner: None,
                reverse,
            });
        }
        if !n.is_multiple_of(2 * width) || g.rows < 4 || !regular(n / 2 - width) {
            return None;
        }
        let outer = n / 2 - width;
        for i in 0..2 * outer {
            let [a, b, c] = m.f[i].map(|v| v + (n / 2) as u32);
            if m.f[i + 2 * outer] != [a, c, b] {
                return None;
            }
        }
        let edge = |v: u32| {
            let row = (v as usize % (n / 2)) / width;
            row == 0 || row == g.rows / 2 - 1
        };
        if !m.f[4 * outer..].iter().flatten().all(|&v| edge(v)) {
            return None;
        }
        Some(Self {
            rows: width,
            sides: g.rows,
            inner: Some(n / 2),
            reverse: !reverse,
        })
    }
    fn idx(&self, i: usize, j: usize) -> usize {
        if let Some(off) = self.inner {
            if j < self.sides / 2 {
                j * self.rows + i
            } else {
                off + (self.sides - 1 - j) * self.rows + i
            }
        } else {
            i * self.sides + j
        }
    }
}

pub(super) fn info(m: &Mesh) -> Value {
    let Some(g) = Rails::detect(m) else {
        return Value::Null;
    };
    let mut sizes = vec![];
    for i in 0..g.rows {
        let a = m.p[g.idx(i, 0)];
        let b = m.p[g.idx(i, g.sides - 1)];
        sizes.push(a.distance(b));
    }
    json!({"rows":g.rows,"section_points":g.sides,"paired_shell":g.inner.is_some(),"closing_edge_mm":[sizes.iter().copied().fold(f32::INFINITY,f32::min),sizes.iter().copied().fold(0.,f32::max)],"stations_mm":(0..g.rows).step_by(g.rows.div_ceil(32)).map(|i|json!({"row":i,"point":m.p[g.idx(i,0)]})).collect::<Vec<_>>()})
}
fn stations(lines: &[Vec<Vec3>], count: usize, uniform: bool) -> Vec<f32> {
    let len = lines.len() - 1;
    if uniform || count >= len {
        return (0..count)
            .map(|i| i as f32 * len as f32 / count as f32)
            .collect();
    }
    let mut keep = vec![0, len];
    let cost = |a: usize, b: usize, i: usize| -> f32 {
        let mut worst = 0f32;
        for k in 0..lines[i].len() {
            let p = lines[a][k];
            let d = lines[b][k] - p;
            let e = lines[i][k] - p;
            worst = worst.max(
                (e - d * (e.dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.)).length_squared(),
            );
        }
        worst
    };
    while keep.len() <= count {
        let mut best = (-1., 0, 0);
        for (index, pair) in keep.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            for i in a + 1..b {
                let err = cost(a, b, i);
                if err > best.0 {
                    best = (err, index + 1, i);
                }
            }
        }
        keep.insert(best.1, best.2);
    }
    keep.pop();
    keep.into_iter().map(|i| i as f32).collect()
}

impl Strip {
    pub(super) fn rebuild(&self, source: &Mesh, target: &Mesh) -> Result<Mesh> {
        let base = if self.span.is_some() { target } else { source };
        let g = Rails::detect(base).context("expected ordered periodic sweep or paired shell")?;
        ensure!(
            target.marks.is_empty() && target.mask.iter().all(|&v| v == 0.),
            "strip would invalidate mask or landmarks"
        );
        let [start, end] = self.span.unwrap_or([0, g.rows]);
        ensure!(
            start < end && end <= g.rows && self.rows > 0 && self.rows <= 16384,
            "invalid row range"
        );
        if self.span.is_some() {
            ensure!(
                g.inner.is_none() && self.section.is_none(),
                "local spans require a periodic target with unchanged section connectivity"
            );
        }
        let section = self.section.clone().unwrap_or_else(|| {
            if g.inner.is_some() {
                let h = g.sides / 2;
                vec![0., (h - 1) as f32, h as f32, (2 * h - 1) as f32]
            } else {
                (0..g.sides).map(|x| x as f32).collect()
            }
        });
        let k = section.len();
        let count = g.rows - (end - start) + self.rows;
        ensure!(
            count >= 3
                && (3..=4096).contains(&k)
                && count * k <= 2_000_000
                && g.rows * k <= 2_000_000
                && section.windows(2).all(|p| p[0] < p[1])
                && section.iter().all(|x| (0.0..g.sides as f32).contains(x)),
            "invalid section, ordering or size"
        );
        ensure!(
            self.uniform
                || self.rows.min(end - start).saturating_mul((end - start) * k) <= 100_000_000,
            "adaptive search too large, specify uniform"
        );
        let row = |i: usize, values: &[Vec3]| -> Vec<Vec3> {
            section
                .iter()
                .map(|&u| {
                    let j = u as usize;
                    values[g.idx(i % g.rows, j)]
                        .lerp(values[g.idx(i % g.rows, (j + 1) % g.sides)], u.fract())
                })
                .collect()
        };
        let lines: Vec<_> = (start..=end).map(|i| row(i, &base.p)).collect();
        let keys = stations(&lines, self.rows, self.uniform);
        let mut positions = vec![];
        let mut colors = vec![];
        for r in (0..start)
            .map(|i| i as f32)
            .chain(keys.into_iter().map(|i| i + start as f32))
            .chain((end..g.rows).map(|i| i as f32))
        {
            let a = r as usize;
            for (values, out) in [(&base.p, &mut positions), (&base.colors, &mut colors)] {
                let l = row(a, values);
                let h = row(a + 1, values);
                out.extend(l.into_iter().zip(h).map(|(p, q)| p.lerp(q, r.fract())));
            }
            if (self.span.is_none() || (a > start || (a == start && r.fract() > 0.)) && a < end)
                && (self.thickness_mm.is_some() || self.offset_mm.is_some())
            {
                ensure!(
                    k.is_multiple_of(2) && self.thickness_mm.is_none_or(|v| v > 0.),
                    "pair the section in reverse order across the wall"
                );
                let offset = positions.len() - k;
                let points = &mut positions[offset..];
                for j in 0..k / 2 {
                    let l = k - 1 - j;
                    let d = points[j] - points[l];
                    let n = d.try_normalize().context("zero wall width")?;
                    points[j] += n * self.offset_mm.unwrap_or(0.);
                    points[l] = points[j] - n * self.thickness_mm.unwrap_or(d.length());
                }
            }
        }
        let mut m =
            crate::surface::finish(positions, k, true, true, false, g.reverse, base.colors[0])?;
        if k.is_multiple_of(2)
            && (g.inner.is_some()
                || self.thickness_mm.is_some()
                || self.span.is_some()
                    && base
                        .f
                        .get(k)
                        .is_some_and(|t| t.contains(&((k + k / 2) as u32))))
        {
            for i in 0..count {
                for j in k / 2..k - 1 {
                    let a = i * k + j;
                    let d = (a + k) % m.p.len();
                    let mut pair = [[a, a + 1, d], [a + 1, d + 1, d]].map(|t| t.map(|v| v as u32));
                    if g.reverse {
                        for t in &mut pair {
                            t.swap(1, 2);
                        }
                    }
                    m.f[2 * a..2 * a + 2].copy_from_slice(&pair);
                }
            }
        }
        m.colors = colors;
        m.finish = target.finish.clone();
        Ok(m)
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fit {
    supports: Vec<String>,
    gap_mm: f64,
    max_move_mm: f64,
}
impl Fit {
    pub(super) fn apply(&self, m: &mut Mesh, parts: &Objects, name: &str) -> Result<()> {
        let g = Rails::detect(m).context("fit needs a periodic strip")?;
        let k = g.sides;
        ensure!(
            g.inner.is_none()
                && k.is_multiple_of(2)
                && self.gap_mm >= 0.
                && self.max_move_mm > self.gap_mm
                && m.marks.is_empty()
                && m.mask.iter().all(|x| *x == 0.),
            "fit requires unprotected paired walls and move limit above gap"
        );
        let mut support = Mesh::default();
        for n in scene::selection(parts, &self.supports)? {
            ensure!(n != name, "cannot use self as a support");
            support.append(&parts[n]);
        }
        let proj = Projector::new(&support, "fit")?;
        let partner = |i: usize| i / k * k + k - 1 - i % k;
        let before = m.p.clone();
        let axis: Vec<_> = (0..m.p.len())
            .map(|i| (m.p[partner(i)] - m.p[i]).as_dvec3().normalize_or_zero())
            .collect();
        let correction = |p: glam::DVec3, n: glam::DVec3| {
            let reach = self.max_move_mm;
            let q = proj.ray(p + n * reach, -n)?;
            let step = (q - p).dot(n) + self.gap_mm;
            (step.abs() <= reach).then_some(step)
        };
        let mut shifts = vec![0.; m.p.len()];
        let mut hits = 0;
        for i in 0..m.p.len() {
            if i % k >= k / 2
                && let Some(d) = correction(m.p[i].as_dvec3(), axis[i])
            {
                shifts[i] = d;
                hits += 1;
            }
        }
        ensure!(hits > 0, "no support in range");
        for _ in 0..4 {
            for &t in &m.f {
                let ids = t.map(|i| i as usize);
                if ids.iter().any(|i| i % k < k / 2) {
                    continue;
                }
                for a in 0..=6 {
                    for b in 0..=6 - a {
                        let w = [a, b, 6 - a - b].map(|x| x as f64 / 6.);
                        let mut point = glam::DVec3::ZERO;
                        let mut normal = glam::DVec3::ZERO;
                        for (i, s) in ids.into_iter().zip(w) {
                            point += (before[i].as_dvec3() + axis[i] * shifts[i]) * s;
                            normal += axis[i] * s;
                        }
                        if let Some(step) = correction(point, normal.normalize_or_zero())
                            && step > 0.0001
                        {
                            let delta = step
                                / (w.iter().map(|v| v * v).sum::<f64>() * normal.length().max(0.5));
                            for (i, s) in ids.into_iter().zip(w) {
                                shifts[i] = (shifts[i] + s * delta).min(self.max_move_mm);
                            }
                        }
                    }
                }
            }
        }
        for i in 0..m.p.len() {
            if i % k >= k / 2 {
                let movement = (axis[i] * shifts[i]).as_vec3();
                m.p[i] += movement;
                m.p[partner(i)] += movement;
            }
        }
        for &f in &m.f {
            ensure!(
                oriented(f.map(|i| before[i as usize]), f.map(|i| m.p[i as usize])),
                "support fit folds a triangle"
            );
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{covering, normals::Finish};
    fn sleeve() -> Mesh {
        let points: Vec<_> = (0..4)
            .flat_map(|i| {
                (0..16).map(move |j| {
                    let (s, c) = (j as f32 * std::f32::consts::TAU / 16.).sin_cos();
                    Vec3::new(6. * c, 6. * s, 2. * i as f32)
                })
            })
            .collect();
        let back = points
            .iter()
            .map(|p| *p * Vec3::new(0.8, 0.8, 1.))
            .collect();
        covering::thicken(
            crate::surface::finish(points, 16, true, false, false, false, Vec3::X).unwrap(),
            back,
        )
        .unwrap()
    }
    #[test]
    fn fit_keeps_thickness_on_a_curved_support() {
        let src = sleeve();
        let op: Strip =
            serde_json::from_value(json!({"rows":16,"thickness_mm":1.,"offset_mm":1.})).unwrap();
        let mut m = op.rebuild(&src, &src).unwrap();
        let mut core = src.clone();
        for p in &mut core.p {
            *p = *p * Vec3::new(0.75, 0.75, 1.5) - Vec3::Z;
        }
        let fit = Fit {
            supports: vec!["core".into()],
            gap_mm: 0.2,
            max_move_mm: 3.,
        };
        fit.apply(&mut m, &BTreeMap::from([("core".into(), core)]), "tube")
            .unwrap();
        for row in m.p.as_chunks::<4>().0 {
            assert!((row[0].distance(row[3]) - 1.).abs() < 0.001);
            assert!((row[3].truncate().length() - 4.7).abs() < 0.02);
        }
    }
    #[test]
    fn preserve_bore_and_rebuild_local_span() {
        let src = sleeve();
        let op: Strip =
            serde_json::from_value(json!({"rows":12,"uniform":true,"thickness_mm":1.})).unwrap();
        let mut game = op.rebuild(&src, &src).unwrap();
        assert_eq!(game.f.len(), 96);
        let before = inspect("tube", &game).unwrap();
        assert_eq!(before["euler"], 0);
        assert_eq!(before["boundary_edges"], 0);
        for row in game.p.as_chunks::<4>().0 {
            assert!((row[0].distance(row[3]) - 1.).abs() < 0.001);
        }
        game.finish = Some(Finish {
            crease_deg: 55.,
            area_weight: 0.5,
            center_mm: None,
            radius_mm: None,
        });
        let render = game.render_split();
        assert_eq!(render.p.len(), 96);
        assert_eq!(game.p.len(), 48);
        assert_eq!(inspect("tube", &game).unwrap()["inward_corners"], 0);
        audit(&BTreeMap::from([("tube".into(), game.clone())])).unwrap();
        let local: Strip = serde_json::from_value(json!({"rows":5,"span":[2,5]})).unwrap();
        let edited = local.rebuild(&src, &game).unwrap();
        assert_eq!(edited.f.len(), 112);
        assert_eq!(edited.p[..12], game.p[..12]);
        assert_eq!(edited.p[28..], game.p[20..]);
        let undo: Strip = serde_json::from_value(json!({"rows":3,"span":[2,7]})).unwrap();
        assert_eq!(undo.rebuild(&src, &edited).unwrap().f, game.f);
        game.mask[0] = 1.;
        assert!(local.rebuild(&src, &game).is_err());
    }
}
