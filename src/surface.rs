use crate::mesh::Mesh;
use anyhow::{Result, ensure};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loft {
    pub name: String,
    #[schemars(with = "Vec<Vec<[f32; 3]>>")]
    pub rows: Vec<Vec<Vec3>>,
    #[schemars(with = "[f32; 3]")]
    pub color: Vec3,
    pub steps: usize,
    pub around: usize,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub caps: bool,
    #[serde(default)]
    pub flip: bool,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sweep {
    pub name: String,
    pub path: Vec<[f32; 5]>,
    #[schemars(with = "[f32; 3]")]
    pub color: Vec3,
    pub segments: usize,
    pub steps: usize,
    #[schemars(with = "[f32; 3]")]
    pub up: Vec3,
    #[serde(default)]
    pub closed: bool,
}

fn size(n: usize, steps: usize, closed: bool) -> Result<usize> {
    ensure!(
        n >= if closed { 3 } else { 2 } && (1..=256).contains(&steps),
        "invalid control count or subdivisions"
    );
    Ok(if closed {
        n * steps
    } else {
        (n - 1) * steps + 1
    })
}

pub(crate) fn indices(i: usize, n: usize, closed: bool) -> [usize; 4] {
    let prev = if i == 0 && !closed {
        0
    } else {
        (i + n - 1) % n
    };
    let next = |k: usize| if closed { k % n } else { k.min(n - 1) };
    [prev, i, next(i + 1), next(i + 2)]
}

pub(crate) fn cubic([a, b, c, d]: [Vec3; 4], t: f32) -> Vec3 {
    let length = b.distance(c);
    let tangent = |u: Vec3, v: Vec3| {
        let x = u.length();
        let y = v.length();
        if x < 1e-7 || y < 1e-7 {
            return c - b;
        }
        (u * (y / x) + v * (x / y)) * (length / (x + y))
    };
    let s = 1. - t;
    b.lerp(c, t * t * (3. - 2. * t))
        + t * s * (s * tangent(b - a, c - b) - t * tangent(c - b, d - c))
}

pub(crate) fn finish(
    p: Vec<Vec3>,
    columns: usize,
    wrap: bool,
    looped: bool,
    caps: bool,
    reverse: bool,
    color: Vec3,
) -> Result<Mesh> {
    let rows = p.len() / columns;
    let mut m = Mesh {
        p,
        ..Mesh::default()
    };
    for i in 0..rows - usize::from(!looped) {
        for j in 0..columns - usize::from(!wrap) {
            let idx = |y: usize, x: usize| ((y % rows) * columns + x % columns) as u32;
            let [a, b, c, d] = [idx(i, j), idx(i, j + 1), idx(i + 1, j + 1), idx(i + 1, j)];
            m.f.extend([[a, b, c], [a, c, d]]);
        }
    }
    if caps {
        for row in [0, rows - 1] {
            let offset = row * columns;
            let center = m.p.len() as u32;
            m.p.push(m.p[offset..offset + columns].iter().sum::<Vec3>() / columns as f32);
            for j in 0..columns {
                let a = (offset + j) as u32;
                let b = (offset + (j + 1) % columns) as u32;
                m.f.push(if row == 0 {
                    [center, b, a]
                } else {
                    [center, a, b]
                });
            }
        }
    }
    if reverse {
        for tri in &mut m.f {
            tri.swap(1, 2);
        }
    }
    m.colors = vec![color; m.p.len()];
    m.mask = vec![0.; m.p.len()];
    m.check()?;
    Ok(m)
}

impl Loft {
    pub fn build(&self) -> Result<Mesh> {
        let rows = size(self.rows.len(), self.steps, false)?;
        let n = self.rows[0].len();
        let cols = size(n, self.around, self.closed)?;
        ensure!(
            rows <= 16_000_000 / cols && self.rows.iter().all(|r| r.len() == n),
            "expected a rectangular grid within 16M vertices"
        );
        ensure!(
            !self.caps || self.closed,
            "end caps require closed sections"
        );
        let mut points = Vec::with_capacity(rows * cols);
        let mut ring = vec![Vec3::ZERO; n];
        for i in 0..rows {
            let index = indices(i / self.steps, self.rows.len(), false);
            let t = (i % self.steps) as f32 / self.steps as f32;
            for (j, p) in ring.iter_mut().enumerate() {
                *p = cubic(index.map(|k| self.rows[k][j]), t);
            }
            for j in 0..cols {
                let index = indices(j / self.around, n, self.closed);
                points.push(cubic(
                    index.map(|k| ring[k]),
                    (j % self.around) as f32 / self.around as f32,
                ));
            }
        }
        finish(
            points,
            cols,
            self.closed,
            false,
            self.caps,
            self.flip == self.closed,
            self.color,
        )
    }
}

impl Sweep {
    pub fn build(&self) -> Result<Mesh> {
        let rows = size(self.path.len(), self.steps, self.closed)?;
        ensure!(
            (3..=512).contains(&self.segments) && rows <= 16_000_000 / self.segments,
            "invalid sweep resolution"
        );
        let path: Vec<_> = self
            .path
            .iter()
            .map(|q| Vec3::new(q[0], q[1], q[2]))
            .collect();
        let widths: Vec<_> = self.path.iter().map(|q| Vec2::new(q[3], q[4])).collect();
        ensure!(
            self.up.is_finite()
                && self.up.length_squared() > 0.
                && widths.iter().all(|r| r.is_finite() && r.min_element() > 0.),
            "sweep needs positive radii and a nonzero up vector"
        );
        let mut centers = Vec::with_capacity(rows);
        let mut radii = Vec::with_capacity(rows);
        for i in 0..rows {
            let idx = indices(i / self.steps, path.len(), self.closed);
            let t = (i % self.steps) as f32 / self.steps as f32;
            centers.push(cubic(idx.map(|k| path[k]), t));
            radii.push(widths[idx[1]].lerp(widths[idx[2]], t));
        }
        let mut tangents = Vec::with_capacity(rows);
        let mut axes = Vec::with_capacity(rows);
        for i in 0..rows {
            let [a, _, b, _] = indices(i, rows, self.closed);
            let t = (centers[b] - centers[a]).normalize_or_zero();
            ensure!(t.is_normalized(), "zero tangent near path sample {i}");
            let u = if i == 0 {
                self.up
                    .cross(t)
                    .try_normalize()
                    .unwrap_or_else(|| t.any_orthonormal_vector())
            } else {
                Quat::from_rotation_arc(tangents[i - 1], t) * axes[i - 1]
            };
            axes.push(t.cross(u).cross(t).normalize());
            tangents.push(t);
        }
        let mut twist = 0.;
        if self.closed {
            let t = tangents[0];
            let last = Quat::from_rotation_arc(tangents[rows - 1], t) * axes[rows - 1];
            twist = t.dot(last.cross(axes[0])).atan2(last.dot(axes[0]));
        }
        let mut points = Vec::with_capacity(rows * self.segments);
        for i in 0..rows {
            let u = Quat::from_axis_angle(tangents[i], twist * i as f32 / rows as f32) * axes[i];
            let v = tangents[i].cross(u);
            for j in 0..self.segments {
                let (s, c) = (std::f32::consts::TAU * j as f32 / self.segments as f32).sin_cos();
                points.push(centers[i] + u * (c * radii[i].x) + v * (s * radii[i].y));
            }
        }
        finish(
            points,
            self.segments,
            true,
            self.closed,
            !self.closed,
            false,
            self.color,
        )
    }
}
