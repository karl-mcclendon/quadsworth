use crate::{
    curves::Path,
    mesh::Deformation,
    probe,
    regions::{self, Anchor},
    scene::Objects,
    selection::Selection,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Surface {
    object: String,
    #[serde(default)]
    layer: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<Selection>,
}
#[derive(Clone, Copy)]
struct Hit {
    triangle: usize,
    bary: [f32; 3],
    height: f32,
    positive: bool,
    ids: [u32; 3],
}
impl Hit {
    fn selection(&self, parts: &Objects, name: &str, radius: f32) -> Result<Value> {
        let mesh = &parts[name];
        let anchor = Anchor::Triangle {
            triangle: self.triangle,
            barycentric: self.bary,
        };
        let region = regions::finding(mesh, name, anchor, radius)?;
        Ok(json!({"connected":region}))
    }
}
impl Surface {
    fn sample(
        &self,
        parts: &Objects,
        p: &[Vec3],
        n: Vec3,
    ) -> Result<Vec<Result<Hit, &'static str>>> {
        let (name, m) = parts
            .get_key_value(&self.object)
            .context("missing curve surface")?;
        let area = self.selection.as_ref().map(|s| s.area(parts)).transpose()?;
        ensure!(
            area.as_ref().is_none_or(|a| a.object == *name),
            "curve selection object mismatch"
        );
        let mut rows = vec![vec![]; p.len()];
        probe::visit_hits(
            std::iter::once((name, m)),
            p,
            n,
            |i, _, triangle, bary, height, positive| {
                if let Some(a) = &area
                    && !m.f[triangle]
                        .iter()
                        .all(|&i| a.weight(i as usize, m.p[i as usize]) > 0.)
                {
                    return;
                }
                let bary = bary.map(|v| v.max(0.));
                let total = bary.iter().sum::<f32>();
                rows[i].push(Hit {
                    triangle,
                    bary: bary.map(|v| v / total),
                    height,
                    positive,
                    ids: m.f[triangle],
                });
            },
        )?;
        Ok(rows
            .into_iter()
            .map(|mut row| {
                row.sort_by(|a, b| b.height.total_cmp(&a.height));
                let mut hits: Vec<Hit> = vec![];
                for h in row {
                    if let Some(last) = hits.last()
                        && (last.height - h.height).abs() <= 1e-5
                    {
                        if last.positive != h.positive
                            || !h.ids.iter().any(|x| last.ids.contains(x))
                        {
                            return Err("ambiguous");
                        }
                        continue;
                    }
                    hits.push(h);
                }
                hits.get(self.layer).copied().ok_or("missing")
            })
            .collect())
    }
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Quantity {
    HeightMm,
    Slope,
    EndSlope,
    SignedCurvaturePerMm,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Limit {
    Constant(f64),
    Samples(Vec<f64>),
}
impl Limit {
    fn at(&self, i: usize, count: usize) -> Result<f64> {
        match self {
            Self::Constant(x) => Ok(*x),
            Self::Samples(x) => {
                ensure!(x.len() == count, "expected {count} limits, got {}", x.len());
                Ok(x[i])
            }
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Constraint {
    path: Path,
    surface: Surface,
    against: Option<Surface>,
    direction: [f32; 3],
    quantity: Quantity,
    min: Option<Limit>,
    max: Option<Limit>,
}
struct Station {
    height: f64,
    hit: Hit,
    against: Option<Hit>,
}
struct Row {
    indices: [usize; 3],
    lo: f64,
    hi: f64,
}
struct Profile {
    stations: Vec<Station>,
    step: f64,
    rows: Vec<Row>,
    quantity: Quantity,
    closed: bool,
}
impl Constraint {
    fn axis(&self) -> Result<Vec3> {
        Vec3::from(self.direction)
            .try_normalize()
            .context("invalid projection direction")
    }
    fn profile(&self, parts: &Objects) -> Result<Result<Profile, Value>> {
        let axis = self.axis()?;
        let (points, step) = self.path.stations()?;
        let n = points.len();
        ensure!(
            self.min.is_some() || self.max.is_some(),
            "curve needs at least one bound"
        );
        let closed = self.path.closed;
        let mut indices = vec![];
        match self.quantity {
            Quantity::HeightMm => indices.extend((0..n).map(|i| [i, i, i])),
            Quantity::Slope => {
                indices.extend((0..n - usize::from(!closed)).map(|i| [i, (i + 1) % n, i]))
            }
            Quantity::EndSlope => {
                ensure!(!closed, "closed curve has no end");
                indices.push([n - 2, n - 1, n - 1])
            }
            Quantity::SignedCurvaturePerMm => {
                ensure!(n >= 3, "curvature needs three stations");
                let skip = usize::from(!closed);
                indices.extend((skip..n - skip).map(|i| [(i + n - 1) % n, i, (i + 1) % n]))
            }
        }
        let mut rows = vec![];
        for (i, &ids) in indices.iter().enumerate() {
            let limit = |v: &Option<Limit>, default| {
                v.as_ref().map_or(Ok(default), |l| l.at(i, indices.len()))
            };
            let lo = limit(&self.min, f64::NEG_INFINITY)?;
            let hi = limit(&self.max, f64::INFINITY)?;
            ensure!(lo <= hi, "inverted curve bounds at {i}");
            rows.push(Row {
                indices: ids,
                lo,
                hi,
            })
        }
        let hits = self.surface.sample(parts, &points, axis)?;
        let against = self
            .against
            .as_ref()
            .map(|s| s.sample(parts, &points, axis))
            .transpose()?;
        let mut stations = vec![];
        let mut missing = vec![];
        let mut ambiguous = vec![];
        for (i, h) in hits.into_iter().enumerate() {
            let other = against.as_ref().map(|v| v[i]).transpose();
            match (h, other) {
                (Ok(hit), Ok(b)) => {
                    if self
                        .against
                        .as_ref()
                        .is_some_and(|s| s.object == self.surface.object)
                        && b.is_some_and(|v| v.ids.iter().any(|j| hit.ids.contains(j)))
                    {
                        ambiguous.push(i);
                        continue;
                    }
                    stations.push(Station {
                        height: hit.height as f64 - b.map_or(0., |v| v.height as f64),
                        hit,
                        against: b,
                    });
                }
                (Err("ambiguous"), _) | (_, Err("ambiguous")) => ambiguous.push(i),
                _ => missing.push(i),
            }
        }
        if stations.len() != n {
            return Ok(Err(
                json!({"unmeasured":true,"samples":n,"missing":missing.len(),"ambiguous":ambiguous.len(),"missing_stations":missing,"ambiguous_stations":ambiguous}),
            ));
        }
        Ok(Ok(Profile {
            stations,
            rows,
            step: step as f64,
            quantity: self.quantity,
            closed,
        }))
    }
    pub fn read(&self, parts: &Objects) -> Result<(f64, Value)> {
        let p = match self.profile(parts)? {
            Ok(p) => p,
            Err(v) => return Ok((0., v)),
        };
        let mut worst = (0, 0.);
        let mut values = vec![];
        let mut failures = vec![];
        let mut overlaps = vec![];
        for (i, row) in p.rows.iter().enumerate() {
            let (v, _) = p.value(row.indices.map(|j| p.stations[j].height));
            ensure!(v.is_finite(), "invalid curve measurement");
            let err = (v - v.clamp(row.lo, row.hi)).abs();
            if err > worst.1 {
                worst = (i, err)
            }
            values.push(v);
            failures.push(err > 0.);
        }
        if self.against.is_some() {
            overlaps.extend(
                p.stations
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| (s.height < 0.).then_some(i)),
            );
        }
        let n = values.len();
        let failed = failures.iter().filter(|&&v| v).count();
        let mut longest = 0;
        let mut start = 0;
        let mut run = 0;
        for (j, &bad) in failures
            .iter()
            .cycle()
            .take(if p.closed { 2 * n } else { n })
            .enumerate()
        {
            run = if bad { (run + 1).min(n) } else { 0 };
            if run > longest {
                longest = run;
                start = (j + 1 - run) % n
            }
        }
        let interval = (longest > 0).then(|| {
            [
                p.rows[start].indices[1],
                p.rows[(start + longest - 1) % n].indices[1],
            ]
        });
        let i = p.rows[worst.0].indices[1];
        let s = &p.stations[i];
        let mut evidence = json!({"quantity":self.quantity,"samples":p.stations.len(),"missing":0,"ambiguous":0,"step_mm":p.step,"values":values,"failed":failed,"in_range_fraction":1.-failed as f64/n as f64,"longest_break_stations":interval,"longest_break_samples":longest,"longest_break_mm":(longest as f64*p.step).min((p.stations.len()-usize::from(!p.closed)) as f64*p.step),"negative_gap_stations":overlaps,"worst_station":i,"selection":s.hit.selection(parts,&self.surface.object,p.step as f32*2.)?});
        if let (Some(other), Some(b)) = (&self.against, s.against) {
            evidence["against"] = b.selection(parts, &other.object, p.step as f32 * 2.)?;
        }
        Ok((worst.1, evidence))
    }
}

impl Profile {
    fn value(&self, [x, y, z]: [f64; 3]) -> (f64, [f64; 3]) {
        let h = self.step;
        let u = (y - x) / h;
        let v = (z - y) / h;
        match self.quantity {
            Quantity::HeightMm => (x, [1., 0., 0.]),
            Quantity::Slope | Quantity::EndSlope => (u, [-1. / h, 1. / h, 0.]),
            Quantity::SignedCurvaturePerMm => {
                let a = 1. + u * u;
                let b = 1. + v * v;
                let c = 4. + (u + v).powi(2);
                let scale = 2. / (h * (a * b * c).sqrt());
                let k = scale * (v - u);
                let du = -scale - k * (u / a + (u + v) / c);
                let dv = scale - k * (v / b + (u + v) / c);
                (k, [-du / h, (du - dv) / h, dv / h])
            }
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    selection: Selection,
    #[serde(default)]
    protect: Vec<Selection>,
    constraints: Vec<Constraint>,
    max_shift_mm: f32,
    passes: usize,
    #[serde(default)]
    require_limits: bool,
}

impl Fit {
    fn measure(&self, parts: &Objects) -> Result<(f64, Value)> {
        let mut loss = 0.;
        let mut report = vec![];
        for c in &self.constraints {
            let (error, evidence) = c.read(parts)?;
            ensure!(
                evidence["unmeasured"] != true,
                "unmeasured curve: {evidence}"
            );
            loss += error * error;
            report.push(json!({"error":error,"evidence":evidence}));
        }
        Ok((loss, json!(report)))
    }
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            (1..=512).contains(&self.passes)
                && (1..=128).contains(&self.constraints.len())
                && self.max_shift_mm > 0.
                && self.max_shift_mm.is_finite(),
            "invalid fit budget"
        );
        let area = self.selection.area(parts)?;
        let name = &area.object;
        let bounds: Vec<f64> = area
            .weights(parts, &self.protect)?
            .into_iter()
            .map(|w| (w * self.max_shift_mm) as f64)
            .collect();
        let axis = self.constraints[0].axis()?;
        let (initial, before) = self.measure(parts)?;
        let mut delta = vec![0.; bounds.len()];
        let mut driven = vec![false; bounds.len()];
        let mut systems = vec![];
        for c in &self.constraints {
            ensure!(
                c.surface.object == *name && c.axis()?.distance(axis) < 1e-6,
                "fit curves must share the selected surface object and projection direction"
            );
            let p = c
                .profile(parts)?
                .map_err(|v| anyhow::anyhow!("unmeasured curve: {v}"))?;
            let mut basis = vec![];
            for s in &p.stations {
                let mut terms = vec![];
                let mut add = |hit: Hit, sign: f64| {
                    for (id, w) in hit.ids.into_iter().zip(hit.bary) {
                        let i = id as usize;
                        if w > 0. && bounds[i] > 0. {
                            driven[i] = true;
                            terms.push((i, w as f64 * sign));
                        }
                    }
                };
                add(s.hit, 1.);
                if c.against.as_ref().is_some_and(|b| b.object == *name) {
                    add(s.against.unwrap(), -1.)
                }
                basis.push(terms)
            }
            systems.push((p, basis))
        }
        let mut best = initial;
        let mut best_delta = delta.clone();
        let mut passes = 0;
        for _ in 0..self.passes {
            if best == 0. {
                break;
            }
            passes += 1;
            for (p, basis) in &systems {
                for row in &p.rows {
                    let values = row.indices.map(|j| {
                        p.stations[j].height
                            + basis[j].iter().map(|&(i, w)| w * delta[i]).sum::<f64>()
                    });
                    let (value, grad) = p.value(values);
                    if (row.lo..=row.hi).contains(&value) {
                        continue;
                    }
                    let nearest = value.clamp(row.lo, row.hi);
                    let margin = ((row.hi - row.lo) * 0.1).min(1e-5 * nearest.abs().max(1.));
                    let target = if value < row.lo {
                        row.lo + margin
                    } else {
                        row.hi - margin
                    };
                    let error = target - value;
                    let mut g = std::collections::BTreeMap::new();
                    for (j, coef) in row.indices.into_iter().zip(grad) {
                        for &(i, w) in &basis[j] {
                            *g.entry(i).or_insert(0.) += w * coef
                        }
                    }
                    let norm = g.values().map(|x| x * x).sum::<f64>();
                    if norm > 1e-20 {
                        for (i, w) in g {
                            delta[i] =
                                (delta[i] + 0.9 * error * w / norm).clamp(-bounds[i], bounds[i]);
                        }
                    }
                }
            }
            let mut loss = 0.;
            for (p, basis) in &systems {
                let mut peak = 0f64;
                for row in &p.rows {
                    let (v, _) = p.value(row.indices.map(|j| {
                        p.stations[j].height
                            + basis[j].iter().map(|&(i, w)| w * delta[i]).sum::<f64>()
                    }));
                    peak = peak.max((v - v.clamp(row.lo, row.hi)).abs());
                }
                loss += peak * peak;
            }
            if loss < best {
                best = loss;
                best_delta.clone_from(&delta)
            }
        }
        let mesh = &parts[name];
        let mut sums = vec![(0., 0usize); bounds.len()];
        for _ in 0..self.passes.min(32) {
            sums.fill((0., 0));
            for f in &mesh.f {
                for &i in f {
                    let i = i as usize;
                    if bounds[i] == 0. || driven[i] {
                        continue;
                    }
                    for &j in f {
                        if j as usize != i {
                            sums[i].0 += best_delta[j as usize];
                            sums[i].1 += 1;
                        }
                    }
                }
            }
            for (i, &(sum, count)) in sums.iter().enumerate() {
                if count > 0 {
                    best_delta[i] = (sum / count as f64).clamp(-bounds[i], bounds[i])
                }
            }
        }
        let original = mesh.clone();
        let mut after = before.clone();
        let mut stats = Deformation::default();
        let mut rejected = None;
        if best < initial {
            for i in 0..10 {
                let factor = 0.5f32.powi(i);
                let mut candidate = original.clone();
                let points = original
                    .p
                    .iter()
                    .zip(&best_delta)
                    .map(|(&p, &d)| p + axis * (d as f32 * factor))
                    .collect();
                let change = match candidate.deform(points) {
                    Ok(change) => change,
                    Err(e) => {
                        rejected = Some(e.to_string());
                        continue;
                    }
                };
                std::mem::swap(parts.get_mut(name).unwrap(), &mut candidate);
                let measured = self.measure(parts);
                std::mem::swap(parts.get_mut(name).unwrap(), &mut candidate);
                match measured {
                    Ok((loss, report)) if loss < initial => {
                        after = report;
                        stats = change;
                        if loss == 0. || !self.require_limits {
                            parts.insert(name.clone(), candidate);
                        }
                        break;
                    }
                    Err(e) => rejected = Some(e.to_string()),
                    _ => {}
                }
            }
        }
        let met = after.as_array().unwrap().iter().all(|v| v["error"] == 0.);
        ensure!(
            met || !self.require_limits,
            "curve limits unmet: {after}, rejected: {rejected:?}"
        );
        stats.shape_reports.push(json!({"operation":"fit_curves","object":name,"before":before,"after":after,"limits_met":met,"passes":passes,"rejected":rejected}));
        Ok(stats)
    }
}
