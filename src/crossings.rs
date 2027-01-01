use crate::{scene, scene::Objects};
use anyhow::{Result, ensure};
use glam::{DVec3, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const TOLERANCE: f64 = 1e-5;

fn cut(triangle: [DVec3; 3], origin: DVec3, normal: DVec3) -> Option<[DVec3; 2]> {
    let d = triangle.map(|v| (v - origin).dot(normal));
    if !d.iter().any(|&v| v > TOLERANCE) || !d.iter().any(|&v| v < -TOLERANCE) {
        return None;
    }
    let mut out = [DVec3::ZERO; 2];
    let mut k = 0;
    for (i, j) in [(0, 1), (1, 2), (2, 0)] {
        if (d[i] < 0.) != (d[j] < 0.) {
            out[k] = triangle[i].lerp(triangle[j], d[i] / (d[i] - d[j]));
            k += 1;
        }
    }
    Some(out)
}

fn intersection(a: [Vec3; 3], b: [Vec3; 3]) -> Option<[DVec3; 2]> {
    let a = a.map(|p| p.as_dvec3());
    let b = b.map(|p| p.as_dvec3());
    let normal = |[p, q, r]: [DVec3; 3]| (q - p).cross(r - p).try_normalize();
    let [p, q] = cut(a, b[0], normal(b)?)?;
    let line = (q - p).try_normalize()?;
    let [x, y] = cut(b, a[0], normal(a)?)?.map(|s| (s - p).dot(line));
    let start = x.min(y).max(0.);
    let end = x.max(y).min(q.distance(p));
    (end - start > TOLERANCE).then(|| [p + line * start, p + line * end])
}

#[derive(Clone, Copy)]
struct Bounds(Vec3, Vec3);

impl Bounds {
    fn of([a, b, c]: [Vec3; 3]) -> Self {
        Self(a.min(b).min(c), a.max(b).max(c))
    }
    fn overlaps(self, other: Self) -> bool {
        self.0.cmple(other.1).all() && self.1.cmpge(other.0).all()
    }
    fn merged(self, other: Self) -> Self {
        Self(self.0.min(other.0), self.1.max(other.1))
    }
}

struct Face<'a> {
    ids: [u32; 3],
    name: &'a str,
    points: [Vec3; 3],
    bounds: Bounds,
}

struct Node {
    bounds: Bounds,
    leaves: std::ops::Range<usize>,
    skip: usize,
}

fn build(nodes: &mut Vec<Node>, faces: &mut [Face<'_>], offset: usize) {
    let bounds = faces
        .iter()
        .map(|f| f.bounds)
        .reduce(Bounds::merged)
        .unwrap();
    let index = nodes.len();
    nodes.push(Node {
        bounds,
        leaves: 0..0,
        skip: 0,
    });
    if faces.len() <= 8 {
        nodes[index].leaves = offset..offset + faces.len();
    } else {
        let axis = (bounds.1 - bounds.0).max_position();
        let key = |f: &Face<'_>| f.bounds.0[axis] + f.bounds.1[axis];
        let mid = faces.len() / 2;
        faces.select_nth_unstable_by(mid, |a, b| key(a).total_cmp(&key(b)));
        let (left, right) = faces.split_at_mut(mid);
        build(nodes, left, offset);
        build(nodes, right, offset + mid);
    }
    nodes[index].skip = nodes.len();
}

#[derive(Default)]
struct Match {
    count: usize,
    length: f64,
    lo: DVec3,
    hi: DVec3,
    longest: f64,
    sample: DVec3,
}

impl Match {
    fn record(&mut self, [a, b]: [DVec3; 2]) {
        let length = a.distance(b);
        if self.count == 0 {
            self.lo = a;
            self.hi = a;
        }
        self.count += 1;
        self.length += length;
        self.lo = self.lo.min(a).min(b);
        self.hi = self.hi.max(a).max(b);
        if length > self.longest {
            self.longest = length;
            self.sample = a.midpoint(b);
        }
    }
}

fn clip([a, b]: [DVec3; 2], (low, high): (DVec3, DVec3)) -> Option<[DVec3; 2]> {
    let (mut start, mut end) = (0_f64, 1_f64);
    for k in 0..3 {
        let d = b[k] - a[k];
        if d == 0. {
            if a[k] < low[k] || a[k] > high[k] {
                return None;
            }
        } else {
            let x = (low[k] - a[k]) / d;
            let y = (high[k] - a[k]) / d;
            start = start.max(x.min(y));
            end = end.min(x.max(y));
        }
    }
    (end > start).then(|| [a.lerp(b, start), a.lerp(b, end)])
}

pub fn crossings(
    parts: &Objects,
    objects: &[String],
    against: &[String],
    limit: usize,
) -> Result<Value> {
    within(parts, objects, against, limit, None)
}

pub fn within(
    parts: &Objects,
    objects: &[String],
    against: &[String],
    limit: usize,
    region: Option<(DVec3, DVec3)>,
) -> Result<Value> {
    let a = scene::selection(parts, objects)?;
    let b = scene::selection(parts, against)?;
    ensure!(a.is_disjoint(&b), "crossing selections must be disjoint");
    let count = |names: &BTreeSet<&str>| names.iter().map(|n| parts[*n].f.len()).sum::<usize>();
    let swapped = count(&a) > count(&b);
    let (indexed, queries) = if swapped { (&b, &a) } else { (&a, &b) };
    let mut faces = Vec::new();
    for &name in indexed {
        let m = &parts[name];
        faces.extend(m.f.iter().map(|f| {
            let points = f.map(|i| m.p[i as usize]);
            Face {
                ids: *f,
                name,
                points,
                bounds: Bounds::of(points),
            }
        }));
    }
    ensure!(!faces.is_empty(), "no faces in selection");
    let mut nodes = Vec::new();
    build(&mut nodes, &mut faces, 0);
    let mut matches = BTreeMap::<(&str, &str), Match>::new();
    for &name in queries {
        let m = &parts[name];
        for f in &m.f {
            let points = f.map(|i| m.p[i as usize]);
            let bounds = Bounds::of(points);
            let mut i = 0;
            while i < nodes.len() {
                let node = &nodes[i];
                if !bounds.overlaps(node.bounds) {
                    i = node.skip;
                    continue;
                }
                i += 1;
                for t in &faces[node.leaves.clone()] {
                    if t.bounds.overlaps(bounds)
                        && let Some(segment) = intersection(points, t.points)
                    {
                        let pair = if swapped {
                            (name, t.name)
                        } else {
                            (t.name, name)
                        };
                        if let Some(segment) = region.map_or(Some(segment), |r| clip(segment, r)) {
                            matches.entry(pair).or_default().record(segment);
                        }
                    }
                }
            }
        }
    }
    let mut ranked: Vec<_> = matches.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.length
            .total_cmp(&a.1.length)
            .then(b.1.count.cmp(&a.1.count))
    });
    let pairs: Vec<_> = ranked
        .iter()
        .take(limit)
        .map(|((object, against), m)| {
            json!({
                "object":object,"against":against,"triangle_pairs":m.count,"length_mm":m.length,
                "bounds_mm":[m.lo,m.hi],"sample_mm":m.sample
            })
        })
        .collect();
    Ok(json!({
        "objects":a.len(),"against":b.len(),"tolerance_mm":TOLERANCE,
        "scope":"Transverse triangle interiors only. Excludes touching, coplanar overlap and complete containment.",
        "triangle_pairs":ranked.iter().map(|p|p.1.count).sum::<usize>(),
        "length_mm":ranked.iter().map(|p|p.1.length).sum::<f64>(),
        "object_pairs":ranked.len(),"pairs":pairs
    }))
}

pub(crate) struct Guard {
    faces: Vec<Face<'static>>,
    nodes: Vec<Node>,
    gap: f64,
}
impl Guard {
    pub(crate) fn new(mesh: &crate::mesh::Mesh, gap: f64) -> Self {
        let mut faces: Vec<_> = mesh
            .f
            .iter()
            .map(|&ids| {
                let points = ids.map(|i| mesh.p[i as usize]);
                Face {
                    name: "",
                    ids,
                    points,
                    bounds: Bounds::of(points),
                }
            })
            .collect();
        let mut nodes = vec![];
        build(&mut nodes, &mut faces, 0);
        Self { faces, nodes, gap }
    }
    fn any(&self, p: [Vec3; 3], mut test: impl FnMut(&Face) -> bool) -> bool {
        let Bounds(a, b) = Bounds::of(p);
        let bounds = Bounds(a - self.gap as f32, b + self.gap as f32);
        let mut i = 0;
        while i < self.nodes.len() {
            let node = &self.nodes[i];
            if !node.bounds.overlaps(bounds) {
                i = node.skip;
                continue;
            }
            for f in &self.faces[node.leaves.clone()] {
                if bounds.overlaps(f.bounds) && test(f) {
                    return true;
                }
            }
            i += 1;
        }
        false
    }
    pub(crate) fn rejects(&self, t: [Vec3; 3]) -> bool {
        self.any(t, |f| {
            intersection(t, f.points).is_some()
                || self.gap > 0. && crate::relations::closer(t, f.points, self.gap)
        })
    }
    pub(crate) fn self_hits(&self) -> (usize, Option<DVec3>, f64) {
        let mut length = 0.;
        let mut count = 0;
        let mut point = None;
        for a in &self.faces {
            self.any(a.points, |b| {
                if a.ids < b.ids
                    && !a.ids.iter().any(|v| b.ids.contains(v))
                    && let Some([x, y]) = intersection(a.points, b.points)
                {
                    count += 1;
                    point.get_or_insert(x.midpoint(y));
                    length += x.distance(y);
                }
                false
            });
        }
        (count, point, length)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Sphere;

    #[test]
    fn guards_distinguish_proximity_from_crossing() {
        let flat = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let mut mesh = crate::mesh::Mesh {
            p: flat.to_vec(),
            f: vec![[0, 1, 2]],
            ..Default::default()
        };
        let above = flat.map(|p| p + Vec3::Z * 0.125);
        assert!(!Guard::new(&mesh, 0.1).rejects(above));
        assert!(Guard::new(&mesh, 0.15).rejects(above));
        let through = [
            Vec3::new(0.2, 0.2, -1.),
            Vec3::new(0.2, 0.2, 1.),
            Vec3::new(0.6, 0.2, 0.),
        ];
        assert!(Guard::new(&mesh, 0.).rejects(through));
        mesh.p.extend(through);
        mesh.f.push([3, 4, 5]);
        let (count, _, length) = Guard::new(&mesh, 0.).self_hits();
        assert_eq!(count, 1);
        assert!((length - 0.4).abs() < 1e-6);
    }

    #[test]
    fn region_trims_transverse_segments() {
        let bounds = (DVec3::splat(-0.5), DVec3::splat(0.25));
        let cut = clip([DVec3::X, -DVec3::X], bounds).unwrap();
        assert_eq!(cut, [DVec3::X * 0.25, -DVec3::X * 0.5]);
        assert!(clip([DVec3::Y, DVec3::Y + DVec3::X], bounds).is_none());
        assert!(clip([DVec3::Y, DVec3::Y * 2.], bounds).is_none());
    }

    #[test]
    fn clips_a_segment_to_both_interiors() {
        let a = [
            Vec3::new(-2., -2., 0.),
            Vec3::new(2., -2., 0.),
            Vec3::new(0., 2., 0.),
        ];
        let b = [
            Vec3::new(0., -2., -1.),
            Vec3::new(0., 2., -1.),
            Vec3::new(0., 0., 1.),
        ];
        for (a, b) in [(a, b), (b, a)] {
            let [p, q] = intersection(a, b).unwrap();
            assert!(p.min(q).abs_diff_eq(-DVec3::Y, 1e-10));
            assert!(p.max(q).abs_diff_eq(DVec3::Y, 1e-10));
        }
        assert!(intersection(a, a).is_none());
        assert!(intersection(a, b.map(|p| p + Vec3::Z)).is_none());
        assert!(intersection(a, b.map(|p| p + Vec3::Y * 3.)).is_none());
        assert!(intersection(a, b.map(|p| p * Vec3::new(1., 1., 0.000001))).is_none());
        assert!(intersection(a, [Vec3::ZERO; 3]).is_none());
    }

    #[test]
    fn counts_all_pairs_even_with_limited_output() {
        let ball = |x, radius| {
            Sphere {
                center: Vec3::new(x, 0.1 * x, -0.032 * x),
                radius,
                segments: 32,
                color: None,
            }
            .build(32)
            .unwrap()
        };
        let parts = Objects::from([
            ("shell".into(), ball(0., 5.)),
            ("part_large".into(), ball(6., 5.)),
            ("part_small".into(), ball(-7.5, 4.)),
            ("part_inside".into(), ball(0., 1.)),
            ("part_far".into(), ball(30., 4.)),
        ]);
        let group = ["part_*".to_owned(), "part_large".to_owned()];
        let shell = ["shell".to_owned()];
        let report = crossings(&parts, &group, &shell, 1).unwrap();
        assert_eq!(report["objects"], 4);
        assert_eq!(report["object_pairs"], 2);
        assert_eq!(report["pairs"].as_array().unwrap().len(), 1);
        let top = &report["pairs"][0];
        assert_eq!(top["object"], "part_large");
        assert_eq!(top["against"], "shell");
        assert!((24.0..26.0).contains(&top["length_mm"].as_f64().unwrap()));
        let sample: DVec3 = serde_json::from_value(top["sample_mm"].clone()).unwrap();
        assert!((sample.length() - 5.).abs() < 0.1);
        let reversed = crossings(&parts, &shell, &group, 5).unwrap();
        assert_eq!(report["triangle_pairs"], reversed["triangle_pairs"]);
        assert_eq!(reversed["pairs"][1]["against"], "part_small");
        let zero = crossings(&parts, &shell, &group, 0).unwrap();
        assert_eq!(zero["triangle_pairs"], report["triangle_pairs"]);
        assert_eq!(zero["pairs"], json!([]));
        assert!(crossings(&parts, &shell, &shell, 10).is_err());
        assert!(crossings(&parts, &shell, &["missing".into()], 10).is_err());
        assert!(crossings(&parts, &[], &group, 10).is_err());
    }
}
