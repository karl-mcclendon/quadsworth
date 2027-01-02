use super::*;

type Path = Vec<(f64, DVec3)>;
type Network<'a> = BTreeMap<&'a str, Path>;

fn polyline(points: &[[f64; 3]]) -> Result<Path> {
    ensure!(points.len() >= 2, "curve requires at least two stations");
    let mut path = vec![(0., DVec3::from(points[0]))];
    for &p in &points[1..] {
        let &(s, prev) = path.last().unwrap();
        let next = DVec3::from(p);
        let end = s + next.distance(prev);
        ensure!(
            end.is_finite() && end > s,
            "zero or invalid curve interval at {prev}"
        );
        path.push((end, next));
    }
    Ok(path)
}

fn resample(path: &Path, stations: &[f64]) -> Path {
    let length = path.last().unwrap().0;
    let mut i = 1;
    stations
        .iter()
        .map(|&t| {
            let s = t * length;
            while i + 1 < path.len() && path[i].0 < s {
                i += 1
            }
            let (a, p) = path[i - 1];
            let (b, q) = path[i];
            (t, p.lerp(q, ((s - a) / (b - a)).clamp(0., 1.)))
        })
        .collect()
}

pub(super) fn network(op: &Stitch) -> Result<Network<'_>> {
    let mut adjacent = BTreeMap::<&str, Vec<&str>>::new();
    for panel in &op.patches {
        if let Some(sides) = &panel.sides {
            for pair in sides.as_chunks::<2>().0 {
                for (a, b) in [(0, 1), (1, 0)] {
                    ensure!(
                        op.curves.contains_key(&pair[a]),
                        "patch {} missing curve {}",
                        panel.name,
                        pair[a]
                    );
                    adjacent.entry(&pair[a]).or_default().push(&pair[b]);
                }
            }
        }
    }
    ensure!(adjacent.len() == op.curves.len(), "unused boundary curve");
    if adjacent.is_empty() {
        ensure!(op.edge_mm.is_none(), "edge_mm requires curves");
        return Ok(Network::new());
    }
    let edge = op.edge_mm.context("curves require edge_mm")?;
    ensure!(
        edge.is_finite() && edge > op.weld_mm,
        "expected edge_mm>weld_mm"
    );
    let mut room = op.vertex_budget * 2;
    let mut result = Network::new();
    while let Some((&start, _)) = adjacent.first_key_value() {
        let mut pending = vec![start];
        let mut paths = Vec::new();
        let mut knots = vec![0., 1.];
        let mut longest = 0f64;
        while let Some(key) = pending.pop() {
            if let Some(others) = adjacent.remove(key) {
                pending.extend(others);
                let p = &op.curves[key];
                ensure!(
                    !key.is_empty() && p.len() <= room && knots.len() <= 4 * op.vertex_budget,
                    "invalid curve name or curve budget exceeded"
                );
                let path = polyline(p).with_context(|| format!("curve {key}"))?;
                let length = path.last().unwrap().0;
                longest = longest.max(length);
                for &(at, _) in &path[1..path.len() - 1] {
                    let t = at / length;
                    knots.extend([t, 1. - t]);
                }
                paths.push((key, path));
            }
        }
        knots.sort_unstable_by(f64::total_cmp);
        knots.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
        let mut stations = vec![0.];
        for ab in knots.windows(2) {
            let n = (((ab[1] - ab[0]) * longest / edge) - 1e-10).ceil().max(1.) as usize;
            ensure!(
                stations.len().saturating_add(n) <= room / paths.len(),
                "curve vertex budget exceeded"
            );
            stations.extend((1..=n).map(|i| ab[0] + (ab[1] - ab[0]) * (i as f64 / n as f64)));
        }
        room -= stations.len() * paths.len();
        for (key, path) in paths {
            result.insert(key, resample(&path, &stations));
        }
    }
    Ok(result)
}

pub(super) fn fill(
    b: &mut Builder,
    op: &Stitch,
    panel: &Panel,
    paths: &Network<'_>,
    sides: &[String; 4],
) -> Result<()> {
    let [top, bottom, left, right] = sides.each_ref().map(|s| &paths[s.as_str()]);
    let (w, h) = (top.len(), left.len());
    let at =
        |points: &Path, i: usize, flip: bool| points[if flip { points.len() - i - 1 } else { i }].1;
    let mut orientation = None;
    for bits in 0..16 {
        let [t, d, l, r] = [1, 2, 4, 8].map(|bit| bits & bit != 0);
        let corners = [
            (at(top, 0, t), at(left, 0, l)),
            (at(top, w - 1, t), at(right, 0, r)),
            (at(bottom, 0, d), at(left, h - 1, l)),
            (at(bottom, w - 1, d), at(right, h - 1, r)),
        ];
        if corners.iter().all(|(a, b)| a.distance(*b) <= op.weld_mm) {
            ensure!(orientation.is_none(), "ambiguous boundary directions");
            orientation = Some([t, d, l, r]);
        }
    }
    let [t, d, l, r] = orientation.context("boundary curves do not meet at all four corners")?;
    b.grid(op, panel, [w, h], |i, j| {
        let (u, v) = (top[i].0, left[j].0);
        let row = |k| at(top, k, t).lerp(at(bottom, k, d), v);
        let edge = at(left, j, l).lerp(at(right, j, r), u);
        let point = if j == 0 || j == h - 1 {
            row(i)
        } else if i == 0 || i == w - 1 {
            edge
        } else {
            row(i) + edge - row(0).lerp(row(w - 1), u)
        };
        let boundary = i == 0 || j == 0 || i == w - 1 || j == h - 1;
        Node::Sample {
            point: point.to_array(),
            color: None,
            weight: Some(if boundary { 0. } else { 1. }),
        }
    })
}
