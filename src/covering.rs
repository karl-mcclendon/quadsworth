use crate::{
    collider::Projector,
    mesh::Mesh,
    scene::{self, Objects},
    surface::Loft,
};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conform {
    name: String,
    surface: String,
    #[schemars(with = "Vec<Vec<[f32; 3]>>")]
    rows: Vec<Vec<Vec3>>,
    #[schemars(with = "Option<[f32; 3]>")]
    origin_mm: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    along: Option<Vec3>,
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    cap_start: bool,
    steps: usize,
    around: usize,
    offset_mm: f32,
    thickness_mm: f32,
    #[serde(default)]
    taper_mm: f32,
    edge_offset_mm: Option<f32>,
    #[schemars(with = "[f32; 3]")]
    color: Vec3,
}

fn projector(parts: &Objects, name: &str) -> Result<Projector> {
    let m = parts
        .get(name)
        .with_context(|| format!("missing support surface {name}"))?;
    Projector::new(m, name)
}

fn distances(points: &[Vec3], cols: usize, closed: bool, cap: bool) -> Vec<f32> {
    let mut dist = vec![f32::INFINITY; points.len()];
    let mut scan = |start: usize, step: usize, n: usize, from_start: bool| {
        let mut a = 0.;
        let mut b = 0.;
        for j in 0..n {
            let i = start + j * step;
            let k = start + (n - 1 - j) * step;
            if j > 0 {
                a += points[i].distance(points[i - step]);
                b += points[k].distance(points[k + step]);
            }
            if from_start {
                dist[i] = dist[i].min(a);
            }
            dist[k] = dist[k].min(b);
        }
    };
    for j in 0..cols {
        scan(j, cols, points.len() / cols, !cap);
    }
    if !closed {
        for j in (0..points.len()).step_by(cols) {
            scan(j, 1, cols, true);
        }
    }
    dist
}

pub(crate) fn thicken(mut mesh: Mesh, back: Vec<Vec3>) -> Result<Mesh> {
    let n = mesh.p.len() as u32;
    let mut edges = BTreeMap::new();
    for &[a, b, c] in &mesh.f {
        for (u, v) in [(a, b), (b, c), (c, a)] {
            if edges.remove(&(v, u)).is_none() {
                ensure!(
                    edges.insert((u, v), ()).is_none(),
                    "inconsistent shell winding"
                );
            }
        }
    }
    mesh.p.extend(back);
    mesh.colors.resize(mesh.p.len(), mesh.colors[0]);
    mesh.mask.resize(mesh.p.len(), 0.);
    for i in 0..mesh.f.len() {
        let [a, b, c] = mesh.f[i];
        mesh.f.push([a + n, c + n, b + n]);
    }
    for ((a, b), _) in edges {
        mesh.f.extend([[b, a, a + n], [b, a + n, b + n]]);
    }
    mesh.check()?;
    crate::crossings::Guard::check_result(&mesh)?;
    for f in &mesh.f {
        let [a, b, c] = f.map(|i| mesh.p[i as usize].as_dvec3());
        ensure!(
            (b - a).cross(c - a).length_squared() > 1e-22,
            "collapsed shell face, adjust projection or thickness"
        );
    }
    Ok(mesh)
}

impl Conform {
    pub fn run(&self, parts: &mut Objects) -> Result<()> {
        let edge = self
            .edge_offset_mm
            .unwrap_or(self.offset_mm - self.thickness_mm * 0.95);
        ensure!(
            self.origin_mm.is_none() || self.along.is_none(),
            "choose one projection"
        );
        ensure!(
            self.closed || !self.cap_start,
            "cap_start requires closed rows"
        );
        ensure!(
            self.thickness_mm > 0.
                && self.taper_mm >= 0.
                && (self.taper_mm > 0. || self.edge_offset_mm.is_none())
                && edge > self.offset_mm - self.thickness_mm
                && edge <= self.offset_mm,
            "invalid thickness or taper"
        );
        let surface = projector(parts, &self.surface)?;
        let mut mesh = Loft {
            name: self.name.clone(),
            rows: self.rows.clone(),
            steps: self.steps,
            around: self.around,
            closed: self.closed,
            caps: false,
            flip: false,
            color: self.color,
        }
        .build()?;
        let cols = (self.rows[0].len() - usize::from(!self.closed)) * self.around
            + usize::from(!self.closed);
        let mut normals = Vec::new();
        for (i, p) in mesh.p.iter_mut().enumerate() {
            let q = p.as_dvec3();
            let hit = if let Some(origin) = self.origin_mm {
                surface.ray(origin.as_dvec3(), q - origin.as_dvec3())
            } else if let Some(d) = self.along {
                surface.ray(q, d.as_dvec3())
            } else {
                Some(q)
            }
            .with_context(|| format!("{} projection missed at sample {i}", self.name))?;
            let (point, normal) = surface.sample(hit)?;
            *p = point.as_vec3();
            normals.push(normal.as_vec3());
        }
        let mut dist = distances(&mesh.p, cols, self.closed, self.cap_start);
        if self.cap_start {
            let q = mesh.p[..cols].iter().map(|v| v.as_dvec3()).sum::<DVec3>() / cols as f64;
            let (p, n) = surface.sample(q)?;
            let id = mesh.p.len() as u32;
            mesh.p.push(p.as_vec3());
            dist.push(f32::INFINITY);
            normals.push(n.as_vec3());
            for i in 0..cols as u32 {
                mesh.f.push([id, (i + 1) % cols as u32, i]);
            }
        }
        let mut back = Vec::with_capacity(mesh.p.len());
        for ((p, n), d) in mesh.p.iter_mut().zip(&normals).zip(dist) {
            let t = if self.taper_mm == 0. {
                1.
            } else {
                (d / self.taper_mm).min(1.)
            };
            back.push(*p + *n * (self.offset_mm - self.thickness_mm));
            *p += *n * (edge + (self.offset_mm - edge) * (t * t * (3. - 2. * t)));
        }
        let orientation = mesh
            .f
            .iter()
            .map(|f| {
                let [a, b, c] = f.map(|i| mesh.p[i as usize]);
                (b - a).cross(c - a).dot(normals[f[0] as usize])
            })
            .sum::<f32>();
        ensure!(
            orientation.is_finite() && orientation != 0.,
            "degenerate projected grid"
        );
        if orientation < 0. {
            for f in &mut mesh.f {
                f.swap(1, 2);
            }
        }
        scene::insert(parts, &self.name, thicken(mesh, back)?)
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exclusion {
    #[schemars(with = "[f32; 3]")]
    center_mm: Vec3,
    radius_mm: f32,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Distribute {
    name: String,
    surface: String,
    paths: Vec<Vec<[f32; 6]>>,
    count: usize,
    segments: usize,
    steps: usize,
    #[schemars(with = "Vec<[f32; 3]>")]
    colors: Vec<Vec3>,
    #[serde(default)]
    exclude: Vec<Exclusion>,
    density: Option<Vec<f32>>,
}

impl Distribute {
    pub fn run(&self, parts: &mut Objects) -> Result<()> {
        ensure!(
            !self.name.is_empty() && self.paths.len() >= 2 && !self.colors.is_empty(),
            "expected a prefix, at least two paths and a palette"
        );
        let n = self.paths[0].len();
        ensure!(
            n >= 2
                && self
                    .paths
                    .iter()
                    .all(|p| p.len() == n && p.iter().all(|v| v[4] > 0. && v[5] > 0.)),
            "expected matching paths with positive radii"
        );
        ensure!(
            (1..=65536).contains(&self.count)
                && (3..=512).contains(&self.segments)
                && (1..=256).contains(&self.steps)
                && n <= 16_000_000 / self.count / self.segments / self.steps,
            "invalid distribution size"
        );
        ensure!(
            self.exclude.iter().all(|e| e.radius_mm > 0.),
            "invalid exclusion radius"
        );
        let density = self
            .density
            .clone()
            .unwrap_or_else(|| vec![1.; self.paths.len() - 1]);
        ensure!(
            density.len() == self.paths.len() - 1 && density.iter().all(|w| *w > 0.),
            "expected one positive density per path interval"
        );
        let total = density.iter().map(|v| *v as f64).sum::<f64>();
        let surface = projector(parts, &self.surface)?;
        let mut added = 0;
        for i in 0..self.count {
            let mut s = if self.count == 1 {
                0.5
            } else {
                i as f64 / (self.count - 1) as f64
            } * total;
            let mut j = 0;
            while j + 1 < density.len() && s > density[j] as f64 {
                s -= density[j] as f64;
                j += 1;
            }
            let t = (s / density[j] as f64).clamp(0., 1.);
            let mut samples = Vec::with_capacity(n);
            for (a, b) in self.paths[j].iter().zip(&self.paths[j + 1]) {
                let at = |k: usize| a[k] as f64 * (1. - t) + b[k] as f64 * t;
                let (p, normal) = surface.sample(DVec3::new(at(0), at(1), at(2)))?;
                samples.push((p, normal, at(3), at(4), at(5)));
            }
            if self
                .exclude
                .iter()
                .any(|e| samples[0].0.distance(e.center_mm.as_dvec3()) <= e.radius_mm as f64)
            {
                continue;
            }
            let mut rows = Vec::with_capacity(n);
            for (k, &(p, normal, offset, width, depth)) in samples.iter().enumerate() {
                let d = samples[(k + 1).min(n - 1)].0 - samples[k.saturating_sub(1)].0;
                let axis = d.try_normalize().context("coincident path samples")?;
                let u = normal
                    .cross(axis)
                    .try_normalize()
                    .context("path normal to surface")?;
                let v = axis.cross(u);
                rows.push(
                    (0..self.segments)
                        .map(|h| {
                            let (sin, cos) =
                                (std::f64::consts::TAU * h as f64 / self.segments as f64).sin_cos();
                            (p + normal * offset + u * (width * cos) + v * (depth * sin)).as_vec3()
                        })
                        .collect(),
                );
            }
            let op = Loft {
                name: format!("{}{i}", self.name),
                rows,
                closed: true,
                caps: true,
                flip: false,
                color: self.colors[i % self.colors.len()],
                around: 1,
                steps: self.steps,
            };
            scene::insert(parts, &op.name, op.build()?)?;
            added += 1;
        }
        ensure!(added > 0, "all distribution roots excluded");
        Ok(())
    }
}
