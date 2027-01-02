#[path = "pattern.rs"]
pub mod pattern;
use crate::collider::{Environment, Obstacle};
struct Facet {
    lengths: [f64; 3],
    cut: [f64; 3],
    compliance: [f64; 3],
    bend: f64,
}
use crate::{
    binding::{self, Binding},
    contact::Contacts,
    mesh::{CLAY, Deformation, Mesh},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    node: usize,
    #[schemars(with = "[f64; 3]")]
    to: DVec3,
}
#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    a: usize,
    b: usize,
    length: Option<f64>,
    compliance: Option<f64>,
    #[serde(default)]
    cable: bool,
}
#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Surface {
    name: String,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settle {
    #[schemars(with = "Vec<[f64; 3]>")]
    points: Vec<DVec3>,
    #[schemars(with = "Vec<[f64; 3]>")]
    rest: Vec<DVec3>,
    triangles: Vec<[usize; 3]>,
    links: Vec<Link>,
    pins: Vec<usize>,
    targets: Vec<Target>,
    rigid: Vec<Vec<usize>>,
    contacts: Contacts,
    #[serde(skip)]
    facets: Vec<Facet>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    obstacles: Vec<Obstacle>,
    bindings: Vec<Binding>,
    surface: Option<Surface>,
    masses: Vec<f64>,
    radii: Vec<f64>,
    density: f64,
    stretch: f64,
    bend: f64,
    memory: f64,
    #[schemars(with = "[f64; 3]")]
    gravity: DVec3,
    damping: f64,
    dt: f64,
    steps: usize,
    ramp: Option<usize>,
    iterations: usize,
    max_penetration: Option<f64>,
    max_error: Option<f64>,
    max_speed: Option<f64>,
    relax: usize,
}

impl Default for Settle {
    fn default() -> Self {
        Self {
            points: vec![],
            rest: vec![],
            triangles: vec![],
            links: vec![],
            pins: vec![],
            targets: vec![],
            rigid: vec![],
            contacts: Contacts::default(),
            facets: vec![],
            obstacles: vec![],
            bindings: vec![],
            surface: None,
            masses: vec![],
            radii: vec![],
            density: 0.32,
            stretch: 1e-5,
            bend: 1e-5,
            memory: 0.6,
            gravity: DVec3::new(0., -9810., 0.),
            damping: 12.,
            dt: 0.004,
            steps: 120,
            ramp: None,
            iterations: 5,
            max_penetration: None,
            max_error: None,
            max_speed: None,
            relax: 0,
        }
    }
}

struct Distance {
    a: usize,
    b: usize,
    length: f64,
    cut: f64,
    cable: bool,
    alpha: f64,
    lambda: f64,
}
struct Hinge {
    ids: [usize; 4],
    angle: f64,
    alpha: f64,
    lambda: f64,
}

fn edge(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

fn dihedral([a, b, c, d]: [DVec3; 4]) -> Option<(f64, [DVec3; 4])> {
    let e = b - a;
    let axis = e.try_normalize()?;
    let u = axis.cross(c - a);
    let v = (d - a).cross(axis);
    let angle = axis.dot(u.cross(v)).atan2(u.dot(v));
    if u.length_squared().min(v.length_squared()) < 1e-16 {
        return None;
    }
    let gc = -u / u.length_squared();
    let gd = -v / v.length_squared();
    let gb = -((c - a).dot(e) * gc + (d - a).dot(e) * gd) / e.length_squared();
    Some((angle, [-gb - gc - gd, gb, gc, gd]))
}
impl Hinge {
    fn solve(&mut self, x: &mut [DVec3], w: &[f64]) {
        let Some((angle, g)) = dihedral(self.ids.map(|i| x[i])) else {
            return;
        };
        let denom = self
            .ids
            .iter()
            .zip(g)
            .map(|(&i, v)| w[i] * v.length_squared())
            .sum::<f64>();
        if denom == 0. {
            return;
        }
        let mut delta = angle - self.angle;
        if delta.abs() > std::f64::consts::PI {
            delta -= delta.signum() * std::f64::consts::TAU;
        }
        let dl = (-delta - self.alpha * self.lambda) / (denom + self.alpha);
        self.lambda += dl;
        for (i, v) in self.ids.into_iter().zip(g) {
            x[i] += v * (w[i] * dl);
        }
    }
}
impl Distance {
    fn solve(&mut self, x: &mut [DVec3], w: &[f64], phase: f64) {
        let (a, b) = (self.a, self.b);
        let d = x[a] - x[b];
        let len = d.length();
        if len < 1e-12 || w[a] + w[b] == 0. {
            return;
        }
        let target = self.length + (self.cut - self.length) * (1. - phase);
        let dl = (target - len - self.alpha * self.lambda) / (w[a] + w[b] + self.alpha);
        let dl = if self.cable { dl.min(-self.lambda) } else { dl };
        self.lambda += dl;
        let change = d * (dl / len);
        x[a] += change * w[a];
        x[b] -= change * w[b];
    }
}

struct State {
    masses: Vec<f64>,
    w: Vec<f64>,
    radii: Vec<f64>,
    distances: Vec<Distance>,
    hinges: Vec<Hinge>,
    excluded: BTreeSet<(usize, usize)>,
}
struct Outcome {
    x: Vec<DVec3>,
    masses: Vec<f64>,
    report: Value,
    error: f64,
}

impl Settle {
    pub(crate) fn drape(
        mut self,
        parts: &Objects,
        mesh: &mut Mesh,
        pins: BTreeSet<usize>,
    ) -> Result<Deformation> {
        self.points = mesh.p.iter().map(|p| p.as_dvec3()).collect();
        self.triangles = mesh.f.iter().map(|t| t.map(|i| i as usize)).collect();
        self.pins = pins.into_iter().collect();
        let result = self.solve_in(&Environment::build(parts, &self.obstacles)?)?;
        let mut summary = Deformation {
            max_error_mm: result.error,
            simulations: vec![result.report],
            ..Deformation::default()
        };
        for (point, x) in mesh.p.iter_mut().zip(result.x) {
            let moved = point.distance(x.as_vec3());
            if moved > 0. {
                summary.changed_vertices += 1;
                summary.max_move_mm = summary.max_move_mm.max(moved);
            }
            *point = x.as_vec3();
        }
        mesh.check()?;
        Ok(summary)
    }

    fn prepare(&self) -> Result<State> {
        let n = self.points.len();
        ensure!(
            n > 0 && n <= u32::MAX as usize && self.points.iter().all(|p| p.is_finite()),
            "invalid points"
        );
        for len in [self.rest.len(), self.masses.len(), self.radii.len()] {
            ensure!(
                len == 0 || len == n,
                "rest, masses and radii must match points"
            );
        }
        ensure!(
            self.steps > 0
                && self.iterations > 0
                && self.ramp.unwrap_or(0) <= self.steps
                && self.relax <= self.steps
                && (1e-7..=1.).contains(&self.dt)
                && self
                    .steps
                    .checked_mul(self.iterations)
                    .is_some_and(|s| s <= 1_000_000),
            "invalid time or iteration settings"
        );
        ensure!(
            self.gravity.is_finite()
                && self.density.is_finite()
                && self.density > 0.
                && (0.0..=1.).contains(&self.memory)
                && [
                    self.stretch,
                    self.bend,
                    self.damping,
                    self.max_error.unwrap_or(0.),
                    self.max_speed.unwrap_or(0.),
                    self.max_penetration.unwrap_or(0.)
                ]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.),
            "invalid material or tolerance"
        );
        self.contacts.validate()?;
        let rest = if self.rest.is_empty() {
            &self.points
        } else {
            &self.rest
        };
        ensure!(rest.iter().all(|p| p.is_finite()), "invalid rest position");
        let mut masses = vec![0.; n];
        let mut radii = self.radii.clone();
        radii.resize(n, 0.);
        ensure!(
            radii.iter().all(|r| r.is_finite() && *r >= 0.),
            "invalid radii"
        );
        let mut excluded = BTreeSet::new();
        let mut edges = BTreeMap::new();
        let mut hinges = Vec::new();
        let mut distances: Vec<Distance> = Vec::new();
        let dt2 = self.dt * self.dt;
        let mut faces = BTreeSet::new();
        for (face, &tri) in self.triangles.iter().enumerate() {
            let facet = self.facets.get(face);
            let mut sorted = tri;
            sorted.sort_unstable();
            ensure!(
                sorted[2] < n && faces.insert(sorted),
                "invalid or duplicate triangle {tri:?}"
            );
            let [a, b, c] = tri.map(|i| rest[i]);
            let area = (b - a).cross(c - a).length() * 0.5;
            let [p, q, r] = tri.map(|i| self.points[i]);
            ensure!(
                area > 1e-10 && (q - p).cross(r - p).length() > 1e-10,
                "degenerate triangle {tri:?}"
            );
            for i in tri {
                masses[i] += area * self.density / 3e6;
            }
            for (side, [a, b, c]) in [
                [tri[0], tri[1], tri[2]],
                [tri[1], tri[2], tri[0]],
                [tri[2], tri[0], tri[1]],
            ]
            .into_iter()
            .enumerate()
            {
                let key = edge(a, b);
                let bend = facet.map_or(self.bend, |f| f.bend);
                let length = facet.map_or_else(|| rest[a].distance(rest[b]), |f| f.lengths[side]);
                let cut = facet.map_or(length, |f| f.cut[side]);
                let alpha = facet.map_or(self.stretch, |f| f.compliance[side]) / dt2;
                if let Some(prev) = edges.insert(key, Some((a, b, c, distances.len(), bend))) {
                    let (i, j, d, index, other_bend) = prev.context("nonmanifold proxy edge")?;
                    ensure!(
                        a == j && i == b,
                        "inconsistent triangle winding on edge {a},{b}"
                    );
                    edges.insert(key, None);
                    if facet.is_some() {
                        let d = &mut distances[index];
                        d.length = (length + d.length) * 0.5;
                        d.cut = (cut + d.cut) * 0.5;
                        d.alpha = (alpha + d.alpha) * 0.5;
                    }
                    let ids = [i, j, d, c];
                    let (angle, _) = dihedral(ids.map(|i| rest[i])).context("invalid hinge")?;
                    hinges.push(Hinge {
                        ids,
                        angle: if facet.is_some() {
                            0.
                        } else {
                            angle * self.memory
                        },
                        alpha: (bend + other_bend) * 0.5 / dt2,
                        lambda: 0.,
                    });
                } else {
                    excluded.insert(key);
                    distances.push(Distance {
                        a,
                        b,
                        length,
                        cut,
                        cable: false,
                        alpha,
                        lambda: 0.,
                    });
                }
            }
        }
        for l in &self.links {
            let (a, b) = (l.a, l.b);
            ensure!(a < n && b < n && a != b, "invalid link {a},{b}");
            let length = l.length.unwrap_or_else(|| rest[a].distance(rest[b]));
            let alpha = l.compliance.unwrap_or(self.stretch) / dt2;
            ensure!(
                length.is_finite() && length >= 0. && alpha.is_finite() && alpha >= 0.,
                "invalid link length or compliance"
            );
            excluded.insert(edge(a, b));
            distances.push(Distance {
                a,
                b,
                length,
                cut: length,
                cable: l.cable,
                alpha,
                lambda: 0.,
            });
        }
        if !self.masses.is_empty() {
            masses.clone_from(&self.masses)
        } else {
            for m in &mut masses {
                if *m == 0. {
                    *m = 0.001;
                }
            }
        }
        ensure!(
            masses
                .iter()
                .all(|m| *m > 0. && m.is_finite() && m.recip().is_finite()),
            "invalid masses"
        );
        let mut w: Vec<_> = masses.iter().map(|m| m.recip()).collect();
        for t in &self.targets {
            ensure!(t.to.is_finite(), "invalid target");
        }
        let mut used = BTreeSet::new();
        for &i in self.pins.iter().chain(self.targets.iter().map(|t| &t.node)) {
            ensure!(i < n && used.insert(i), "invalid or duplicate pin {i}");
            w[i] = 0.;
        }
        for ids in &self.rigid {
            ensure!(
                ids.len() >= 3 && ids.iter().all(|&i| i < n && used.insert(i)),
                "rigid nodes must be unique, unpinned and in bounds"
            );
            let p = self.points[ids[0]];
            let a = ids
                .iter()
                .map(|&i| self.points[i] - p)
                .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
                .unwrap();
            ensure!(
                ids.iter()
                    .any(|&i| a.cross(self.points[i] - p).length() > 1e-9),
                "collinear rigid cluster"
            );
            if self.contacts.self_distance > 0. {
                for (j, &a) in ids.iter().enumerate() {
                    for &b in &ids[..j] {
                        excluded.insert(edge(a, b));
                    }
                }
            }
        }
        Ok(State {
            masses,
            w,
            radii,
            distances,
            hinges,
            excluded,
        })
    }

    fn solve(&self) -> Result<Outcome> {
        ensure!(
            self.obstacles.is_empty(),
            "mesh obstacles require a project, use settle in an edit"
        );
        self.solve_in(&Environment::default())
    }
    fn solve_in(&self, env: &Environment) -> Result<Outcome> {
        let State {
            masses,
            w,
            radii,
            mut distances,
            mut hinges,
            excluded,
        } = self.prepare()?;
        let mut x = self.points.clone();
        let mut prev = x.clone();
        let mut v = vec![DVec3::ZERO; x.len()];
        let decay = (-self.damping * self.dt).exp();
        let ramp = self.ramp.unwrap_or(self.steps / 3);
        let phase = |k: usize| {
            if ramp == 0 {
                1.
            } else {
                k.min(ramp) as f64 / ramp as f64
            }
        };
        for k in 1..=self.steps {
            prev.copy_from_slice(&x);
            let decay = if k > self.steps - self.relax {
                0.
            } else {
                decay
            };
            for (i, p) in x.iter_mut().enumerate() {
                if w[i] > 0. {
                    *p += (v[i] * decay + self.gravity * self.dt) * self.dt;
                }
            }
            for t in &self.targets {
                x[t.node] = self.points[t.node].lerp(t.to, phase(k));
            }
            for d in &mut distances {
                d.lambda = 0.;
            }
            for h in &mut hinges {
                h.lambda = 0.;
            }
            let progress = phase(k);
            for pass in 0..self.iterations {
                if pass % 2 == 0 {
                    for h in &mut hinges {
                        h.solve(&mut x, &w);
                    }
                    for d in &mut distances {
                        d.solve(&mut x, &w, progress);
                    }
                } else {
                    for h in hinges.iter_mut().rev() {
                        h.solve(&mut x, &w);
                    }
                    for d in distances.iter_mut().rev() {
                        d.solve(&mut x, &w, progress);
                    }
                }
                self.contacts
                    .project(&mut x, &prev, &w, &radii, &excluded, phase(k), phase(k - 1));
                env.project(&mut x, &prev, &w, &radii, self.contacts.friction);
                for cluster in &self.rigid {
                    let (rot, t) = binding::fit(&self.points, &x, cluster, &masses);
                    for &i in cluster {
                        x[i] = rot * self.points[i] + t;
                    }
                }
            }
            for (i, p) in x.iter().enumerate() {
                v[i] = (*p - prev[i]) / self.dt;
                ensure!(
                    v[i].length_squared().is_finite(),
                    "nonfinite velocity at node {i}, step {k}"
                );
            }
        }
        let contact = self.contacts.worst_contact(&x, &radii, &excluded, 1.);
        let mut penetration = contact.map_or(0., |c| c.3);
        let mut worst_contact=contact.map(|(i,c,j,depth)|json!({"node":i,"collider":c,"other_node":j,"pinned":w[i]==0.,"depth_mm":depth}));
        let environment = env.measure(&x, &radii);
        if let Some(depth) = environment["max_penetration_mm"]
            .as_f64()
            .filter(|d| *d > penetration)
        {
            penetration = depth;
            worst_contact = Some(environment["worst_contact"].clone());
        }
        let mut error = 0_f64;
        let mut strain = 0_f64;
        let mut worst = None;
        for d in &distances {
            let diff = x[d.a].distance(x[d.b]) - d.length;
            let e = if d.cable { diff.max(0.) } else { diff.abs() };
            if e > error {
                error = e;
                worst = Some([d.a, d.b]);
            }
            if d.length > 1e-8 {
                strain = strain.max(e / d.length);
            }
        }
        let (fastest, speed) = v
            .iter()
            .enumerate()
            .map(|(i, p)| (i, p.length()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        ensure!(
            self.max_speed.is_none_or(|limit| speed <= limit),
            "residual speed {speed} mm/s at node {fastest} exceeds tolerance"
        );
        let rms_speed = (v.iter().map(|v| v.length_squared()).sum::<f64>() / v.len() as f64).sqrt();
        let travel = x
            .iter()
            .zip(&self.points)
            .map(|(a, b)| a.distance(*b))
            .fold(0., f64::max);
        ensure!(
            self.max_penetration.is_none_or(|lim| penetration <= lim),
            "proxy penetration {penetration} mm at {worst_contact:?} exceeds tolerance"
        );
        ensure!(
            self.max_error.is_none_or(|lim| error <= lim),
            "distance error {error} mm at {worst:?} exceeds tolerance"
        );
        let report = json!({"environment":environment,"nodes":x.len(),"mass_kg":masses.iter().sum::<f64>(),"distances":distances.len(),"hinges":hinges.len(),"rigid_clusters":self.rigid.len(),"max_move_mm":travel,"max_speed_mm_s":speed,"rms_speed_mm_s":rms_speed,"fastest_node":fastest,"worst_contact":worst_contact,"max_penetration_mm":penetration,"max_error_mm":error,"worst_edge":worst,"max_strain":strain,"seconds":self.dt*self.steps as f64});
        Ok(Outcome {
            x,
            masses,
            report,
            error,
        })
    }
    pub fn simulate(&self, positions: bool) -> Result<Value> {
        let Outcome { x, mut report, .. } = self.solve()?;
        if positions {
            report["positions_mm"] = json!(x);
        }
        Ok(report)
    }
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            !self.bindings.is_empty() || self.surface.is_some(),
            "settle requires bindings or surface"
        );
        let result = self.solve_in(&Environment::build(parts, &self.obstacles)?)?;
        let mut summary = if self.bindings.is_empty() {
            Deformation::default()
        } else {
            binding::transfer(
                &self.bindings,
                parts,
                &self.points,
                &result.x,
                &self.rigid,
                &result.masses,
            )?
        };
        if let Some(s) = &self.surface {
            ensure!(
                !s.name.is_empty() && !parts.contains_key(&s.name),
                "invalid or duplicate surface name"
            );
            let n = result.x.len();
            let m = Mesh {
                p: result.x.iter().map(|p| p.as_vec3()).collect(),
                f: self.triangles.iter().map(|t| t.map(|i| i as u32)).collect(),
                mask: vec![0.; n],
                colors: vec![s.color.unwrap_or(CLAY); n],
                ..Mesh::default()
            };
            m.check()?;
            for &tri in &m.f {
                let [a, b, c] = tri.map(|i| m.p[i as usize]);
                ensure!(
                    (b - a).cross(c - a).length_squared() > 1e-16,
                    "collapsed surface face"
                );
            }
            crate::crossings::Guard::check_result(&m)?;
            parts.insert(s.name.clone(), m);
        }
        summary.max_error_mm = result.error;
        summary.simulations.push(result.report);
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model(spec: Value) -> Settle {
        serde_json::from_value(spec).unwrap()
    }

    #[test]
    fn signed_hinge_gradient() {
        let points = [
            DVec3::new(-3., -0.4, 0.),
            DVec3::new(5., 0.7, 1.),
            DVec3::new(1., 4., 5.),
            DVec3::new(-5., -2., 0.5),
        ];
        let (a, g) = dihedral(points).unwrap();
        for i in 0..4 {
            for j in 0..3 {
                let mut p = points;
                p[i][j] += 1e-6;
                let derivative = (dihedral(p).unwrap().0 - a) * 1e6;
                assert!((derivative - g[i][j]).abs() < 1e-6);
            }
        }
    }
    #[test]
    fn compliant_link_matches_static_extension() {
        for steps in [500, 1000] {
            let m = model(
                json!({"points":[[0,0,0],[0,-100,0]],"pins":[0],"masses":[1,0.1],"links":[{"a":0,"b":1,"compliance":0.01}],"steps":steps,"dt":2./steps as f64,"iterations":3}),
            );
            let s = m.solve().unwrap();
            assert!((s.x[1].y + 109.81).abs() < 0.001);
            assert_eq!(s.x[0], DVec3::ZERO);
        }
    }
    #[test]
    fn two_panels_sew_and_fall() {
        let m = model(
            json!({"points":[[0,0,0],[10,0,0],[0,0,20],[12,0,0],[22,0,0],[22,0,20]],
            "triangles":[[0,1,2],[3,4,5]],"links":[{"a":1,"b":3,"length":0,"compliance":0}],
            "pins":[0,4],"steps":300}),
        );
        let s = m.solve().unwrap();
        assert!(s.x[1].distance(s.x[3]) < 0.5);
        assert!(s.x[2].y < -15. && s.x[5].y < -15.);
    }
    #[test]
    fn load_moves_a_suspended_frame_and_keeps_its_shape() {
        let m = model(
            json!({"points":[[0,0,0],[0,-10,0],[-10,-20,0],[10,-20,0]],"rigid":[[1,2,3]],"masses":[1,0.1,0.1,0.1],
            "links":[{"a":0,"b":1,"compliance":0.001}],"pins":[0],"steps":500}),
        );
        let s = m.solve().unwrap();
        assert!((s.x[1].y + 12.943).abs() < 0.1);
        assert!((s.x[2].distance(s.x[3]) - 20.).abs() < 1e-8);
    }
    #[test]
    fn rejects_invalid_proxies_and_infeasible_tolerance() {
        for spec in [
            json!({"pins":[4]}),
            json!({"targets":[{"node":0,"to":[1,2,3]}],"pins":[0]}),
            json!({"rigid":[[1,1,0]]}),
            json!({"triangles":[[0,1,3]]}),
            json!({"triangles":[[0,1,2],[2,1,0]]}),
            json!({"radii":[0]}),
            json!({"dt":0}),
            json!({"steps":0}),
            json!({"links":[{"a":1,"b":2,"length":-1}]}),
            json!({"pins":[0],"contacts":{"colliders":[{"a":[0,0,0],"radius":1}]},"max_penetration":0}),
        ] {
            let mut m = model(spec);
            m.points = vec![DVec3::ZERO, DVec3::X, DVec3::Y];
            assert!(m.solve().is_err());
        }
    }
}

#[cfg(test)]
mod convergence {
    use super::*;
    #[test]
    fn slack_tether_does_not_push() {
        let m:Settle=serde_json::from_value(json!({"points":[[0,0,0],[1,0,0]],"pins":[0],"gravity":[0,0,0],"links":[{"a":0,"b":1,"length":2,"cable":true}],"max_error":0,"max_speed":0})).unwrap();
        assert_eq!(m.solve().unwrap().x, m.points);
    }

    #[test]
    fn overconstrained_chain_does_not_alternate() {
        let mut m:Settle=serde_json::from_value(json!({"points":[[0,0,0],[1,0,0],[3,0,0]],"pins":[0,2],"gravity":[0,0,0],"links":[{"a":0,"b":1,"length":1},{"a":1,"b":2,"length":1}],"max_speed":0.01,"relax":20})).unwrap();
        let s = m.solve().unwrap();
        assert!(s.error > 0.49);
        m.steps += 1;
        assert!(s.x[1].distance(m.solve().unwrap().x[1]) < 1e-8);
        m.max_error = Some(0.25);
        assert!(m.solve().is_err());
        m.max_error = None;
        m.steps = 1;
        m.relax = 0;
        m.gravity = DVec3::NEG_Y * 9810.;
        assert!(m.solve().is_err());
    }
}
