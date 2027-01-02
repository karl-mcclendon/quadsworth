use crate::{mesh::Mesh, scene, scene::Objects};
use anyhow::{Result, ensure};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

#[path = "contact_surface.rs"]
mod contact_surface;
pub(crate) use contact_surface::Smoothing;

fn default_capture() -> f64 {
    12.
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Obstacle {
    pub objects: Vec<String>,
    #[serde(default)]
    pub gap: f64,
    #[serde(default = "Smoothing::default_proxy")]
    proxy_smoothing: Option<Smoothing>,
    #[serde(default = "default_capture")]
    capture: f64,
    #[serde(default)]
    reverse: bool,
    #[schemars(with = "Option<[f64; 3]>")]
    low: Option<DVec3>,
    #[schemars(with = "Option<[f64; 3]>")]
    high: Option<DVec3>,
}

impl Obstacle {
    pub fn support(objects: Vec<String>) -> Self {
        Self {
            objects,
            gap: 0.,
            proxy_smoothing: None,
            capture: default_capture(),
            reverse: false,
            low: None,
            high: None,
        }
    }
}

#[derive(Default)]
pub struct Environment {
    surfaces: Vec<Surface>,
}

#[derive(Clone, Copy)]
struct Bounds(DVec3, DVec3);

impl Bounds {
    fn merge(self, other: Self) -> Self {
        Self(self.0.min(other.0), self.1.max(other.1))
    }
    fn distance2(self, p: DVec3) -> f64 {
        p.distance_squared(p.clamp(self.0, self.1))
    }
}

#[derive(Clone, Copy)]
struct Triangle {
    face: usize,
    vertices: [usize; 3],
    normal: DVec3,
    bounds: Bounds,
}

enum Feature {
    Face,
    Edge(usize, usize),
    Vertex(usize),
}

struct Nearest {
    distance2: f64,
    triangle: usize,
    point: DVec3,
    feature: Feature,
}

fn edge(i: usize, j: usize) -> (usize, usize) {
    (i.min(j), i.max(j))
}

impl Triangle {
    fn closest(&self, p: DVec3, positions: &[DVec3]) -> (DVec3, Feature) {
        let [i, j, k] = self.vertices;
        let [a, b, c] = self.vertices.map(|v| positions[v]);
        let ab = b - a;
        let ac = c - a;
        let (pa, pb, pc) = (p - a, p - b, p - c);
        let (d1, d2) = (ab.dot(pa), ac.dot(pa));
        if d1 <= 0. && d2 <= 0. {
            return (a, Feature::Vertex(i));
        }
        let (d3, d4) = (ab.dot(pb), ac.dot(pb));
        if d3 >= 0. && d4 <= d3 {
            return (b, Feature::Vertex(j));
        }
        let vc = d1 * d4 - d3 * d2;
        if vc <= 0. && d1 >= 0. && d3 <= 0. {
            return (a + ab * (d1 / (d1 - d3)), Feature::Edge(i, j));
        }
        let (d5, d6) = (ab.dot(pc), ac.dot(pc));
        if d6 >= 0. && d5 <= d6 {
            return (c, Feature::Vertex(k));
        }
        let vb = d5 * d2 - d1 * d6;
        if vb <= 0. && d2 >= 0. && d6 <= 0. {
            return (a + ac * (d2 / (d2 - d6)), Feature::Edge(i, k));
        }
        let va = d3 * d6 - d5 * d4;
        if va <= 0. && d4 >= d3 && d5 >= d6 {
            let u = d4 - d3;
            return (b + (c - b) * (u / (u + (d5 - d6))), Feature::Edge(j, k));
        }
        (p - self.normal * pa.dot(self.normal), Feature::Face)
    }
}

struct Node {
    bounds: Bounds,
    first: usize,
    count: usize,
}

fn partition(tree: &mut Vec<Node>, faces: &mut [Triangle], offset: usize, root: usize) {
    let bounds = faces
        .iter()
        .map(|f| f.bounds)
        .reduce(Bounds::merge)
        .unwrap();
    if faces.len() <= 6 {
        tree[root] = Node {
            bounds,
            first: offset,
            count: faces.len(),
        };
        return;
    }
    let axis = (bounds.1 - bounds.0).max_position();
    let key = |t: &Triangle| t.bounds.0[axis] + t.bounds.1[axis];
    let mid = faces.len() / 2;
    faces.select_nth_unstable_by(mid, |a, b| {
        key(a).total_cmp(&key(b)).then_with(|| a.face.cmp(&b.face))
    });
    let first = tree.len();
    tree[root] = Node {
        bounds,
        first,
        count: 0,
    };
    tree.extend([0; 2].map(|_| Node {
        bounds,
        first: 0,
        count: 0,
    }));
    let (left, right) = faces.split_at_mut(mid);
    partition(tree, left, offset, first);
    partition(tree, right, offset + mid, first + 1);
}

struct Surface {
    proxy_move: Option<f64>,
    name: String,
    bounds: Bounds,
    gap: f64,
    capture: f64,
    positions: Vec<DVec3>,
    tree: Vec<Node>,
    triangles: Vec<Triangle>,
    edges: HashMap<(usize, usize), (DVec3, u32)>,
    corners: Vec<DVec3>,
    boundary: Vec<bool>,
}

struct Contact {
    face: usize,
    point: DVec3,
    normal: DVec3,
    depth: f64,
}

impl Surface {
    fn new(
        mesh: &Mesh,
        name: &str,
        spec: &Obstacle,
        bounds: Bounds,
        normals: bool,
    ) -> Result<Self> {
        let mut positions: Vec<_> = mesh.p.iter().map(|p| p.as_dvec3()).collect();
        let proxy_move = spec
            .proxy_smoothing
            .as_ref()
            .map(|s| s.proxy(mesh, &mut positions))
            .transpose()
            .map_err(|e| anyhow::anyhow!("collider {name}: {e}"))?;
        let mut corners = vec![DVec3::ZERO; if normals { positions.len() } else { 0 }];
        let mut boundary = vec![false; corners.len()];
        let mut edges = HashMap::new();
        let mut triangles = Vec::with_capacity(mesh.f.len());
        for (face, ids) in mesh.f.iter().enumerate() {
            let vertices = ids.map(|i| i as usize);
            ensure!(
                vertices.iter().all(|&i| i < positions.len()),
                "invalid face {face} in collider {name}"
            );
            let [a, b, c] = vertices.map(|i| positions[i]);
            let Some(unit) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            let normal = if spec.reverse { -unit } else { unit };
            triangles.push(Triangle {
                face,
                vertices,
                normal,
                bounds: Bounds(a.min(b).min(c), a.max(b).max(c)),
            });
            if !normals {
                continue;
            }
            for k in 0..3 {
                let [i, j, l] = [vertices[k], vertices[(k + 1) % 3], vertices[(k + 2) % 3]];
                let u = positions[j] - positions[i];
                let v = positions[l] - positions[i];
                corners[i] += normal * u.cross(v).length().atan2(u.dot(v));
                let entry = edges.entry(edge(i, j)).or_insert((DVec3::ZERO, 0));
                entry.0 += normal;
                entry.1 += 1;
            }
        }
        ensure!(
            !triangles.is_empty(),
            "no usable triangles in collider {name}"
        );
        for (&(i, j), &(_, count)) in &edges {
            if count == 1 {
                boundary[i] = true;
                boundary[j] = true;
            }
        }
        let mut tree = vec![Node {
            bounds,
            first: 0,
            count: 0,
        }];
        partition(&mut tree, &mut triangles, 0, 0);
        Ok(Self {
            name: name.to_string(),
            proxy_move,
            bounds,
            gap: spec.gap,
            capture: spec.capture,
            positions,
            tree,
            triangles,
            edges,
            corners,
            boundary,
        })
    }

    fn query(&self, p: DVec3, index: usize, best: &mut Nearest) {
        self.query_where(p, index, best, &|_| true)
    }
    fn query_where(
        &self,
        p: DVec3,
        index: usize,
        best: &mut Nearest,
        accept: &impl Fn(&Triangle) -> bool,
    ) {
        let node = &self.tree[index];
        if node.count > 0 {
            for k in node.first..node.first + node.count {
                let t = &self.triangles[k];
                if t.bounds.distance2(p) > best.distance2 || !accept(t) {
                    continue;
                }
                let (point, feature) = t.closest(p, &self.positions);
                let distance2 = point.distance_squared(p);
                if distance2 < best.distance2
                    || (distance2 == best.distance2
                        && (best.triangle == usize::MAX
                            || t.face < self.triangles[best.triangle].face))
                {
                    *best = Nearest {
                        point,
                        feature,
                        distance2,
                        triangle: k,
                    };
                }
            }
            return;
        }
        let a = node.first;
        let b = a + 1;
        let da = self.tree[a].bounds.distance2(p);
        let db = self.tree[b].bounds.distance2(p);
        let order = if da <= db {
            [(a, da), (b, db)]
        } else {
            [(b, db), (a, da)]
        };
        for (i, d) in order {
            if d <= best.distance2 {
                self.query_where(p, i, best, accept);
            }
        }
    }
    fn contact(&self, p: DVec3, r: f64) -> Option<Contact> {
        if p.cmplt(self.bounds.0).any() || p.cmpgt(self.bounds.1).any() {
            return None;
        }
        let gap = self.gap + r;
        let reach = self.capture.max(gap + 1e-8);
        let mut best = Nearest {
            point: DVec3::ZERO,
            feature: Feature::Face,
            distance2: reach * reach,
            triangle: usize::MAX,
        };
        if self.tree[0].bounds.distance2(p) > best.distance2 {
            return None;
        }
        self.query(p, 0, &mut best);
        let t = self.triangles.get(best.triangle)?;
        let (distance, normal) = self.signed(p, &best, t);
        if distance < -self.capture || distance > gap + 1e-8 {
            return None;
        }
        Some(Contact {
            point: best.point,
            normal,
            depth: (gap - distance).max(0.),
            face: t.face,
        })
    }

    fn signed(&self, p: DVec3, best: &Nearest, t: &Triangle) -> (f64, DVec3) {
        let (n, boundary) = match best.feature {
            Feature::Face => (t.normal, false),
            Feature::Vertex(i) => (self.corners[i], self.boundary[i]),
            Feature::Edge(i, j) => {
                let (n, count) = self.edges[&edge(i, j)];
                (n, count == 1)
            }
        };
        let delta = p - best.point;
        let length = best.distance2.sqrt();
        let n = n.normalize_or(t.normal);
        let side = delta.dot(n);
        let inside = side < 0. && (!boundary || side.abs() >= length * (1. - 1e-10));
        if inside {
            (-length, (-delta).normalize_or(n))
        } else {
            (length, delta.normalize_or(n))
        }
    }
}

impl Environment {
    pub fn build(parts: &Objects, specs: &[Obstacle]) -> Result<Self> {
        let mut surfaces = Vec::new();
        for spec in specs {
            ensure!(
                spec.gap.is_finite()
                    && spec.gap >= 0.
                    && spec.capture.is_finite()
                    && spec.capture >= 0.,
                "collider gap and capture must be finite and nonnegative"
            );
            let bounds = Bounds(
                spec.low.unwrap_or(DVec3::NEG_INFINITY),
                spec.high.unwrap_or(DVec3::INFINITY),
            );
            ensure!(
                spec.low.is_none_or(|p| p.is_finite())
                    && spec.high.is_none_or(|p| p.is_finite())
                    && bounds.0.cmple(bounds.1).all(),
                "invalid collider bounds"
            );
            for name in scene::selection(parts, &spec.objects)? {
                surfaces.push(Surface::new(&parts[name], name, spec, bounds, true)?);
            }
        }
        Ok(Self { surfaces })
    }
    pub fn project(
        &self,
        x: &mut [DVec3],
        prev: &[DVec3],
        w: &[f64],
        radii: &[f64],
        friction: f64,
    ) {
        for s in &self.surfaces {
            for (i, p) in x.iter_mut().enumerate() {
                if w[i] > 0.
                    && let Some(c) = s.contact(*p, radii[i])
                    && c.depth > 0.
                {
                    let tangent = (*p - prev[i]).reject_from_normalized(c.normal);
                    *p += c.depth * c.normal - tangent.clamp_length_max(friction * c.depth);
                }
            }
        }
    }
    pub fn nearest_mm(&self, p: DVec3) -> Option<f64> {
        self.nearest(p).map(|(_, q)| q.distance(p))
    }
    pub fn nearest(&self, p: DVec3) -> Option<(&str, DVec3)> {
        self.nearest_except(p, None)
    }
    pub fn nearest_except(&self, p: DVec3, exclude: Option<&str>) -> Option<(&str, DVec3)> {
        let mut surface = None;
        let mut best = Nearest {
            point: DVec3::ZERO,
            feature: Feature::Face,
            distance2: f64::INFINITY,
            triangle: usize::MAX,
        };
        for s in &self.surfaces {
            if Some(s.name.as_str()) == exclude
                || p.cmplt(s.bounds.0).any()
                || p.cmpgt(s.bounds.1).any()
                || s.tree[0].bounds.distance2(p) >= best.distance2
            {
                continue;
            }
            best.triangle = usize::MAX;
            s.query(p, 0, &mut best);
            if best.triangle != usize::MAX {
                surface = Some(s.name.as_str());
            }
        }
        surface.map(|s| (s, best.point))
    }

    pub fn measure(&self, x: &[DVec3], radii: &[f64]) -> Value {
        let mut worst = Value::Null;
        let mut max_depth = 0.;
        let mut contacts = 0;
        for s in &self.surfaces {
            for (i, &p) in x.iter().enumerate() {
                if let Some(c) = s.contact(p, radii[i]) {
                    contacts += 1;
                    if c.depth > max_depth {
                        max_depth = c.depth;
                        worst = json!({"object":s.name,"node":i,"face":c.face,"depth_mm":c.depth,"point_mm":p,
                            "nearest_mm":c.point,"normal":c.normal});
                    }
                }
            }
        }
        let mut report = json!({"max_penetration_mm":max_depth,"worst_contact":worst,"contacts":contacts,"surfaces":self.surfaces.len(),"triangles":self.surfaces.iter().map(|s|s.triangles.len()).sum::<usize>()});
        let proxies: Vec<_> = self
            .surfaces
            .iter()
            .filter_map(|s| {
                s.proxy_move
                    .map(|m| json!({"object":s.name,"max_offset_mm":m}))
            })
            .collect();
        if !proxies.is_empty() {
            report["proxies"] = Value::Array(proxies)
        }
        report
    }
}

struct Ray {
    faces: (usize, usize),
    origin: DVec3,
    dir: DVec3,
    inv: DVec3,
    bias: f64,
}

impl Ray {
    fn intersects(&self, bounds: Bounds, limit: f64) -> bool {
        let a = (bounds.0 - self.origin) * self.inv;
        let b = (bounds.1 - self.origin) * self.inv;
        a.min(b).max_element().max(self.bias) <= a.max(b).min_element().min(limit)
    }
    fn trace(&self, s: &Surface, index: usize, limit: &mut f64) {
        let node = &s.tree[index];
        if !self.intersects(node.bounds, *limit) {
            return;
        }
        if node.count == 0 {
            self.trace(s, node.first, limit);
            self.trace(s, node.first + 1, limit);
            return;
        }
        for tri in &s.triangles[node.first..node.first + node.count] {
            if tri.face < self.faces.0 || tri.face >= self.faces.1 {
                continue;
            }
            let [a, b, c] = tri.vertices.map(|v| s.positions[v]);
            let ab = b - a;
            let ac = c - a;
            let h = self.dir.cross(ac);
            let det = ab.dot(h);
            if det == 0. {
                continue;
            }
            let d = self.origin - a;
            let u = d.dot(h) / det;
            if !(-1e-10..=1.0000000001).contains(&u) {
                continue;
            }
            let q = d.cross(ab);
            let v = self.dir.dot(q) / det;
            if v < -1e-10 || u + v > 1. + 1e-10 {
                continue;
            }
            let t = ac.dot(q) / det;
            if t > self.bias && t < *limit {
                *limit = t;
            }
        }
    }
}

pub(crate) struct Projection {
    pub point: DVec3,
    pub normal: DVec3,
    pub face: usize,
    pub barycentric: [f64; 3],
    pub triangle: [DVec3; 3],
}
pub(crate) struct Projector {
    surface: Surface,
    normals: Vec<DVec3>,
}

pub(crate) struct SolidProjector(Projector);

impl SolidProjector {
    pub(crate) fn new(mesh: &Mesh, name: &str) -> Result<Self> {
        Ok(Self(Projector::build(mesh, name, true)?))
    }
    pub(crate) fn signed_sample(&self, p: DVec3) -> Result<(f64, Projection)> {
        let q = &self.0;
        let best = q.nearest(p)?;
        let surface = &q.surface;
        let (distance, _) = surface.signed(p, &best, &surface.triangles[best.triangle]);
        Ok((distance, q.projection(best)))
    }
}

impl Projector {
    pub(crate) fn new(mesh: &Mesh, name: &str) -> Result<Self> {
        Self::build(mesh, name, false)
    }
    fn build(mesh: &Mesh, name: &str, signed: bool) -> Result<Self> {
        let bounds = Bounds(DVec3::NEG_INFINITY, DVec3::INFINITY);
        let spec = Obstacle::support(vec![name.to_owned()]);
        let surface = Surface::new(mesh, name, &spec, bounds, signed)?;
        let normals = mesh.normals().into_iter().map(|v| v.as_dvec3()).collect();
        Ok(Self { surface, normals })
    }
    pub(crate) fn ray(&self, origin: DVec3, dir: DVec3) -> Option<DVec3> {
        self.segment(origin, dir, f64::INFINITY, (0, usize::MAX))
    }
    pub(crate) fn segment(
        &self,
        origin: DVec3,
        dir: DVec3,
        limit: f64,
        faces: (usize, usize),
    ) -> Option<DVec3> {
        let dir = dir.try_normalize()?;
        let inv = dir.signum() / dir.abs().max(DVec3::splat(1e-30));
        let mut t = limit;
        Ray {
            faces,
            origin,
            dir,
            inv,
            bias: 0.,
        }
        .trace(&self.surface, 0, &mut t);
        (t < limit).then(|| origin + dir * t)
    }

    pub(crate) fn sample(&self, p: DVec3) -> Result<(DVec3, DVec3)> {
        let h = self.anchor(p)?;
        Ok((h.point, h.normal))
    }
    pub(crate) fn anchor(&self, p: DVec3) -> Result<Projection> {
        Ok(self.projection(self.nearest(p)?))
    }
    fn nearest(&self, p: DVec3) -> Result<Nearest> {
        ensure!(p.is_finite(), "nonfinite projection point");
        let mut best = Nearest {
            point: DVec3::ZERO,
            feature: Feature::Face,
            distance2: f64::INFINITY,
            triangle: usize::MAX,
        };
        let s = &self.surface;
        s.query(p, 0, &mut best);
        ensure!(best.triangle != usize::MAX, "no nearest triangle");
        Ok(best)
    }
    pub(crate) fn aligned(&self, p: DVec3, n: DVec3, distance: f64) -> Option<Projection> {
        let mut best = Nearest {
            point: DVec3::ZERO,
            feature: Feature::Face,
            distance2: distance * distance,
            triangle: usize::MAX,
        };
        self.surface
            .query_where(p, 0, &mut best, &|t| t.normal.dot(n) >= 0.5);
        (best.triangle != usize::MAX).then(|| self.projection(best))
    }
    pub(crate) fn oriented_sample(
        &self,
        p: DVec3,
        n: DVec3,
        limit: f64,
        valid: impl Fn(&Projection) -> bool,
    ) -> Option<Projection> {
        let s = &self.surface;
        let mut best = Nearest {
            point: DVec3::ZERO,
            feature: Feature::Face,
            distance2: limit * limit,
            triangle: usize::MAX,
        };
        s.query_where(p, 0, &mut best, &|t| {
            if t.normal.dot(n) <= 0. {
                return false;
            }
            let (point, _) = t.closest(p, &s.positions);
            let triangle = t.vertices.map(|i| s.positions[i]);
            valid(&self.interpolate(t, triangle, point))
        });
        (best.triangle != usize::MAX).then(|| self.projection(best))
    }
    fn projection(&self, best: Nearest) -> Projection {
        let s = &self.surface;
        let tri = &s.triangles[best.triangle];
        self.interpolate(tri, tri.vertices.map(|v| s.positions[v]), best.point)
    }
    fn interpolate(&self, tri: &Triangle, [a, b, c]: [DVec3; 3], point: DVec3) -> Projection {
        let [i, j, k] = tri.vertices.map(|v| self.normals[v]);
        let n = (b - a).cross(c - a);
        let d = point - a;
        let y = d.cross(c - a).dot(n) / n.length_squared();
        let z = (b - a).cross(d).dot(n) / n.length_squared();
        let normal = (i * (1. - y - z) + j * y + k * z).normalize_or(tri.normal);
        Projection {
            point,
            normal,
            face: tri.face,
            barycentric: [1. - y - z, y, z],
            triangle: [a, b, c],
        }
    }
}

pub(crate) fn obscurance(
    name: &str,
    mesh: &Mesh,
    normals: &[glam::Vec3],
    samples: &[DVec3],
    radius: f64,
    include_self: bool,
    external: Option<&Environment>,
) -> Result<Vec<f32>> {
    ensure!(
        include_self || external.is_some_and(|e| e.surfaces.iter().any(|s| s.name != name)),
        "ambient occlusion without self requires an against selection"
    );
    let local = include_self
        .then(|| {
            Surface::new(
                mesh,
                "self",
                &Obstacle::support(Vec::new()),
                Bounds(DVec3::NEG_INFINITY, DVec3::INFINITY),
                false,
            )
        })
        .transpose()?;
    let mut result = vec![0.; mesh.p.len()];
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    let size = result.len().div_ceil(workers).max(2048);
    let surfaces: Vec<_> = local
        .iter()
        .chain(
            external
                .into_iter()
                .flat_map(|e| e.surfaces.iter())
                .filter(|s| s.name != name),
        )
        .collect();
    let surfaces = &surfaces;
    std::thread::scope(|scope| {
        for (chunk, out) in result.chunks_mut(size).enumerate() {
            scope.spawn(move || {
                let mut near = Vec::new();
                for (offset, value) in out.iter_mut().enumerate() {
                    let i = chunk * size + offset;
                    let origin = mesh.p[i].as_dvec3();
                    let Some(n) = normals[i].as_dvec3().try_normalize() else {
                        continue;
                    };
                    near.clear();
                    near.extend(surfaces.iter().copied().filter(|s| {
                        s.tree[0].bounds.distance2(origin) < radius * radius
                            && origin.cmpge(s.bounds.0).all()
                            && origin.cmple(s.bounds.1).all()
                    }));
                    if near.is_empty() {
                        continue;
                    }
                    let (x, y) = n.any_orthonormal_pair();
                    let mut sum = 0.;
                    for sample in samples {
                        let dir = x * sample.x + y * sample.y + n * sample.z;
                        let inv = dir.signum() / dir.abs().max(DVec3::splat(1e-30));
                        let ray = Ray {
                            faces: (0, usize::MAX),
                            origin,
                            dir,
                            inv,
                            bias: radius * 1e-6,
                        };
                        let mut limit = radius;
                        for s in &near {
                            ray.trace(s, 0, &mut limit);
                        }
                        let t = 1. - limit / radius;
                        sum += t * t * (3. - 2. * t);
                    }
                    *value = (sum / samples.len() as f64) as f32;
                }
            });
        }
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Sphere;
    use glam::Vec3;

    fn panel() -> Objects {
        let mesh = Mesh {
            p: vec![
                Vec3::new(-5., -5., 0.),
                Vec3::new(5., -5., 0.),
                Vec3::new(5., 5., 0.),
                Vec3::new(-5., 5., 0.),
            ],
            f: vec![[0, 1, 2], [2, 3, 0]],
            ..Mesh::default()
        };
        Objects::from([("plane".into(), mesh)])
    }

    fn obstacle(v: Value) -> Obstacle {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn projection_rejects_the_closest_incompatible_sample() {
        let mut mesh = panel().remove("plane").unwrap();
        let mut upper = mesh.clone();
        for p in &mut upper.p {
            p.z += 1.;
        }
        mesh.append(&upper);
        let proj = Projector::new(&mesh, "sample").unwrap();
        let valid = |p: &Projection| p.face >= 2;
        let p = proj
            .oriented_sample(DVec3::ZERO, DVec3::Z, 2., valid)
            .unwrap();
        assert_eq!(p.point, DVec3::Z);
        assert!(
            proj.oriented_sample(DVec3::ZERO, DVec3::Z, 0.5, valid)
                .is_none()
        );
        assert!(
            proj.oriented_sample(DVec3::ZERO, -DVec3::Z, 2., valid)
                .is_none()
        );
    }
    #[test]
    fn clearance_includes_free_space_and_respects_query_bounds() {
        let mut surfaces = panel();
        let mut upper = panel().remove("plane").unwrap();
        for p in &mut upper.p {
            p.z += 15.;
        }
        surfaces.insert("upper".into(), upper);
        let env = Environment::build(
            &surfaces,
            &[obstacle(json!({"objects":["*"],"high":[3,5,100]}))],
        )
        .unwrap();
        assert_eq!(env.nearest_mm(DVec3::Z * 85.), Some(70.));
        assert_eq!(env.nearest_mm(DVec3::Z * (-22.)), Some(22.));
        assert_eq!(env.nearest_mm(DVec3::X * 4.), None);
    }

    #[test]
    fn bounded_capture_and_friction() {
        let env = Environment::build(
            &panel(),
            &[obstacle(
                json!({"objects":["pla*"],"capture":2,"gap":1,"high":[2,5,5]}),
            )],
        )
        .unwrap();
        let mut x = [
            DVec3::new(1., 0., -1.),
            DVec3::Z * -3.,
            DVec3::X * 3.,
            DVec3::ZERO,
            DVec3::Y,
        ];
        let mut prev = x;
        prev[0].x = 0.;
        let r = [0.5, 0., 0., 0., 0.];
        let first = env.measure(&x, &r);
        assert_eq!(first["contacts"], 3);
        assert_eq!(first["worst_contact"]["node"], 0);
        assert_eq!(first["worst_contact"]["object"], "plane");
        assert_eq!(first["max_penetration_mm"], 2.5);
        env.project(&mut x, &prev, &[1., 1., 1., 0., 1.], &r, 0.2);
        assert_eq!(x[0], DVec3::new(0.5, 0., 1.5));
        assert_eq!(x[1..4], prev[1..4]);
        assert_eq!(x[4], DVec3::Y + DVec3::Z);
        let residual = env.measure(&x, &r);
        assert_eq!(residual["max_penetration_mm"], 1.0);
        assert_eq!(residual["worst_contact"]["node"], 3);
    }

    #[test]
    fn reverse_and_open_boundary() {
        let env = Environment::build(
            &panel(),
            &[obstacle(
                json!({"objects":["plane"],"reverse":true,"gap":1}),
            )],
        )
        .unwrap();
        let prev = [
            DVec3::Z,
            DVec3::X * 7. + DVec3::Z,
            DVec3::X * 5.3 + DVec3::Z * 0.4,
        ];
        let mut x = prev;
        env.project(&mut x, &prev, &[1.; 3], &[0.; 3], 0.);
        assert_eq!(x[0], -DVec3::Z);
        assert_eq!(x[1], prev[1]);
        assert!(x[2].distance(DVec3::new(5.6, 0., 0.8)) < 1e-10);
    }

    #[test]
    fn index_agrees_with_exhaustive_search() {
        let mesh = Sphere {
            center: Vec3::ZERO,
            radius: 30.,
            segments: 32,
            color: None,
        }
        .build(32)
        .unwrap();
        let parts = Objects::from([("ball".into(), mesh)]);
        let env =
            Environment::build(&parts, &[obstacle(json!({"objects":["ball"],"gap":6}))]).unwrap();
        let s = &env.surfaces[0];
        for i in 0..32 {
            let t = i as f64;
            let p = DVec3::new(t.sin(), (t * 0.37).sin(), t.cos()).normalize()
                * (25. + (i % 10) as f64);
            let nearest = s
                .triangles
                .iter()
                .map(|tri| tri.closest(p, &s.positions).0.distance(p))
                .fold(f64::INFINITY, f64::min);
            let c = s.contact(p, 0.).unwrap();
            assert!((p.distance(c.point) - nearest).abs() < 1e-8);
            assert!(c.normal.dot(p) > 0.);
        }
    }

    #[test]
    fn proxy_preserves_the_source_and_open_edges() {
        let mut parts = panel();
        let mesh = parts.get_mut("plane").unwrap();
        mesh.p.push(Vec3::Z * 2.);
        mesh.f = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let original = mesh.p.clone();
        let automatic =
            Environment::build(&parts, &[obstacle(json!({"objects":["plane"]}))]).unwrap();
        assert!(automatic.surfaces[0].positions[4].z < 2.);
        let exact = obstacle(json!({"objects":["plane"],"proxy_smoothing":null}));
        let stored = serde_json::to_value(exact).unwrap();
        assert_eq!(stored.get("proxy_smoothing"), Some(&Value::Null));
        let exact = Environment::build(&parts, &[obstacle(stored)]).unwrap();
        assert_eq!(exact.surfaces[0].positions[4], DVec3::Z * 2.);
        let env = Environment::build(
            &parts,
            &[obstacle(
                json!({"objects":["plane"],"proxy_smoothing":{"iterations":1,"strength":0.5}}),
            )],
        )
        .unwrap();
        let p = &env.surfaces[0].positions;
        assert_eq!(original, parts["plane"].p);
        for i in 0..4 {
            assert_eq!(p[i], original[i].as_dvec3())
        }
        assert_eq!(p[4], DVec3::Z * 1.5);
        assert_eq!(env.measure(&[], &[])["proxies"][0]["max_offset_mm"], 0.5);
        assert!((env.nearest_mm(DVec3::Z * 4.).unwrap() - 2.5).abs() < 1e-9);
    }

    #[test]
    fn relaxed_contacts_share_displacement_and_preserve_pins_and_clearance() {
        let parts = panel();
        let env = Environment::build(
            &parts,
            &[obstacle(
                json!({"objects":["plane"],"gap":1.0,"low":[-1,-1,-2],"high":[1,1,2]}),
            )],
        )
        .unwrap();
        let mut mesh = panel().remove("plane").unwrap();
        mesh.p.push(Vec3::ZERO);
        mesh.f = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let source: Vec<_> = mesh.p.iter().map(|v| v.as_dvec3()).collect();
        let mut p = source.clone();
        let w = [0., 1., 1., 1., 1.];
        let radii = [0.; 5];
        env.project(&mut p, &source, &w, &radii, 0.);
        assert_eq!(p[4], DVec3::Z);
        let config: Smoothing =
            serde_json::from_value(json!({"iterations":5,"strength":0.6})).unwrap();
        let report = config.relax(&mesh, &mut p, &w, &env, &radii).unwrap();
        assert_eq!(report["affected_vertices"], 3);
        assert_eq!(p[0], source[0]);
        assert_eq!(p[4], DVec3::Z);
        assert!(p[1..4].iter().all(|v| v.z > 0. && v.z < 1.));
        assert_eq!(env.measure(&p, &radii)["max_penetration_mm"], 0.);
        let mut free = source.clone();
        config
            .relax(&mesh, &mut free, &w, &Environment::default(), &radii)
            .unwrap();
        assert_eq!(source, free);
    }

    #[test]
    fn invalid_selection_and_contact_dimensions_fail() {
        for spec in [
            json!({"objects":["other"]}),
            json!({"objects":["plane"],"proxy_smoothing":{"iterations":0,"strength":0.5}}),
            json!({"objects":["plane"],"proxy_smoothing":{"iterations":1,"strength":1.01}}),
            json!({"objects":["plane"],"gap":-1}),
            json!({"objects":["plane"],"capture":-1}),
            json!({"objects":["plane"],"low":[2,3,4],"high":[1,4,6]}),
        ] {
            assert!(Environment::build(&panel(), &[obstacle(spec)]).is_err());
        }
    }
}
