use crate::{
    collider::{Environment, Obstacle},
    crossings,
    mesh::{Mesh, parse_vec},
    scene,
    scene::{Edit, Objects, Project},
    settle::pattern::Pattern,
};
use anyhow::{Result, ensure};
use clap::Args;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Args)]
pub struct Options {
    #[arg(long, value_delimiter = ',', default_value = "*")]
    objects: Vec<String>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Disjoint targets for transverse crossings and optional support gaps"
    )]
    against: Vec<String>,
    #[arg(
        long,
        requires = "against",
        help = "Maximum nearest support distance in mm"
    )]
    max_gap: Option<f32>,
    #[arg(
        long,
        default_value_t = 0.15,
        help = "Absolute fractional length change on tailored panel edges"
    )]
    max_strain: f64,
    #[arg(
        long,
        default_value_t = 55.,
        help = "Shared edge normal change in degrees"
    )]
    angle: f32,
    #[arg(
        long,
        help = "Maximum change in normal curvature across opposing edges, in inverse mm"
    )]
    curvature_jump: Option<f32>,
    #[arg(
        long,
        default_value_t = 70.,
        help = "Combined inward slope on opposing sides, degrees"
    )]
    pinch: f32,
    #[arg(long, default_value_t = 20., help = "Local pinch search radius in mm")]
    radius: f32,
    #[arg(long, requires="high", value_parser=parse_vec,allow_hyphen_values=true)]
    low: Option<Vec3>,
    #[arg(long, requires="low", value_parser=parse_vec,allow_hyphen_values=true)]
    high: Option<Vec3>,
    #[arg(long, default_value_t = 8, help = "Maximum ranked regions per metric")]
    pub limit: usize,
}
impl Options {
    pub fn validate_appearance(&self) -> Result<()> {
        ensure!(
            self.objects == ["*"]
                && self.against.is_empty()
                && self.low.is_none()
                && self.high.is_none()
                && self.curvature_jump.is_none()
                && self.max_strain == 0.15
                && self.pinch == 70.
                && self.radius == 20.
                && self.angle == 55.,
            "geometry filters do not apply to --appearance; select visible geometry with --only"
        );
        Ok(())
    }
}

#[derive(Default)]
struct Ranking {
    regions: usize,
    samples: usize,
    hits: Vec<(f64, Value)>,
}

impl Ranking {
    fn add(&mut self, score: f64, samples: usize, hit: Value, limit: usize) {
        self.regions += 1;
        self.samples += samples;
        let at = self.hits.partition_point(|(s, _)| *s >= score);
        if at < limit {
            self.hits.insert(at, (score, hit));
            self.hits.truncate(limit);
        }
    }
    fn report(&self, threshold: f64) -> Value {
        json!({"threshold":threshold,"samples":self.samples,"regions":self.regions,
            "ranked":self.hits.iter().map(|(_,v)| v).collect::<Vec<_>>()})
    }
}

struct Surface<'a> {
    mesh: &'a Mesh,
    neighbors: Vec<Vec<u32>>,
    sharp: Vec<f32>,
}
impl<'a> Surface<'a> {
    fn new(mesh: &'a Mesh) -> Self {
        let mut edges = Vec::with_capacity(mesh.f.len() * 3);
        let mut normals = Vec::with_capacity(mesh.f.len());
        for (i, &[a, b, c]) in mesh.f.iter().enumerate() {
            let [x, y, z] = [a, b, c].map(|id| mesh.p[id as usize]);
            normals.push((y - x).cross(z - x).normalize_or_zero());
            for (u, v) in [(a, b), (b, c), (c, a)] {
                edges.push((u.min(v), u.max(v), i as u32));
            }
        }
        edges.sort_unstable();
        let mut neighbors = vec![Vec::new(); mesh.p.len()];
        let mut sharp = vec![0_f32; mesh.p.len()];
        for group in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (a, b, i) = group[0];
            neighbors[a as usize].push(b);
            neighbors[b as usize].push(a);
            if let [_, (_, _, j)] = group {
                let (u, v) = (normals[i as usize], normals[*j as usize]);
                if u != Vec3::ZERO && v != Vec3::ZERO {
                    let angle = u.dot(v).clamp(-1., 1.).acos().to_degrees();
                    for k in [a, b] {
                        sharp[k as usize] = sharp[k as usize].max(angle);
                    }
                }
            }
        }
        Self {
            mesh,
            neighbors,
            sharp,
        }
    }

    fn collect(
        &self,
        name: &str,
        mut values: Vec<f32>,
        rank: &mut Ranking,
        limit: usize,
        env: Option<&Environment>,
    ) {
        let mut stack = Vec::new();
        for i in 0..values.len() {
            if values[i] <= 0. {
                continue;
            }
            let mut low = self.mesh.p[i];
            let mut high = low;
            let mut peak = i;
            let mut score = values[i];
            let mut count = 0;
            stack.push(i);
            values[i] = 0.;
            while let Some(k) = stack.pop() {
                count += 1;
                low = low.min(self.mesh.p[k]);
                high = high.max(self.mesh.p[k]);
                for &j in &self.neighbors[k] {
                    let j = j as usize;
                    if values[j] > 0. {
                        if values[j] > score {
                            peak = j;
                            score = values[j];
                        }
                        stack.push(j);
                        values[j] = 0.;
                    }
                }
            }
            let p = self.mesh.p[peak];
            let radius = p.distance(low).max(p.distance(high)).max(0.001);
            let mut hit = json!({"selection":{"object":name,"center_mm":p,"radius_mm":radius},"object":name,"vertex":peak,"at_mm":p,"bounds_mm":[low,high],"vertices":count,"value":score});
            if let Some((other, q)) = env.and_then(|e| e.nearest(p.as_dvec3())) {
                hit["against"] = json!(other);
                hit["nearest_mm"] = json!(q);
            }
            rank.add(score.into(), count, hit, limit);
        }
    }

    fn curvature(&self, opts: &Options, normals: &[Vec3], threshold: f32) -> Vec<f32> {
        let mut scores = vec![0.; normals.len()];
        let mut samples = Vec::<(Vec3, f32)>::new();
        for (i, &p) in self.mesh.p.iter().enumerate() {
            let n = normals[i];
            if n == Vec3::ZERO || !opts.contains(p) {
                continue;
            }
            samples.clear();
            let mut jump = 0_f32;
            for &id in &self.neighbors[i] {
                let j = id as usize;
                let d = self.mesh.p[j] - p;
                if normals[j] == Vec3::ZERO || d.length_squared() <= 1e-12 {
                    continue;
                }
                let Some(t) = d.reject_from_normalized(n).try_normalize() else {
                    continue;
                };
                let k = (normals[j] - n).dot(d) / d.length_squared();
                for &(other, v) in &samples {
                    if t.dot(other) < -0.94 {
                        jump = jump.max((k - v).abs());
                    }
                }
                samples.push((t, k));
            }
            if jump > threshold {
                scores[i] = jump;
            }
        }
        scores
    }

    fn pinches(&self, opts: &Options, normals: &[Vec3]) -> (Vec<f32>, usize) {
        let mut scores = vec![0.; normals.len()];
        let mut seen = vec![usize::MAX; normals.len()];
        let mut queue = Vec::new();
        let mut slopes = Vec::new();
        let mut limited = 0;
        for (i, &p) in self.mesh.p.iter().enumerate() {
            if !opts.contains(p) || normals[i] == Vec3::ZERO {
                continue;
            }
            let n = normals[i];
            queue.clear();
            slopes.clear();
            seen[i] = i;
            queue.push(i);
            let mut cursor = 0;
            let mut steepest = 0.;
            let mut direction = Vec3::ZERO;
            'search: while cursor < queue.len() {
                let k = queue[cursor];
                cursor += 1;
                for &j in &self.neighbors[k] {
                    let j = j as usize;
                    if seen[j] == i {
                        continue;
                    }
                    seen[j] = i;
                    let d = self.mesh.p[j] - p;
                    if d.length_squared() > opts.radius * opts.radius || n.dot(normals[j]) < -1e-5 {
                        continue;
                    }
                    if queue.len() >= 256 {
                        limited += 1;
                        break 'search;
                    }
                    queue.push(j);
                    let h = d.dot(n);
                    if h <= 0. {
                        continue;
                    }
                    let Some(t) = (d - h * n).try_normalize() else {
                        continue;
                    };
                    let slope = h / d.length();
                    if slope > steepest {
                        steepest = slope;
                        direction = t;
                    }
                    slopes.push((slope, t));
                }
            }
            if steepest <= (opts.pinch * 0.5).to_radians().sin() {
                continue;
            }
            let opposite = slopes
                .iter()
                .filter(|(_, t)| t.dot(direction) < -0.5)
                .map(|(s, _)| *s)
                .fold(0_f32, f32::max);
            if opposite > 0. {
                let score = (steepest.min(1.).asin() + opposite.min(1.).asin()).to_degrees();
                if score > opts.pinch {
                    scores[i] = score;
                }
            }
        }
        (scores, limited)
    }
}

fn trace(faces: &[[u32; 3]], j: usize, path: &mut Vec<u32>) {
    let k = (j + 1) % 3;
    if faces.len() == 1 {
        if path.is_empty() {
            path.push(faces[0][j]);
        }
        path.push(faces[0][k]);
    } else {
        let width = faces.len() / 4;
        trace(&faces[width * j..width * (j + 1)], j, path);
        trace(&faces[width * k..width * (k + 1)], j, path);
    }
}

#[derive(Default)]
struct Panel {
    count: usize,
    score: f64,
    hit: Value,
    bounds: Option<(Vec3, Vec3)>,
}
impl Options {
    fn contains(&self, p: Vec3) -> bool {
        self.low.is_none_or(|l| p.cmpge(l).all()) && self.high.is_none_or(|h| p.cmple(h).all())
    }
    fn strain(&self, mesh: &Mesh, spec: &Pattern, rank: &mut Ranking) -> Result<Option<usize>> {
        let faces = spec.diagnostic_faces()?;
        let width = 4usize.pow(spec.subdivide as u32);
        if faces.len() * width != mesh.f.len() {
            return Ok(None);
        }
        let mut seen = BTreeSet::new();
        let mut panels = BTreeMap::<&str, Panel>::new();
        let mut path = Vec::new();
        let mut tested = 0;
        for ((panel, t, lengths), children) in faces.into_iter().zip(mesh.f.chunks_exact(width)) {
            for j in 0..3 {
                let (a, b) = (t[j], t[(j + 1) % 3]);
                path.clear();
                trace(children, j, &mut path);
                if path[0] as usize != a || *path.last().unwrap() as usize != b {
                    return Ok(None);
                }
                if !seen.insert((panel, a.min(b), a.max(b), lengths[j].to_bits())) {
                    continue;
                }
                let p = if path.len() == 2 {
                    mesh.p[a].midpoint(mesh.p[b])
                } else {
                    mesh.p[path[path.len() / 2] as usize]
                };
                if !self.contains(p) {
                    continue;
                }
                tested += 1;
                let length = path
                    .windows(2)
                    .map(|v| {
                        mesh.p[v[0] as usize]
                            .as_dvec3()
                            .distance(mesh.p[v[1] as usize].as_dvec3())
                    })
                    .sum::<f64>();
                let strain = length / lengths[j] - 1.;
                if strain.abs() <= self.max_strain {
                    continue;
                }
                let r = panels.entry(panel).or_default();
                r.count += 1;
                let (lo, hi) = r.bounds.unwrap_or((p, p));
                r.bounds = Some((lo.min(p), hi.max(p)));
                if strain.abs() > r.score {
                    r.score = strain.abs();
                    r.hit = json!({"object":spec.name,"panel":panel,"edge":[a,b],"at_mm":p,"value":r.score,
                        "signed_strain":strain,"rest_mm":lengths[j],"surface_mm":length});
                }
            }
        }
        for (_, mut r) in panels {
            r.hit["bounds_mm"] = json!(r.bounds);
            r.hit["edges"] = json!(r.count);
            rank.add(r.score, r.count, r.hit, self.limit);
        }
        Ok(Some(tested))
    }
    pub fn run(&self, parts: &Objects, project: &Project) -> Result<Value> {
        ensure!(
            self.radius.is_finite() && self.radius > 0.,
            "radius must be finite and positive"
        );
        ensure!(
            [self.angle, self.pinch]
                .iter()
                .all(|&v| v > 0. && v <= 180.),
            "angle and pinch must be in (0,180]"
        );
        ensure!(
            self.max_strain.is_finite()
                && self.max_strain >= 0.
                && self.max_gap.is_none_or(|g| g.is_finite() && g >= 0.),
            "strain and gap limits must be finite and nonnegative"
        );
        ensure!(
            self.curvature_jump.is_none_or(|v| v.is_finite() && v >= 0.),
            "curvature jump must be finite and nonnegative"
        );
        let region = self.low.zip(self.high);
        ensure!(
            region.is_none_or(|(a, b)| a.cmple(b).all()),
            "invalid region bounds"
        );
        let names = scene::selection(parts, &self.objects)?;
        let crossings = if self.against.is_empty() {
            Value::Null
        } else {
            crossings::within(
                parts,
                &self.objects,
                &self.against,
                self.limit,
                region.map(|(l, h)| (l.as_dvec3(), h.as_dvec3())),
            )?
        };
        let env = if self.max_gap.is_some() {
            Some(Environment::build(
                parts,
                &[Obstacle::support(self.against.clone())],
            )?)
        } else {
            None
        };
        let specs: BTreeMap<_, _> = project.history[..project.cursor]
            .iter()
            .flat_map(Edit::steps)
            .filter_map(|e| {
                if let Edit::Tailor(spec) = e {
                    Some((spec.name.as_str(), spec.as_ref()))
                } else {
                    None
                }
            })
            .collect();
        let (mut pinches, mut sharp, mut gaps, mut strain) = (
            Ranking::default(),
            Ranking::default(),
            Ranking::default(),
            Ranking::default(),
        );
        let mut jumps = Ranking::default();
        let mut truncated = 0;
        let mut checked = 0;
        let mut edges = 0;
        let mut skipped = Vec::new();
        for &name in &names {
            let m = &parts[name];
            if let Some(spec) = specs.get(name) {
                if let Some(n) = self.strain(m, spec, &mut strain)? {
                    edges += n;
                } else {
                    skipped.push(name);
                }
            }
            if !m.p.iter().any(|&p| self.contains(p)) {
                continue;
            }
            let surface = Surface::new(m);
            let mut angles = vec![0.; m.p.len()];
            let mut distances = vec![0.; m.p.len()];
            for (i, &p) in m.p.iter().enumerate() {
                if !self.contains(p) {
                    continue;
                }
                checked += 1;
                if surface.sharp[i] > self.angle {
                    angles[i] = surface.sharp[i];
                }
                if let (Some(e), Some(g)) = (&env, self.max_gap)
                    && let Some(d) = e.nearest_mm(p.as_dvec3())
                    && d > g as f64
                {
                    distances[i] = d as f32;
                }
            }
            surface.collect(name, angles, &mut sharp, self.limit, None);
            if env.is_some() {
                surface.collect(name, distances, &mut gaps, self.limit, env.as_ref());
            }
            let normals = m.normals();
            if let Some(threshold) = self.curvature_jump {
                let values = surface.curvature(self, &normals, threshold);
                surface.collect(name, values, &mut jumps, self.limit, None);
            }
            let (scores, capped) = surface.pinches(self, &normals);
            truncated += capped;
            surface.collect(name, scores, &mut pinches, self.limit, None);
        }
        Ok(
            json!({"objects":names,"against":self.against,"bounds_mm":region,"vertices_checked":checked,
        "curvature_jump_per_mm":self.curvature_jump.map(|k|jumps.report(k.into())),
        "radius_mm":self.radius,"capped_neighborhoods":truncated,
        "pinch_deg":pinches.report(self.pinch.into()),"dihedral_deg":sharp.report(self.angle.into()),
        "support_gap_mm":self.max_gap.map(|g|gaps.report(g.into())), "crossings":crossings,
        "panel_edges_checked":edges,"skipped_topology":skipped,"surface_strain":strain.report(self.max_strain)}),
        )
    }
}
