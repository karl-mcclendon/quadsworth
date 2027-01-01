use super::Rule;
use crate::crossings::Guard;
use crate::{mesh::Mesh, regions};
use anyhow::{Result, ensure};
use glam::{DMat3, DVec3, Vec3};
use std::{cmp::Ordering, collections::BinaryHeap};

#[derive(Clone, Copy)]
struct Metric {
    a: DMat3,
    b: DVec3,
    c: f64,
    area: f64,
}
impl Metric {
    fn add(self, other: Self) -> Self {
        Self {
            a: self.a + other.a,
            b: self.b + other.b,
            c: self.c + other.c,
            area: self.area + other.area,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    pub cost: f64,
    a: usize,
    b: usize,
    p: Vec3,
    t: f32,
    versions: [usize; 2],
}
impl Ord for Step {
    fn cmp(&self, rhs: &Self) -> Ordering {
        rhs.cost
            .total_cmp(&self.cost)
            .then((rhs.a, rhs.b, rhs.versions).cmp(&(self.a, self.b, self.versions)))
    }
}
impl PartialOrd for Step {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}
impl PartialEq for Step {
    fn eq(&self, rhs: &Self) -> bool {
        self.cmp(rhs).is_eq()
    }
}
impl Eq for Step {}

pub(super) struct Series {
    pub steps: Vec<Step>,
    pub grid: Option<Mesh>,
    locked: Vec<bool>,
    pub hits: Vec<usize>,
    pub guards: Vec<Guard>,
    pub blocked: usize,
}

pub(super) fn adjacency(m: &Mesh) -> Vec<Vec<usize>> {
    let mut incident = vec![vec![]; m.p.len()];
    for (i, f) in m.f.iter().enumerate() {
        for &v in f {
            incident[v as usize].push(i);
        }
    }
    incident
}

struct Volumes {
    labels: Vec<usize>,
    origins: Vec<DVec3>,
    remaining: Vec<f64>,
}
impl Volumes {
    fn new(m: &Mesh, incident: &[Vec<usize>], boundary: &[bool]) -> Self {
        let mut labels = vec![usize::MAX; m.p.len()];
        let mut origins = vec![];
        let mut remaining = vec![];
        for root in 0..m.p.len() {
            if labels[root] != usize::MAX {
                continue;
            }
            let id = origins.len();
            let o = m.p[root].as_dvec3();
            let mut stack = vec![root];
            let mut open = false;
            let mut volume = 0.;
            labels[root] = id;
            while let Some(i) = stack.pop() {
                open |= boundary[i];
                for &t in &incident[i] {
                    let f = m.f[t];
                    if f[0] as usize == i {
                        let [a, b, c] = f.map(|v| m.p[v as usize].as_dvec3() - o);
                        volume += a.dot(b.cross(c));
                    }
                    for v in f.map(|v| v as usize) {
                        if labels[v] == usize::MAX {
                            labels[v] = id;
                            stack.push(v);
                        }
                    }
                }
            }
            origins.push(o);
            remaining.push(if open || volume <= 0. {
                f64::INFINITY
            } else {
                volume * 0.70
            });
        }
        Self {
            labels,
            origins,
            remaining,
        }
    }
    fn accept(&mut self, state: &State, s: Step) -> bool {
        let id = self.labels[s.a];
        if self.remaining[id].is_infinite() {
            return true;
        }
        let o = self.origins[id];
        let mut delta = 0.;
        for v in [s.a, s.b] {
            for &t in &state.incident[v] {
                let f = state.m.f[t].map(|v| v as usize);
                if v == s.b && f.contains(&s.a) {
                    continue;
                }
                let [a, b, c] = f.map(|i| state.m.p[i].as_dvec3() - o);
                delta -= a.dot(b.cross(c));
                if !(f.contains(&s.a) && f.contains(&s.b)) {
                    let [a, b, c] = f.map(|i| {
                        if i == v {
                            s.p.as_dvec3() - o
                        } else {
                            state.m.p[i].as_dvec3() - o
                        }
                    });
                    delta += a.dot(b.cross(c));
                }
            }
        }
        if self.remaining[id] + delta < 0. {
            return false;
        }
        self.remaining[id] += delta;
        true
    }
}

struct State {
    m: Mesh,
    incident: Vec<Vec<usize>>,
    metric: Vec<Metric>,
    version: Vec<usize>,
    queue: BinaryHeap<Step>,
    guards: Vec<Guard>,
    blocked: usize,
    locked: Vec<bool>,
}

impl State {
    fn offer(&mut self, mut a: usize, mut b: usize) {
        if self.locked[b] {
            std::mem::swap(&mut a, &mut b);
        }
        if self.locked[b] {
            return;
        }
        let q = self.metric[a].add(self.metric[b]);
        let x = self.m.p[a].as_dvec3();
        let d = self.m.p[b].as_dvec3() - x;
        let len = d.length_squared();
        let penalty = 0.0003 * q.area;
        let t = if self.locked[a] {
            0.
        } else {
            ((0.5 * penalty * len - d.dot(q.a * x + q.b)) / (d.dot(q.a * d) + penalty * len))
                .clamp(0., 1.)
        };
        let p = x + d * t;
        let energy = (p.dot(q.a * p + 2. * q.b) + q.c).max(0.);
        let color = self.m.colors[a].distance_squared(self.m.colors[b]) as f64;
        let cost = energy + penalty * len * (1. + color * 20.);
        self.queue.push(Step {
            cost,
            a,
            b,
            p: p.as_vec3(),
            t: t as f32,
            versions: [self.version[a], self.version[b]],
        });
    }

    fn valid(&mut self, s: Step) -> bool {
        let Step { a, b, p, .. } = s;
        let mut shared = 0;
        let mut link = [u32::MAX; 2];
        for &i in self.incident[a].iter().chain(&self.incident[b]) {
            let f = self.m.f[i];
            if f.contains(&(a as u32)) && f.contains(&(b as u32)) {
                if shared < 2 {
                    link[shared] = *f.iter().find(|&&v| v != a as u32 && v != b as u32).unwrap();
                }
                shared += 1;
                continue;
            }
            let new = f.map(|v| {
                if v as usize == a || v as usize == b {
                    p
                } else {
                    self.m.p[v as usize]
                }
            });
            if self.guards.iter().any(|g| g.rejects(new)) {
                self.blocked += 1;
                return false;
            }
            if !super::oriented(f.map(|v| self.m.p[v as usize]), new) {
                return false;
            }
        }
        if shared != 4 || link[0] == link[1] {
            return false;
        }
        let mut capped = [false; 2];
        for (side, idx) in [a, b].into_iter().enumerate() {
            for &i in &self.incident[idx] {
                let f = self.m.f[i];
                capped[side] |= f.contains(&link[0]) && f.contains(&link[1]);
                if side == 0 {
                    for v in f {
                        if v != a as u32
                            && v != b as u32
                            && !link.contains(&v)
                            && self.incident[b].iter().any(|&j| self.m.f[j].contains(&v))
                        {
                            return false;
                        }
                    }
                }
            }
        }
        !capped.iter().all(|&v| v)
    }

    fn solve(&mut self, floor: usize, mut volume: Volumes) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut neighbors = Vec::new();
        let mut last = 0f64;
        while self.m.f.len() - steps.len() * 2 >= floor + 2 {
            let Some(mut s) = self.queue.pop() else { break };
            let (a, b) = (s.a, s.b);
            if s.versions != [self.version[a], self.version[b]]
                || !self.valid(s)
                || !volume.accept(self, s)
            {
                continue;
            }
            s.cost = s.cost.max(last);
            last = s.cost;
            steps.push(s);
            self.version[a] += 1;
            self.version[b] += 1;
            self.metric[a] = self.metric[a].add(self.metric[b]);
            self.m.p[a] = s.p;
            self.m.colors[a] = self.m.colors[a].lerp(self.m.colors[b], s.t);
            self.incident[a].retain(|&i| !self.m.f[i].contains(&(b as u32)));
            for i in std::mem::take(&mut self.incident[b]) {
                let f = &mut self.m.f[i];
                if f.contains(&(a as u32)) {
                    for &v in f.iter() {
                        if v as usize != a && v as usize != b {
                            self.incident[v as usize].retain(|&j| j != i);
                        }
                    }
                } else {
                    for v in f {
                        if *v == b as u32 {
                            *v = a as u32;
                        }
                    }
                    self.incident[a].push(i);
                }
            }
            neighbors.clear();
            for &i in &self.incident[a] {
                for v in self.m.f[i] {
                    if v as usize != a {
                        neighbors.push(v as usize);
                    }
                }
            }
            neighbors.sort_unstable();
            neighbors.dedup();
            for &v in &neighbors {
                self.offer(a, v);
            }
        }
        steps
    }
}

pub(super) fn plan(
    m: &Mesh,
    rules: &[(usize, &Rule)],
    floor: usize,
    view: Option<&Vec<f64>>,
    guards: Vec<Guard>,
) -> Result<Series> {
    let grids: Vec<_> = rules.iter().filter_map(|(_, r)| r.grid.as_ref()).collect();
    if let Some(g) = grids.first() {
        ensure!(
            grids.len() == 1 && rules.iter().all(|(_, r)| !r.protect && r.weight.is_none()),
            "grid conflicts with protection, weighting or another grid"
        );
        let mesh = g.rebuild(m)?;
        ensure!(mesh.f.len() >= floor, "grid is below the triangle floor");
        return Ok(Series {
            guards,
            blocked: 0,
            steps: vec![],
            grid: Some(mesh),
            hits: rules.iter().map(|x| x.0).collect(),
            locked: vec![],
        });
    }
    let n = m.p.len();
    let mut locked: Vec<_> = m.mask.iter().map(|&x| x > 0.).collect();
    for &i in m.marks.values() {
        locked[i as usize] = true;
    }
    let mut hits = vec![];
    let mut weights = view.cloned().unwrap_or_else(|| vec![1.; m.f.len()]);
    for &(id, r) in rules {
        let mut hit = false;
        for (i, &f) in m.f.iter().enumerate() {
            if let (Some(c), Some(radius)) = (r.center_mm, r.radius_mm)
                && !regions::nearest(f.map(|v| m.p[v as usize].as_dvec3()), c.as_dvec3())
                    .is_some_and(|(d, _)| d <= radius * radius)
            {
                continue;
            }
            hit = true;
            weights[i] *= r.weight.unwrap_or(1.);
            ensure!(
                (1e-10..=1e10).contains(&weights[i]),
                "combined weight out of range"
            );
            if r.protect {
                for v in f {
                    locked[v as usize] = true;
                }
            }
        }
        if hit {
            hits.push(id);
        }
    }
    if locked.iter().all(|x| *x) || m.f.len() <= floor {
        return Ok(Series {
            guards,
            blocked: 0,
            grid: None,
            steps: vec![],
            locked,
            hits,
        });
    }
    let mut metric = vec![
        Metric {
            a: DMat3::ZERO,
            b: DVec3::ZERO,
            c: 0.,
            area: 0.
        };
        n
    ];
    let mut edges = Vec::with_capacity(m.f.len() * 3);
    for (&f, w) in m.f.iter().zip(weights) {
        let [x, y, z] = f.map(|v| m.p[v as usize].as_dvec3());
        let normal = (y - x).cross(z - x);
        let area = normal.length() * w;
        let u = normal.normalize();
        let a = DMat3::from_cols(u * u.x, u * u.y, u * u.z) * area;
        let b = -a * x;
        let q = Metric {
            a,
            b,
            c: -b.dot(x),
            area,
        };
        for i in 0..3 {
            let v = f[i] as usize;
            let other = f[(i + 1) % 3] as usize;
            edges.push((v.min(other), v.max(other)));
            metric[v] = metric[v].add(q);
        }
    }
    edges.sort_unstable();
    let mut boundary = vec![false; n];
    for group in edges.chunk_by(|a, b| a == b) {
        if let &[(a, b)] = group {
            boundary[a] = true;
            boundary[b] = true;
            locked[a] = true;
            locked[b] = true;
        }
    }
    let mut state = State {
        guards,
        blocked: 0,
        m: m.clone(),
        incident: adjacency(m),
        metric,
        locked,
        queue: BinaryHeap::new(),
        version: vec![0; n],
    };
    edges.dedup();
    for (a, b) in edges {
        state.offer(a, b);
    }
    let steps = state.solve(floor, Volumes::new(m, &state.incident, &boundary));
    Ok(Series {
        grid: None,
        steps,
        guards: state.guards,
        blocked: state.blocked,
        locked: state.locked,
        hits,
    })
}

impl Series {
    pub fn history(&self, count: usize) -> Option<Vec<(u32, u32, f32)>> {
        self.grid.is_none().then(|| {
            self.steps[..count]
                .iter()
                .map(|s| (s.a as u32, s.b as u32, s.t))
                .collect()
        })
    }
    pub fn restore(m: &Mesh, history: &[(u32, u32, f32)]) -> Result<Mesh> {
        let mut p = m.p.clone();
        let mut alive = vec![true; p.len()];
        let mut steps = vec![];
        for &(a, b, t) in history {
            let (a, b) = (a as usize, b as usize);
            ensure!(
                a < p.len()
                    && b < p.len()
                    && a != b
                    && alive[a]
                    && alive[b]
                    && (0.0..=1.).contains(&t),
                "invalid collapse sequence"
            );
            alive[b] = false;
            p[a] = p[a].as_dvec3().lerp(p[b].as_dvec3(), t as f64).as_vec3();
            steps.push(Step {
                cost: 0.,
                a,
                b,
                p: p[a],
                t,
                versions: [0; 2],
            });
        }
        let seq = Series {
            grid: None,
            steps,
            locked: vec![false; p.len()],
            hits: vec![],
            guards: vec![],
            blocked: 0,
        };
        let (out, _) = seq.apply(m, history.len());
        ensure!(
            out.f.len() + history.len() * 2 == m.f.len(),
            "invalid restored topology"
        );
        Ok(out)
    }
    pub fn apply(&self, source: &Mesh, count: usize) -> (Mesh, Vec<bool>) {
        if let Some(m) = &self.grid {
            return (m.clone(), vec![]);
        }
        let mut m = source.clone();
        let mut parent: Vec<_> = (0..m.p.len()).collect();
        for &Step { a, b, p, t, .. } in &self.steps[..count] {
            parent[b] = a;
            m.p[a] = p;
            m.colors[a] = m.colors[a]
                .lerp(m.colors[b], t)
                .clamp(Vec3::ZERO, Vec3::ONE);
        }
        let mut ids = vec![0u32; m.p.len()];
        let mut locked = Vec::new();
        for i in 0..m.p.len() {
            if parent[i] != i {
                continue;
            }
            let j = locked.len();
            ids[i] = j as u32;
            locked.push(self.locked[i]);
            m.p[j] = m.p[i];
            m.colors[j] = m.colors[i];
            m.mask[j] = m.mask[i];
        }
        for s in self.steps[..count].iter().rev() {
            ids[s.b] = ids[s.a];
        }
        for v in m.marks.values_mut() {
            *v = ids[*v as usize];
        }
        m.p.truncate(locked.len());
        m.colors.truncate(locked.len());
        m.mask.truncate(locked.len());
        for f in &mut m.f {
            *f = f.map(|v| ids[v as usize]);
        }
        m.f.retain(|&[a, b, c]| a != b && a != c && b != c);
        (m, locked)
    }
}
