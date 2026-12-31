use crate::{mesh::Mesh, scene, scene::Objects};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use glam::{DVec2, DVec3};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Clone, Copy, ValueEnum)]
enum Axis {
    X,
    Y,
    Z,
}
#[derive(Args)]
pub struct Rings {
    #[arg(long, required = true, value_delimiter = ',')]
    objects: Vec<String>,
    #[arg(long, value_enum)]
    axis: Axis,
    #[arg(long, allow_hyphen_values = true)]
    start: f64,
    #[arg(long, allow_hyphen_values = true)]
    end: f64,
    #[arg(long)]
    rings: usize,
    #[arg(long)]
    sides: usize,
    #[arg(long, help = "Transfer radius in mm")]
    radius: f64,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Fix these zero-based ring numbers on every object"
    )]
    pin_rings: Vec<usize>,
}

impl Rings {
    fn sample(&self, mesh: &Mesh, level: f64) -> Result<Vec<DVec3>> {
        let (u, v, h) = match self.axis {
            Axis::X => (1, 2, 0),
            Axis::Y => (0, 2, 1),
            Axis::Z => (0, 1, 2),
        };
        let mut segments = Vec::new();
        let mut low = DVec2::splat(f64::INFINITY);
        let mut high = -low;
        for &face in &mesh.f {
            let p = face.map(|i| mesh.p[i as usize].as_dvec3());
            let mut prev = None;
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                if (a[h] > level) == (b[h] > level) {
                    continue;
                }
                let q = a.lerp(b, (level - a[h]) / (b[h] - a[h]));
                let q = DVec2::new(q[u], q[v]);
                low = low.min(q);
                high = high.max(q);
                if let Some(other) = prev {
                    segments.push((other, q));
                }
                prev = Some(q);
            }
        }
        ensure!(
            !segments.is_empty(),
            "empty slice at {level} mm, use interior planes"
        );
        let center = (low + high) * 0.5;
        (0..self.sides)
            .map(|j| {
                let ray = DVec2::from_angle(std::f64::consts::TAU * j as f64 / self.sides as f64);
                let mut far = 0_f64;
                for &(a, b) in &segments {
                    let edge = b - a;
                    let det = ray.perp_dot(edge);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let t = (a - center).perp_dot(ray) / det;
                    if (-1e-9..=1. + 1e-9).contains(&t) {
                        far = far.max((a - center).perp_dot(edge) / det);
                    }
                }
                ensure!(far > 1e-8, "missing ray {j} at {level} mm");
                let hit = center + ray * far;
                let mut p = DVec3::ZERO;
                p[u] = hit.x;
                p[v] = hit.y;
                p[h] = level;
                Ok(p)
            })
            .collect()
    }
    pub fn run(&self, parts: &Objects) -> Result<Value> {
        let names = scene::selection(parts, &self.objects)?;
        ensure!(
            self.start.is_finite()
                && self.end.is_finite()
                && self.start != self.end
                && self.radius.is_finite()
                && self.radius > 0.,
            "invalid range or radius"
        );
        ensure!(
            (2..=4096).contains(&self.rings)
                && (3..=1024).contains(&self.sides)
                && names.len() <= 1_000_000 / (self.rings * self.sides),
            "invalid proxy dimensions"
        );
        let fixed: BTreeSet<_> = self.pin_rings.iter().copied().collect();
        ensure!(
            fixed.len() == self.pin_rings.len() && fixed.last().is_none_or(|&n| n < self.rings),
            "invalid or duplicate pin ring"
        );
        let mut points = vec![];
        let mut triangles = vec![];
        let mut pins = vec![];
        let mut bindings = vec![];
        let flip = (self.end < self.start) ^ matches!(self.axis, Axis::Y);
        for name in names {
            let first = points.len();
            for i in 0..self.rings {
                let level =
                    self.start + (self.end - self.start) * i as f64 / (self.rings - 1) as f64;
                let base = points.len();
                points.extend(
                    self.sample(&parts[name], level)
                        .with_context(|| format!("sampling {name} ring {i}"))?,
                );
                if fixed.contains(&i) {
                    pins.extend(base..points.len());
                }
                if i == 0 {
                    continue;
                }
                for j in 0..self.sides {
                    let a = base + j;
                    let b = base + (j + 1) % self.sides;
                    let (c, d) = (a - self.sides, b - self.sides);
                    let pair = if (i + j) % 2 == 0 {
                        [[c, d, b], [c, b, a]]
                    } else {
                        [[c, d, a], [d, b, a]]
                    };
                    for mut tri in pair {
                        if flip {
                            tri.swap(1, 2);
                        }
                        triangles.push(tri);
                    }
                }
            }
            bindings.push(json!({"objects":[name],"nodes":(first..points.len()).collect::<Vec<_>>(),"radius":self.radius}));
        }
        Ok(json!({"points":points,"triangles":triangles,"pins":pins,"bindings":bindings}))
    }
}
