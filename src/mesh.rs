use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use glam::{DVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, str::FromStr};

pub const SIZE: u32 = 1024;
#[derive(schemars::JsonSchema, Copy, Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    #[schemars(with = "[f32; 3]")]
    pub center: Vec3,
    pub span: f32,
}
impl Frame {
    pub fn around(bounds: [Vec3; 2]) -> Self {
        let [a, b] = bounds;
        Self {
            center: a.midpoint(b),
            span: (b - a).max_element().max(0.001) * 1.2,
        }
    }
}
pub const CLAY: Vec3 = Vec3::new(0.76, 0.57, 0.45);
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq)]
pub enum View {
    Front,
    Three,
    Profile,
    Back,
    Left,
    Top,
    Under,
    Sheet,
}

impl View {
    pub fn axes(self) -> [Vec3; 3] {
        let (right, up) = match self {
            Self::Front => (Vec3::X, Vec3::Y),
            Self::Three => ((Vec3::X - Vec3::Z).normalize(), Vec3::Y),
            Self::Profile => (-Vec3::Z, Vec3::Y),
            Self::Left => (Vec3::Z, Vec3::Y),
            Self::Back => (-Vec3::X, Vec3::Y),
            Self::Top => (Vec3::X, -Vec3::Z),
            Self::Under => (Vec3::X, Vec3::Z),
            Self::Sheet => unreachable!(),
        };
        [right, up, right.cross(up)]
    }
    pub fn project(self, p: Vec3, frame: Frame) -> Vec3 {
        let [r, u, f] = self.axes();
        let q = p - frame.center;
        let screen = Vec2::new(r.dot(q), -u.dot(q)) * (SIZE as f32 / frame.span)
            + Vec2::splat(SIZE as f32 * 0.5);
        screen.extend(f.dot(q))
    }
}

#[derive(Default, Serialize)]
pub struct Deformation {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub simulations: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shape_reports: Vec<serde_json::Value>,
    pub changed_vertices: usize,
    pub max_move_mm: f32,
    pub max_error_mm: f64,
}

#[derive(Clone, Default)]
pub struct Mesh {
    pub p: Vec<Vec3>,
    pub f: Vec<[u32; 3]>,
    pub mask: Vec<f32>,
    pub marks: BTreeMap<String, u32>,
    pub frame: Option<Frame>,
    pub colors: Vec<Vec3>,
    pub sphere: Option<(Vec3, f32)>,
    pub finish: Option<crate::normals::Finish>,
    pub shading: Option<(blake3::Hash, Vec<Vec3>)>,
}

#[derive(Copy, Clone, Debug, Serialize)]
pub struct Hit {
    pub point: Vec3,
    pub normal: Vec3,
    pub vertex: u32,
}

pub fn parse_vec(s: &str) -> Result<Vec3> {
    let v = s
        .split(',')
        .map(f32::from_str)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        v.len() == 3 && v.iter().all(|n| n.is_finite()),
        "expected X,Y,Z in mm"
    );
    Ok(Vec3::from_slice(&v))
}

fn nonzero(a: DVec3, b: DVec3, c: DVec3, depth: usize) -> bool {
    if a.length_squared().min(c.length_squared()) <= 1e-22 {
        return false;
    }
    let closest = a.min(b).min(c).max(DVec3::ZERO) + a.max(b).max(c).min(DVec3::ZERO);
    if closest.length_squared() > 1e-22 {
        return true;
    }
    if depth == 0 {
        return false;
    }
    let (l, r) = ((a + b) * 0.5, (b + c) * 0.5);
    let m = (l + r) * 0.5;
    nonzero(a, l, m, depth - 1) && nonzero(m, r, c, depth - 1)
}

pub(crate) fn regular_motion(before: [DVec3; 3], after: [DVec3; 3]) -> bool {
    let [a, b, c] = before;
    let [d, e, f] = after;
    let (u, v, s, t) = (b - a, c - a, e - d, f - d);
    nonzero(u.cross(v), (u.cross(t) + s.cross(v)) * 0.5, s.cross(t), 16)
}

impl Mesh {
    pub fn append(&mut self, other: &Mesh) {
        let offset = self.p.len() as u32;
        self.p.extend(&other.p);
        self.f
            .extend(other.f.iter().map(|tri| tri.map(|i| i + offset)));
        self.mask.extend(&other.mask);
        self.colors.extend(&other.colors);
    }
    pub(crate) fn geometry_hash(&self) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        h.update(&(self.p.len() as u64).to_le_bytes());
        for p in &self.p {
            h.update(bytemuck::bytes_of(&p.to_array()));
        }
        h.update(bytemuck::cast_slice(&self.f));
        h.finalize()
    }
    pub(crate) fn shading_normals(&self) -> Vec<Vec3> {
        if let Some((revision, n)) = &self.shading
            && *revision == self.geometry_hash()
        {
            return n.clone();
        }
        self.normals()
    }
    pub fn normals(&self) -> Vec<Vec3> {
        let mut n = vec![Vec3::ZERO; self.p.len()];
        for &f in &self.f {
            let [a, b, c] = f.map(|i| self.p[i as usize]);
            let v = (b - a).cross(c - a);
            for i in f {
                n[i as usize] += v;
            }
        }
        for v in &mut n {
            *v = v.normalize_or_zero();
        }
        n
    }
    pub fn resolve(&self, s: &str, n: &[Vec3]) -> Result<Hit> {
        if let Some(&vertex) = self.marks.get(s) {
            return Ok(Hit {
                vertex,
                point: self.p[vertex as usize],
                normal: n[vertex as usize],
            });
        }
        if let Some(pos) = s.strip_prefix("xyz:") {
            let q = parse_vec(pos)?;
            let (i, &point) = self
                .p
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.distance_squared(q).total_cmp(&b.distance_squared(q)))
                .context("empty mesh")?;
            return Ok(Hit {
                point,
                normal: n[i],
                vertex: i as u32,
            });
        }
        let (view, pixel) = s
            .split_once(':')
            .context("unknown landmark, use 'inspect' or VIEW:X,Y")?;
        let v = <View as ValueEnum>::from_str(view, false).map_err(anyhow::Error::msg)?;
        ensure!(v != View::Sheet, "select an individual view");
        let (x, y) = pixel.split_once(',').context("expected VIEW:X,Y pixels")?;
        let q = Vec2::new(x.parse()?, y.parse()?);
        ensure!(
            q.min_element() >= 0. && q.max_element() < SIZE as f32 && q.is_finite(),
            "outside view"
        );
        let frame = self.frame.unwrap_or_else(|| Frame::around(self.bounds()));
        let projected: Vec<_> = self.p.iter().map(|p| v.project(*p, frame)).collect();
        let mut depth = f32::NEG_INFINITY;
        let mut hit = None;
        for &f in &self.f {
            let [a, b, c] = f.map(|i| projected[i as usize]);
            let u = (b - a).truncate();
            let w = (c - a).truncate();
            let d = q - a.truncate();
            let det = u.perp_dot(w);
            if det.abs() < 1e-9 {
                continue;
            }
            let y = d.perp_dot(w) / det;
            let z = u.perp_dot(d) / det;
            let x = 1. - y - z;
            if x.min(y).min(z) < -1e-5 {
                continue;
            }
            let t = x * a.z + y * b.z + z * c.z;
            if t <= depth {
                continue;
            }
            depth = t;
            let interp = |arr: &[Vec3]| {
                arr[f[0] as usize] * x + arr[f[1] as usize] * y + arr[f[2] as usize] * z
            };
            let vertex = if x >= y && x >= z {
                f[0]
            } else if y >= z {
                f[1]
            } else {
                f[2]
            };
            hit = Some(Hit {
                vertex,
                point: interp(&self.p),
                normal: interp(n).normalize_or_zero(),
            });
        }
        hit.with_context(|| format!("{s} misses the surface"))
    }
    pub fn anchors(&self) -> impl FnMut(&str) -> Result<usize> + '_ {
        let mut normals = None;
        let mut vertices = self.marks.clone();
        move |at| {
            if let Some(&i) = vertices.get(at) {
                return Ok(i as usize);
            }
            let i = self
                .resolve(at, normals.get_or_insert_with(|| self.normals()))?
                .vertex;
            vertices.insert(at.to_owned(), i);
            Ok(i as usize)
        }
    }
    pub fn deform(&mut self, points: Vec<Vec3>) -> Result<Deformation> {
        ensure!(
            points.len() == self.p.len() && points.iter().all(|p| p.is_finite()),
            "non-finite deformation"
        );
        let mut stats = Deformation::default();
        for (p, q) in points.iter().zip(&self.p) {
            if p != q {
                stats.changed_vertices += 1;
                stats.max_move_mm = stats.max_move_mm.max(p.distance(*q));
            }
        }
        if stats.changed_vertices == 0 {
            return Ok(stats);
        }
        for f in &self.f {
            let [a, b, c] = f.map(|i| self.p[i as usize]);
            let [x, y, z] = f.map(|i| points[i as usize]);
            if (a, b, c) == (x, y, z) {
                continue;
            }
            let before = (b - a).cross(c - a);
            let after = (y - x).cross(z - x);
            ensure!(
                before.length_squared() == 0. || before.dot(after) > before.length_squared() * 1e-6,
                "deformation collapses or turns a triangle near {a}, broaden the support or reduce displacement"
            );
        }
        crate::crossings::Guard::check_motion(self, &points)?;
        self.sphere = None;
        self.shading = None;
        self.p = points;
        Ok(stats)
    }
    pub fn bounds(&self) -> [Vec3; 2] {
        [
            self.p.iter().copied().reduce(Vec3::min).unwrap(),
            self.p.iter().copied().reduce(Vec3::max).unwrap(),
        ]
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.p.is_empty() && !self.f.is_empty(), "empty mesh");
        ensure!(
            self.colors.len() == self.p.len()
                && self
                    .colors
                    .iter()
                    .all(|c| c.is_finite() && c.min_element() >= 0. && c.max_element() <= 1.),
            "invalid vertex colors"
        );
        if self.p.iter().any(|v| !v.is_finite()) {
            bail!("invalid vertex after edit")
        }
        Ok(())
    }
}
