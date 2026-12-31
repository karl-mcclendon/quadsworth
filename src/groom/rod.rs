use super::{Environment, Simulation, Strand};
use anyhow::{Result, ensure};
use glam::{DQuat, DVec3};
use serde::Serialize;

const DT: f64 = 0.01;
const TOL: f64 = 0.005;

#[derive(Default, Serialize)]
pub(super) struct Stats {
    steps: usize,
    last_step_mm: f64,
    guide_contacts: usize,
    max_overlap_mm: f64,
    midpoint_penetration_mm: f64,
    converged: bool,
}

struct Bend {
    coeff: [f64; 3],
    axis: DVec3,
    turn: DVec3,
    weight: f64,
}

struct Rod {
    lengths: Vec<f64>,
    inv_mass: Vec<f64>,
    radius: Vec<f64>,
    prev: Vec<DVec3>,
    bends: Vec<Bend>,
    factor: Vec<[f64; 3]>,
    stretch: Vec<[f64; 3]>,
    rhs: Vec<DVec3>,
}

impl Rod {
    fn new(s: &Strand, sim: &Simulation) -> Result<Self> {
        let stiffness = s.guide.stiffness.unwrap_or(sim.stiffness);
        let rigidity = 9810. * (1000. * stiffness).powi(3);
        let n = s.rest.len();
        let lengths: Vec<_> = s.rest.windows(2).map(|p| p[0].distance(p[1])).collect();
        let mut fixed = vec![false; n];
        fixed[0] = true;
        for &i in &s.guide.pins {
            fixed[i] = true;
        }
        let mut start = 0;
        for end in 1..n {
            if fixed[end] {
                let arc = lengths[start..end].iter().sum::<f64>();
                if arc - s.rest[start].distance(s.rest[end]) <= 1e-10 * arc {
                    fixed[start..end].fill(true);
                }
                start = end;
            }
        }
        let mut a = vec![[0.; 3]; n];
        let mut inv_mass = vec![0.; n];
        let mut bends = Vec::with_capacity(n - 1);
        let mut last = DVec3::ZERO;
        a[0][0] = 1.;
        for i in 1..n {
            let l = lengths[i - 1];
            let mass = 0.5 * (l + lengths.get(i).copied().unwrap_or(0.));
            if fixed[i] {
                a[i][0] = 1.;
            } else {
                inv_mass[i] = 1. / mass;
                a[i][0] += mass;
            }
            let t = (s.rest[i] - s.rest[i - 1]) / l;
            let back = if i == 1 { 0. } else { 1. / lengths[i - 2] };
            let dual = if i == 1 {
                l / 2.
            } else {
                (lengths[i - 2] + l) / 2.
            };
            let weight = DT * DT * rigidity / dual;
            let mut coeff = [1. / l, -1. / l - back, back];
            for j in 0..i.min(3) {
                if fixed[i - j] {
                    coeff[j] = 0.;
                }
            }
            for j in 0..i.min(3) {
                for k in j..i.min(3) {
                    a[i - j][k - j] += weight * coeff[j] * coeff[k];
                }
            }
            bends.push(Bend {
                coeff,
                axis: (last + t).normalize_or(t),
                turn: t - last,
                weight,
            });
            last = t;
        }
        for i in 1..n {
            if i >= 3 {
                a[i][2] /= a[i - 2][0];
                a[i][1] -= a[i][2] * a[i - 1][1];
            }
            a[i][1] /= a[i - 1][0];
            let [diag, l1, l2] = a[i];
            a[i][0] = (diag - l1 * l1 - l2 * l2).sqrt();
            ensure!(
                a[i][0].is_finite() && a[i][0] > 0.,
                "ill-conditioned guide {}",
                s.name
            );
        }
        let mut radius: Vec<_> = s
            .guide
            .path
            .iter()
            .map(|p| f64::from(p[4]) * sim.radius_scale)
            .collect();
        radius[0] = 0.;
        Ok(Self {
            lengths,
            inv_mass,
            radius,
            prev: s.x.clone(),
            bends,
            factor: a,
            stretch: vec![[0.; 3]; n - 1],
            rhs: vec![DVec3::ZERO; n],
        })
    }

    fn predict(&mut self, x: &mut [DVec3], sim: &Simulation) {
        let b = &mut self.rhs;
        for i in 1..x.len() {
            if self.inv_mass[i] == 0. {
                b[i] = DVec3::ZERO;
                continue;
            }
            b[i] = ((x[i] - self.prev[i]) * (1. - sim.damping) + sim.acceleration * DT * DT)
                / self.inv_mass[i];
        }
        let mut last = DVec3::ZERO;
        for (j, bend) in self.bends.iter().enumerate() {
            let i = j + 1;
            let t = (x[i] - x[i - 1]) / self.lengths[j];
            let target = if i == 1 {
                bend.turn
            } else {
                let axis = (last + t).normalize_or(bend.axis);
                DQuat::from_rotation_arc(bend.axis, axis) * bend.turn
            };
            let force = (target - (t - last)) * bend.weight;
            for k in 0..i.min(3) {
                b[i - k] += bend.coeff[k] * force;
            }
            last = t;
        }
        self.prev.copy_from_slice(x);
        for i in 1..x.len() {
            let [d, l1, l2] = self.factor[i];
            b[i] = (b[i] - l1 * b[i - 1] - l2 * b[i.saturating_sub(2)]) / d;
        }
        for i in (1..x.len()).rev() {
            let mut v = b[i];
            for j in 1..(x.len() - i).min(3) {
                v -= self.factor[i + j][j] * b[i + j];
            }
            b[i] = v / self.factor[i][0];
            x[i] += b[i];
        }
    }

    fn constrain(&mut self, x: &mut [DVec3]) {
        let mut previous = DVec3::ZERO;
        for (i, &len) in self.lengths.iter().enumerate() {
            let d = x[i + 1] - x[i];
            let t = d.normalize_or_zero();
            let mut diag = self.inv_mass[i] + self.inv_mass[i + 1];
            let mut error = d.length() - len;
            let off = -previous.dot(t) * self.inv_mass[i];
            if i > 0 {
                let [den, _, q] = self.stretch[i - 1];
                diag -= off * off / den;
                error -= off * q / den;
            }
            self.stretch[i] = if diag > 1e-12 * (self.inv_mass[i] + self.inv_mass[i + 1]) {
                [diag, off, error]
            } else {
                [1., 0., 0.]
            };
            self.rhs[i + 1] = t;
            previous = t;
        }
        let mut carry = 0.;
        for i in (0..self.lengths.len()).rev() {
            let [diag, off, error] = self.stretch[i];
            let impulse = (error - carry) / diag;
            let shift = self.rhs[i + 1] * impulse;
            x[i] += self.inv_mass[i] * shift;
            x[i + 1] -= self.inv_mass[i + 1] * shift;
            carry = off * impulse;
        }
    }

    fn midpoints(&self, x: &[DVec3]) -> (Vec<DVec3>, Vec<f64>) {
        let points = x.windows(2).map(|p| p[0].midpoint(p[1])).collect();
        let r = self
            .radius
            .windows(2)
            .map(|v| (v[0] + v[1]) * 0.5)
            .collect();
        (points, r)
    }

    fn collide(&mut self, x: &mut [DVec3], env: &Environment, friction: f64) {
        for (i, p) in x.windows(2).enumerate() {
            let a = self.inv_mass[i];
            let b = self.inv_mass[i + 1];
            self.rhs[i + 1] = DVec3::ZERO;
            if a + b == 0. {
                continue;
            }
            let mid = p[0].midpoint(p[1]);
            let old = self.prev[i].midpoint(self.prev[i + 1]);
            let mut probe = [mid];
            env.project(
                &mut probe,
                &[old],
                &[1.],
                &[(self.radius[i] + self.radius[i + 1]) * 0.5],
                friction,
            );
            self.rhs[i + 1] = 2. * (probe[0] - mid) / (a + b);
        }
        for (i, shift) in self.rhs[1..].iter().enumerate() {
            x[i] += self.inv_mass[i] * shift;
            x[i + 1] += self.inv_mass[i + 1] * shift;
        }
        env.project(x, &self.prev, &self.inv_mass, &self.radius, friction);
    }
}

#[derive(Clone, Copy)]
struct Span {
    rod: usize,
    i: usize,
    min: DVec3,
    max: DVec3,
}

fn closest(u: DVec3, v: DVec3, r: DVec3, gap: f64, du: f64, dv: f64) -> (f64, f64) {
    let a = u.length_squared() - du * du;
    let b = -u.dot(v) - du * dv;
    let c = v.length_squared() - dv * dv;
    let d = u.dot(r) - gap * du;
    let e = -v.dot(r) - gap * dv;
    let det = a * c - b * b;
    if a > 0. && det > 1e-12 * a * c {
        let t = (b * e - c * d) / det;
        let s = (b * d - a * e) / det;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s) {
            return (t, s);
        }
    }
    let clamp = |p: f64, q: f64| {
        if p > 0. {
            (-q / p).clamp(0., 1.)
        } else {
            if p + 2. * q < 0. { 1. } else { 0. }
        }
    };
    let mut best = (0., 0.);
    let mut min = f64::INFINITY;
    for (t, s) in [
        (0., clamp(c, e)),
        (1., clamp(c, e + b)),
        (clamp(a, d), 0.),
        (clamp(a, d + b), 1.),
    ] {
        let value = t * (a * t + 2. * (b * s + d)) + s * (c * s + 2. * e);
        if value < min {
            min = value;
            best = (t, s);
        }
    }
    best
}

struct Hit {
    t: f64,
    u: f64,
    delta: DVec3,
    normal: DVec3,
    depth: f64,
}

impl Span {
    fn hit(self, other: Span, rods: &[Rod], s: &[Strand]) -> Option<Hit> {
        let p = &s[self.rod].x[self.i..];
        let q = &s[other.rod].x[other.i..];
        let a = p[1] - p[0];
        let b = q[1] - q[0];
        let r = &rods[self.rod].radius[self.i..];
        let z = &rods[other.rod].radius[other.i..];
        let (t, u) = closest(a, b, p[0] - q[0], r[0] + z[0], r[1] - r[0], z[1] - z[0]);
        let delta = p[0].lerp(p[1], t) - q[0].lerp(q[1], u);
        let gap = self.radius(rods, t) + other.radius(rods, u);
        if gap <= 0. || delta.length_squared() > (gap + 1e-6).powi(2) {
            return None;
        }
        let old = self.old(rods, t) - other.old(rods, u);
        let normal = delta
            .try_normalize()
            .or_else(|| old.try_normalize())
            .or_else(|| a.cross(b).try_normalize())
            .unwrap_or_else(|| a.normalize_or(DVec3::X).any_orthonormal_vector());
        Some(Hit {
            t,
            u,
            delta,
            normal,
            depth: (gap - delta.length()).max(0.),
        })
    }
    fn radius(self, rods: &[Rod], t: f64) -> f64 {
        let r = &rods[self.rod].radius[self.i..];
        (1. - t) * r[0] + t * r[1]
    }
    fn old(self, rods: &[Rod], t: f64) -> DVec3 {
        let p = &rods[self.rod].prev[self.i..];
        p[0].lerp(p[1], t)
    }
    fn weight(self, rods: &[Rod], t: f64) -> f64 {
        let w = &rods[self.rod].inv_mass[self.i..];
        (1. - t).powi(2) * w[0] + t * t * w[1]
    }
    fn push(self, rods: &[Rod], s: &mut [Strand], t: f64, v: DVec3) {
        let w = &rods[self.rod].inv_mass[self.i..];
        s[self.rod].x[self.i] += (1. - t) * w[0] * v;
        s[self.rod].x[self.i + 1] += t * w[1] * v;
    }
}

fn contacts(
    s: &mut [Strand],
    rods: &[Rod],
    friction: f64,
    measure: bool,
    budget: &mut usize,
) -> Result<()> {
    if s.len() < 2 {
        return Ok(());
    }
    let mut spans = Vec::new();
    for (rod, strand) in s.iter().enumerate() {
        for (i, p) in strand.x.windows(2).enumerate() {
            let r = rods[rod].radius[i].max(rods[rod].radius[i + 1]);
            spans.push(Span {
                rod,
                i,
                min: p[0].min(p[1]) - r,
                max: p[0].max(p[1]) + r,
            });
        }
    }
    spans.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    for (idx, &a) in spans.iter().enumerate() {
        for &b in &spans[idx + 1..] {
            if b.min.x > a.max.x {
                break;
            }
            *budget = budget
                .checked_sub(1)
                .ok_or_else(|| anyhow::anyhow!("guide contact budget exceeded"))?;
            if a.rod == b.rod || a.min.cmpgt(b.max).any() || b.min.cmpgt(a.max).any() {
                continue;
            }
            let Some(h) = a.hit(b, rods, s) else { continue };
            if measure {
                for j in [a.rod, b.rod] {
                    let stats = &mut s[j].stats;
                    stats.guide_contacts += 1;
                    stats.max_overlap_mm = stats.max_overlap_mm.max(h.depth);
                }
            } else if h.depth > 0. {
                let w = a.weight(rods, h.t) + b.weight(rods, h.u);
                if w > 1e-12 {
                    let travel = h.delta - (a.old(rods, h.t) - b.old(rods, h.u));
                    let slip = travel
                        .reject_from_normalized(h.normal)
                        .clamp_length_max(friction * h.depth);
                    let v = (h.depth * h.normal - slip) / w;
                    a.push(rods, s, h.t, v);
                    b.push(rods, s, h.u, -v);
                }
            }
        }
    }
    Ok(())
}

fn project(
    s: &mut [Strand],
    rods: &mut [Rod],
    sim: &Simulation,
    env: &Environment,
    budget: &mut usize,
) -> Result<()> {
    for (r, g) in rods.iter_mut().zip(s.iter_mut()) {
        r.constrain(&mut g.x);
    }
    if sim.radius_scale > 0. {
        contacts(s, rods, sim.friction, false, budget)?;
    }
    if !sim.obstacles.is_empty() {
        for (r, g) in rods.iter_mut().zip(s.iter_mut()) {
            r.collide(&mut g.x, env, sim.friction);
        }
    }
    Ok(())
}

pub(super) fn settle(s: &mut [Strand], sim: &Simulation, env: &Environment) -> Result<()> {
    let mut rods = s
        .iter()
        .map(|guide| Rod::new(guide, sim))
        .collect::<Result<Vec<_>>>()?;
    let mut budget = 160_000_000usize;
    let mut quiet = 0;
    for step in 1..=sim.steps {
        for (r, g) in rods.iter_mut().zip(s.iter_mut()) {
            r.predict(&mut g.x, sim);
        }
        for _ in 0..8 {
            project(s, &mut rods, sim, env, &mut budget)?;
        }
        let mut max_step: f64 = 0.;
        for (r, g) in rods.iter().zip(s.iter_mut()) {
            let change =
                g.x.iter()
                    .zip(&r.prev)
                    .map(|(a, b)| a.distance(*b))
                    .fold(0., f64::max);
            ensure!(
                g.x.iter().all(|v| v.is_finite()),
                "non-finite guide {}",
                g.name
            );
            g.stats.steps = step;
            g.stats.last_step_mm = change;
            max_step = max_step.max(change);
        }
        quiet = if max_step < TOL { quiet + 1 } else { 0 };
        if quiet >= 4 {
            break;
        }
    }
    for _ in 0..64 {
        for (r, g) in rods.iter_mut().zip(s.iter_mut()) {
            r.prev.copy_from_slice(&g.x);
        }
        project(s, &mut rods, sim, env, &mut budget)?;
        if rods
            .iter()
            .zip(s.iter())
            .all(|(r, g)| g.x.iter().zip(&r.prev).all(|(a, b)| a.distance(*b) < 1e-5))
        {
            break;
        }
    }
    if sim.radius_scale > 0. {
        contacts(s, &rods, sim.friction, true, &mut budget)?;
    }
    for (r, g) in rods.iter().zip(s.iter_mut()) {
        ensure!(
            g.x.iter().all(|p| p.is_finite()),
            "non-finite guide {}",
            g.name
        );
        if !sim.obstacles.is_empty() {
            let (mid, radii) = r.midpoints(&g.x);
            g.stats.midpoint_penetration_mm = env.measure(&mid, &radii)["max_penetration_mm"]
                .as_f64()
                .unwrap();
        }
        g.stats.converged = quiet >= 4
            && g.stats.max_overlap_mm <= TOL
            && g.stats.midpoint_penetration_mm <= TOL
            && g.x
                .windows(2)
                .zip(&r.lengths)
                .all(|(p, len)| (p[0].distance(p[1]) - len).abs() <= TOL)
            && (sim.obstacles.is_empty()
                || env.measure(&g.x[1..], &r.radius[1..])["max_penetration_mm"]
                    .as_f64()
                    .unwrap()
                    <= TOL);
    }
    Ok(())
}
