use crate::{
    collider::Projector,
    crossings,
    mesh::Mesh,
    scene::{self, Objects},
};
use anyhow::{Result, ensure};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const EPS: f64 = 1e-5;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relations {
    checks: Vec<Check>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Copy, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Separate,
    Touch,
    Compress,
    Overlap,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    name: String,
    objects: Vec<String>,
    against: Vec<String>,
    mode: Mode,
    min_mm: Option<f64>,
    max_mm: Option<f64>,
    max_crossings: Option<usize>,
    #[serde(default)]
    allow_containment: bool,
}

#[derive(Clone, Copy)]
struct Bounds(DVec3, DVec3);
impl Bounds {
    fn gap(self, other: Self) -> f64 {
        (self.0 - other.1)
            .max(other.0 - self.1)
            .max(DVec3::ZERO)
            .length()
    }
    fn distance(self, p: DVec3) -> f64 {
        p.distance(p.clamp(self.0, self.1))
    }
    fn segment(a: DVec3, b: DVec3) -> Self {
        Self(a.min(b), a.max(b))
    }
}

#[derive(Clone, Copy)]
struct Witness {
    gap: f64,
    p: DVec3,
    q: DVec3,
}
impl Default for Witness {
    fn default() -> Self {
        Self {
            gap: f64::INFINITY,
            p: DVec3::ZERO,
            q: DVec3::ZERO,
        }
    }
}
impl Witness {
    fn take(&mut self, gap: f64, p: DVec3, q: DVec3) {
        if gap < self.gap {
            *self = Self { gap, p, q };
        }
    }
    fn edges(&mut self, [a, b]: [DVec3; 2], [c, d]: [DVec3; 2]) {
        let u = b - a;
        let v = d - c;
        let n = u.cross(v);
        let denom = n.length_squared();
        if denom == 0. {
            return;
        }
        let x = (c - a).cross(v).dot(n) / denom;
        let y = (c - a).cross(u).dot(n) / denom;
        if (0.0..1.).contains(&x) && (0.0..1.).contains(&y) {
            let p = a + x * u;
            let q = c + y * v;
            self.take(p.distance(q), p, q);
        }
    }
}

pub(crate) fn closer(a: [Vec3; 3], b: [Vec3; 3], gap: f64) -> bool {
    let a = a.map(|p| p.as_dvec3());
    let b = b.map(|p| p.as_dvec3());
    let mut w = Witness::default();
    for i in 0..3 {
        for (f, p) in [(a, b[i]), (b, a[i])] {
            if crate::regions::nearest(f, p).is_some_and(|(d, _)| d < gap * gap) {
                return true;
            }
        }
        for j in 0..3 {
            w.edges([a[i], a[(i + 1) % 3]], [b[j], b[(j + 1) % 3]]);
        }
    }
    w.gap < gap
}

type Edge = [u32; 2];
struct Node {
    bounds: Bounds,
    range: std::ops::Range<usize>,
    skip: usize,
}
fn endpoints(mesh: &Mesh, edge: Edge) -> [DVec3; 2] {
    edge.map(|i| mesh.p[i as usize].as_dvec3())
}
fn tree(nodes: &mut Vec<Node>, mesh: &Mesh, edges: &mut [Edge], offset: usize) {
    let bounds = edges
        .iter()
        .map(|e| {
            let [a, b] = endpoints(mesh, *e);
            Bounds::segment(a, b)
        })
        .reduce(|a, b| Bounds(a.0.min(b.0), a.1.max(b.1)))
        .unwrap();
    let id = nodes.len();
    nodes.push(Node {
        bounds,
        range: 0..0,
        skip: 0,
    });
    if edges.len() <= 8 {
        nodes[id].range = offset..offset + edges.len();
    } else {
        let axis = (bounds.1 - bounds.0).max_position();
        let key = |e: Edge| {
            let [a, b] = endpoints(mesh, e);
            a[axis] + b[axis]
        };
        let mid = edges.len() / 2;
        edges.select_nth_unstable_by(mid, |x, y| key(*x).total_cmp(&key(*y)).then(x.cmp(y)));
        let (left, right) = edges.split_at_mut(mid);
        tree(nodes, mesh, left, offset);
        tree(nodes, mesh, right, offset + mid);
    }
    nodes[id].skip = nodes.len();
}

struct Surface<'a> {
    mesh: &'a Mesh,
    projector: Projector,
    bounds: Bounds,
    closed: bool,
    edges: Vec<Edge>,
    nodes: Vec<Node>,
}
impl<'a> Surface<'a> {
    fn new(mesh: &'a Mesh, name: &str) -> Result<Self> {
        let projector = Projector::new(mesh, name)?;
        let [lo, hi] = mesh.bounds().map(|v| v.as_dvec3());
        let mut edges = Vec::with_capacity(mesh.f.len() * 3);
        for &[a, b, c] in &mesh.f {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                edges.push([i.min(j), i.max(j)])
            }
        }
        edges.sort_unstable();
        let closed = edges.chunk_by(|a, b| a == b).all(|g| g.len() == 2);
        edges.dedup();
        let mut nodes = vec![];
        tree(&mut nodes, mesh, &mut edges, 0);
        Ok(Self {
            mesh,
            projector,
            bounds: Bounds(lo, hi),
            closed,
            edges,
            nodes,
        })
    }
    fn inside(&self, p: DVec3) -> bool {
        if !self.closed || self.bounds.distance(p) > 0. {
            return false;
        }
        let odd = |dir: DVec3| {
            let dir = dir.normalize();
            let mut q = p;
            let mut parity = false;
            while let Some(hit) = self.projector.ray(q, dir) {
                let next = hit + dir * EPS;
                if (next - q).dot(dir) < EPS * 0.5 {
                    return false;
                }
                parity = !parity;
                q = next;
            }
            parity
        };
        let a = odd(DVec3::new(1., 0.427, 0.259));
        let b = odd(DVec3::new(-0.347, 1., -0.413));
        if a == b {
            a
        } else {
            odd(DVec3::new(0.281, -0.562, 1.))
        }
    }
    fn edge_gap(&self, other: &Self, w: &mut Witness) {
        for &edge in &self.edges {
            let [a, b] = endpoints(self.mesh, edge);
            let bounds = Bounds::segment(a, b);
            let mut n = 0;
            while n < other.nodes.len() {
                let node = &other.nodes[n];
                if node.bounds.gap(bounds) >= w.gap {
                    n = node.skip;
                    continue;
                }
                n += 1;
                for &target in &other.edges[node.range.clone()] {
                    w.edges([a, b], endpoints(other.mesh, target));
                }
            }
            if w.gap <= EPS {
                return;
            }
        }
    }
    fn measure(&self, other: &Self, reverse: bool, w: &mut Witness) -> Result<(bool, bool)> {
        let mut inside = 0;
        let mut outside = false;
        let mut record = |p: DVec3, vertex: bool| -> Result<()> {
            if other.bounds.distance(p) > w.gap.max(0.) + EPS {
                outside |= vertex;
                return Ok(());
            }
            let (q, _) = other.projector.sample(p)?;
            let d = p.distance(q);
            let signed = if d <= EPS {
                0.
            } else if other.inside(p) {
                inside += 1;
                -d
            } else {
                outside |= vertex;
                d
            };
            if reverse {
                w.take(signed, q, p)
            } else {
                w.take(signed, p, q)
            }
            Ok(())
        };
        for p in &self.mesh.p {
            record(p.as_dvec3(), true)?
        }
        if other.closed && self.bounds.gap(other.bounds) <= EPS {
            for tri in &self.mesh.f {
                let [a, b, c] = tri.map(|i| self.mesh.p[i as usize].as_dvec3());
                record((a + b + c) / 3., false)?;
            }
        }
        Ok((!outside && inside > 0, !outside && inside == 0))
    }
}

fn selection<'a>(
    parts: &'a Objects,
    patterns: &[String],
    missing: &mut Vec<String>,
) -> Result<BTreeSet<&'a str>> {
    ensure!(!patterns.is_empty(), "empty contact selection");
    let mut names = BTreeSet::new();
    for p in patterns {
        let mut found = false;
        for n in parts.keys().filter(|n| scene::matches(n, p)) {
            names.insert(n.as_str());
            found = true;
        }
        if !found {
            missing.push(p.clone())
        }
    }
    Ok(names)
}

impl Check {
    fn limits(&self) -> Result<(f64, f64)> {
        let lo = self.min_mm.unwrap_or(0.);
        let hi = self.max_mm.unwrap_or(match self.mode {
            Mode::Separate => f64::INFINITY,
            Mode::Touch => 0.5,
            _ => 0.,
        });
        ensure!(
            lo.is_finite() && self.max_mm.is_none_or(f64::is_finite) && lo <= hi,
            "{}: invalid contact interval",
            self.name
        );
        match self.mode {
            Mode::Separate => ensure!(
                lo >= 0.,
                "{}: separate requires nonnegative min_mm",
                self.name
            ),
            Mode::Touch => ensure!(hi >= 0., "{}: touch needs a nonnegative max_mm", self.name),
            Mode::Compress | Mode::Overlap => ensure!(
                lo < 0. && hi <= 0.,
                "{}: specify negative min_mm and nonpositive max_mm",
                self.name
            ),
        }
        Ok((lo, hi))
    }
    fn run<'a>(
        &self,
        parts: &'a Objects,
        cache: &mut BTreeMap<&'a str, Surface<'a>>,
    ) -> Result<Value> {
        let (lo, hi) = self.limits()?;
        let mut missing = vec![];
        let sources = selection(parts, &self.objects, &mut missing)?;
        let targets = selection(parts, &self.against, &mut missing)?;
        ensure!(
            sources.is_disjoint(&targets),
            "{}: contact selections must be disjoint",
            self.name
        );
        if !missing.is_empty() {
            return Ok(json!({"name":self.name,"passed":false,"missing":missing,"results":[]}));
        }
        for &name in sources.iter().chain(&targets) {
            if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(name) {
                e.insert(Surface::new(&parts[name], name)?);
            }
        }
        let hits = crossings::crossings(parts, &self.objects, &self.against, usize::MAX)?;
        let mut results = vec![];
        let mut failed = 0;
        for &name in &sources {
            let source = &cache[name];
            let mut candidates: Vec<_> = targets
                .iter()
                .map(|&n| (source.bounds.gap(cache[n].bounds), n))
                .collect();
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut worst = Witness::default();
            let mut against = "";
            let pairs: Vec<_> = hits["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["object"] == name)
                .collect();
            let mut contained = vec![];
            let mut coincident = vec![];
            let mut tested = 0;
            for (gap, n) in candidates {
                if gap > worst.gap.max(0.) + EPS {
                    break;
                }
                tested += 1;
                let target = &cache[n];
                let mut w = Witness::default();
                let (inner, a_on) = source.measure(target, false, &mut w)?;
                let (outer, b_on) = target.measure(source, true, &mut w)?;
                if a_on && b_on && source.closed && target.closed {
                    coincident.push(n);
                }
                if (inner || outer) && !pairs.iter().any(|v| v["against"] == n) {
                    contained.push(
                        json!({"inside":if inner{name}else{n},"outside":if inner{n}else{name}}),
                    );
                }
                if w.gap > EPS {
                    if source.edges.len() < target.edges.len() {
                        source.edge_gap(target, &mut w)
                    } else {
                        let mut rev = Witness {
                            gap: w.gap,
                            p: w.q,
                            q: w.p,
                        };
                        target.edge_gap(source, &mut rev);
                        w.take(rev.gap, rev.q, rev.p);
                    }
                }
                if w.gap < worst.gap {
                    worst = w;
                    against = n
                }
            }
            let crossings: usize = pairs
                .iter()
                .map(|v| v["triangle_pairs"].as_u64().unwrap() as usize)
                .sum();
            if worst.gap > 0.
                && let Some(hit) = pairs.first()
            {
                let p: DVec3 = serde_json::from_value(hit["sample_mm"].clone())?;
                worst.take(0., p, p);
                against = hit["against"].as_str().unwrap();
            }
            let d = worst.gap;
            let delta = d.clamp(lo, hi) - d;
            let mut reasons = vec![];
            if delta.abs() > EPS {
                reasons.push("outside_interval")
            }
            if !coincident.is_empty() {
                reasons.push("coincident_solids")
            }
            if !contained.is_empty() && !self.allow_containment {
                reasons.push("contained")
            }
            if (crossings > 0 && lo >= 0.) || self.max_crossings.is_some_and(|n| crossings > n) {
                reasons.push("crossings")
            }
            if self.mode == Mode::Overlap && d >= -EPS && crossings == 0 {
                reasons.push("missing_overlap")
            }
            if !reasons.is_empty() {
                failed += 1;
            }
            results.push(json!({"object":name,"against":against,"passed":reasons.is_empty(),"reasons":reasons,
      "gap_mm":d,"delta_mm":delta,"point_mm":worst.p,"target_mm":worst.q,"crossings":crossings,
      "crossing_pairs":pairs,"containment":contained,"coincident":coincident,"tested_pairs":tested}));
        }
        let worst = results
            .iter()
            .filter(|r| r["passed"] == false)
            .max_by(|a, b| {
                a["delta_mm"]
                    .as_f64()
                    .unwrap()
                    .abs()
                    .total_cmp(&b["delta_mm"].as_f64().unwrap().abs())
            });
        Ok(
            json!({"name":self.name,"mode":self.mode,"passed":failed==0,"failed":failed,"checked":sources.len(),"missing":missing,"worst":worst,"results":results}),
        )
    }
}

impl Relations {
    pub(crate) fn minimum(&self, name: &str) -> Result<f64> {
        Ok(self
            .checks
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| anyhow::anyhow!("missing check {name}"))?
            .limits()?
            .0)
    }
    pub fn evaluate(&self, objects: &Objects) -> Result<Value> {
        ensure!(
            !self.checks.is_empty(),
            "expected at least one contact check"
        );
        let mut names = BTreeSet::new();
        let mut cache = BTreeMap::new();
        let mut checks = vec![];
        for check in &self.checks {
            ensure!(
                !check.name.trim().is_empty() && names.insert(&check.name),
                "empty or duplicate contact check name"
            );
            checks.push(check.run(objects, &mut cache)?);
        }
        let failed = checks.iter().filter(|v| v["passed"] == false).count();
        Ok(json!({"passed":failed==0,"failed":failed,"checked":checks.len(),"checks":checks}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn sphere(x: f32, radius: f32) -> Mesh {
        scene::Sphere {
            center: Vec3::X * x,
            radius,
            segments: 16,
            color: None,
        }
        .build(16)
        .unwrap()
    }
    fn suite(spec: Value) -> Relations {
        let mut check = json!({"name":"fit","objects":["a*"],"against":["b"],"mode":"separate"});
        check
            .as_object_mut()
            .unwrap()
            .extend(spec.as_object().unwrap().clone());
        serde_json::from_value(json!({"checks":[check]})).unwrap()
    }
    fn run(a: Mesh, b: Mesh, spec: Value) -> Value {
        suite(spec)
            .evaluate(&Objects::from([("a".into(), a), ("b".into(), b)]))
            .unwrap()
    }
    #[test]
    fn remote_and_tangent_pairs() {
        let far = run(
            sphere(0., 2.),
            sphere(8., 3.),
            json!({"mode":"touch","max_mm":1.0}),
        );
        assert_eq!(far["passed"], false);
        let w = &far["checks"][0]["worst"];
        assert!((w["delta_mm"].as_f64().unwrap() + 2.).abs() < EPS);
        assert_eq!(w["against"], "b");
        let touching = run(
            sphere(0., 2.),
            sphere(5., 3.),
            json!({"mode":"touch","max_mm":0.0}),
        );
        assert_eq!(touching["passed"], true);
        assert_eq!(
            run(
                sphere(0., 2.),
                sphere(5., 3.),
                json!({"mode":"overlap","min_mm":-2.})
            )["passed"],
            false
        );
    }
    #[test]
    fn catches_containment_in_either_direction() {
        assert_eq!(
            run(sphere(0., 1.), sphere(0., 1.), json!({}))["passed"],
            false
        );
        for (r, s) in [(1., 4.), (4., 1.)] {
            let v = run(sphere(0., r), sphere(0., s), json!({}));
            let w = &v["checks"][0]["worst"];
            assert_eq!(v["passed"], false);
            assert_eq!(w["crossings"], 0);
            assert_eq!(w["containment"].as_array().unwrap().len(), 1);
            assert!(w["gap_mm"].as_f64().unwrap() < -2.8);
            let v = run(
                sphere(0., r),
                sphere(0., s),
                json!({"mode":"overlap","min_mm":-4.,"allow_containment":true}),
            );
            assert_eq!(v["passed"], true);
        }
    }
    #[test]
    fn permits_only_bounded_compression() {
        let joined = |spec| run(sphere(0., 2.), sphere(3.3, 2.), spec);
        assert_eq!(
            joined(json!({"mode":"compress","min_mm":-1.}))["passed"],
            true
        );
        assert_eq!(
            joined(json!({"mode":"overlap","min_mm":-1.}))["passed"],
            true
        );
        assert_eq!(
            joined(json!({"mode":"overlap","min_mm":-1.,"max_crossings":0}))["passed"],
            false
        );
        assert_eq!(
            joined(json!({"mode":"compress","min_mm":-0.2}))["passed"],
            false
        );
        assert!(
            suite(json!({"mode":"overlap"}))
                .evaluate(&Objects::new())
                .is_err()
        );
    }
    #[test]
    fn tracks_each_source_and_missing_names() {
        let mut objects = Objects::from([
            ("a1".into(), sphere(0., 2.)),
            ("a2".into(), sphere(12., 1.)),
            ("b".into(), sphere(4., 2.)),
        ]);
        let rules = suite(json!({"mode":"touch"}));
        let checked = rules.evaluate(&objects).unwrap();
        assert_eq!(checked["checks"][0]["worst"]["object"], "a2");
        objects.remove("b");
        let empty = rules.evaluate(&objects).unwrap();
        assert_eq!(empty["passed"], false);
        assert_eq!(empty["checks"][0]["missing"], json!(["b"]));
    }
    fn tri(p: [Vec3; 3]) -> Mesh {
        Mesh {
            p: p.into(),
            f: vec![[0, 1, 2]],
            colors: vec![Vec3::ONE; 3],
            mask: vec![0.; 3],
            ..Mesh::default()
        }
    }
    #[test]
    fn edge_clearance_and_transverse_open_faces() {
        let a = || tri([Vec3::X * 2., -Vec3::X * 2., -Vec3::Z]);
        let b = tri([
            Vec3::Y * 2. + Vec3::Z,
            -Vec3::Y * 2. + Vec3::Z,
            Vec3::Z * 2.,
        ]);
        let result = run(a(), b, json!({"mode":"touch","min_mm":1.,"max_mm":1.}));
        assert_eq!(result["passed"], true);
        let b = tri([Vec3::Y * 2., -Vec3::Y * 2., -Vec3::Z * 2.]);
        let crossing = run(a(), b, json!({}));
        assert_eq!(crossing["passed"], false);
        assert_eq!(crossing["checks"][0]["worst"]["crossings"], 1);
    }
}
