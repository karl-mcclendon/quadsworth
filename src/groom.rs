mod rod;
#[cfg(test)]
mod tests;
use crate::{
    collider::{Environment, Obstacle},
    mesh::{Deformation, Mesh},
    scene::{self, Objects},
    surface::Loft,
};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    f32::consts::{PI, TAU},
};

#[derive(
    schemars::JsonSchema, Clone, Copy, Default, clap::ValueEnum, Serialize, Deserialize, PartialEq,
)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    Game,
    Stylized,
    #[default]
    Studio,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Groom {
    name: String,
    #[serde(default)]
    seed: u64,
    #[serde(default)]
    pub detail: Detail,
    regions: Vec<Region>,
    simulation: Option<Simulation>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    name: String,
    surface: Option<String>,
    #[schemars(with = "[f32; 3]")]
    color: Vec3,
    guides: Vec<Guide>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guide {
    name: String,
    path: Vec<[f32; 5]>,
    #[schemars(with = "[f32; 3]")]
    outward: Vec3,
    #[schemars(with = "Option<Vec<[f32; 3]>>")]
    normals: Option<Vec<Vec3>>,
    #[serde(default)]
    twist_deg: f32,
    stiffness: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pins: Vec<usize>,
    ridges: Option<usize>,
    children: Option<usize>,
    fibers: Option<usize>,
    frizz_mm: Option<f32>,
    #[serde(default)]
    flyaway_mm: f32,
    clumping: Option<f32>,
    fiber_radius_mm: Option<f32>,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Simulation {
    steps: usize,
    #[schemars(with = "[f64; 3]")]
    acceleration: DVec3,
    stiffness: f64,
    damping: f64,
    friction: f64,
    radius_scale: f64,
    obstacles: Vec<Obstacle>,
}

impl Default for Simulation {
    fn default() -> Self {
        Self {
            steps: 100,
            acceleration: DVec3::new(0., -9810., 0.),
            stiffness: 0.1,
            damping: 0.35,
            friction: 0.25,
            radius_scale: 1.,
            obstacles: vec![],
        }
    }
}

impl Simulation {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=600).contains(&self.steps)
                && self.acceleration.is_finite()
                && [
                    self.stiffness,
                    self.damping,
                    self.radius_scale,
                    self.friction
                ]
                .iter()
                .all(|v| (0.0..=1.0).contains(v)),
            "invalid guide simulation settings"
        );
        Ok(())
    }
}

struct Strand<'a> {
    name: String,
    guide: &'a Guide,
    color: Vec3,
    rest: Vec<DVec3>,
    x: Vec<DVec3>,
    snap: f64,
    stats: rod::Stats,
}

struct Section {
    center: Vec3,
    wide: Vec3,
    deep: Vec3,
    t: f32,
}

impl Guide {
    fn validate(&self) -> Result<()> {
        ensure!(
            (2..=2048).contains(&self.path.len())
                && self
                    .path
                    .iter()
                    .all(|p| p.iter().all(|v| v.is_finite()) && p[3] > 0. && p[4] > 0.),
            "expected positive guide half-width and depth"
        );
        let mut pinned = HashSet::new();
        ensure!(
            self.pins
                .iter()
                .all(|&i| i > 0 && i < self.path.len() && pinned.insert(i)),
            "expected unique pin indices after the root"
        );
        ensure!(
            self.normals
                .as_ref()
                .is_none_or(|n| n.len() == self.path.len())
                && self.outward.is_finite()
                && self.twist_deg.is_finite(),
            "expected one normal per control and finite orientation"
        );
        ensure!(
            self.stiffness.is_none_or(|v| (0.0..=1.).contains(&v))
                && self.ridges.unwrap_or(0) <= 24
                && self.children.unwrap_or(0) <= 32
                && self.fibers.unwrap_or(0) <= 512
                && self.flyaway_mm.is_finite()
                && self.flyaway_mm >= 0.
                && self.fiber_radius_mm.is_none_or(|v| v > 0. && v.is_finite())
                && self.clumping.is_none_or(|v| (0.0..=1.).contains(&v))
                && self.frizz_mm.is_none_or(|v| v >= 0. && v.is_finite()),
            "invalid guide detail, clumping or fiber dimensions"
        );
        Ok(())
    }

    fn sections(&self, x: &[DVec3]) -> Result<Vec<Section>> {
        let mut normal = self.outward;
        let mut last = None;
        let length: f64 = x.windows(2).map(|p| p[0].distance(p[1])).sum();
        let mut distance = 0.;
        let mut sections = vec![];
        for (i, &p) in x.iter().enumerate() {
            if i > 0 {
                distance += p.distance(x[i - 1]);
            }
            let t = (distance / length) as f32;
            let tangent = (x[(i + 1).min(x.len() - 1)] - x[i.saturating_sub(1)])
                .as_vec3()
                .try_normalize()
                .context("degenerate guide direction")?;
            if let Some(n) = &self.normals {
                normal = n[i];
            } else if let Some(prev) = last {
                normal = Quat::from_rotation_arc(prev, tangent) * normal;
            }
            normal = normal
                .reject_from_normalized(tangent)
                .try_normalize()
                .with_context(|| format!("invalid normal at control {i}"))?;
            last = Some(tangent);
            let outward = Quat::from_axis_angle(tangent, self.twist_deg.to_radians() * t) * normal;
            let wide = outward.cross(tangent) * self.path[i][3];
            let deep = outward * self.path[i][4];
            sections.push(Section {
                center: p.as_vec3(),
                wide,
                deep,
                t,
            });
        }
        Ok(sections)
    }
}

#[derive(Clone, Copy)]
enum Layer {
    Mass,
    Child(usize, usize),
    Fiber(usize, usize),
}

impl Layer {
    fn counts(self, detail: Detail, ridges: usize) -> (usize, usize) {
        match (detail, self) {
            (Detail::Game, _) => (10, 2),
            (Detail::Stylized, Self::Mass) => (24, 4),
            (_, Self::Mass) => ((ridges * 6).max(32), 7),
            (_, Self::Child(..)) => (14, 4),
            (_, Self::Fiber(..)) => (6, 4),
        }
    }

    fn build(
        self,
        sections: &[Section],
        guide: &Guide,
        name: &str,
        detail: Detail,
        color: Vec3,
        seed: u64,
    ) -> Result<Mesh> {
        let hash = blake3::hash(format!("{seed}:{name}").as_bytes());
        let rand = |i: usize| hash.as_bytes()[i] as f32 / 255.;
        let phase = TAU * rand(0);
        let ridges = guide.ridges.unwrap_or(5);
        let (cols, steps) = self.counts(detail, ridges);
        let mut rows = Vec::with_capacity(sections.len());
        for (i, s) in sections.iter().enumerate() {
            let t = s.t;
            let mut c = s.center;
            let mut w = s.wide;
            let mut d = s.deep;
            let wave = (phase + TAU * t).sin();
            if let Self::Child(index, n) | Self::Fiber(index, n) = self {
                let fine = matches!(self, Self::Fiber(..));
                let spread = if fine { 1.87 } else { 1.55 };
                let u = spread * ((index as f32 + 0.15 + rand(1) * 0.7) / n as f32 - 0.5);
                let offset = (u * (0.72 + 0.28 * t) + wave * 0.085).clamp(-0.96, 0.96);
                let v = (1. - offset * offset).sqrt();
                let lift = if fine {
                    0.95 + rand(2) * 0.20
                } else {
                    0.74 + rand(2) * 0.14
                };
                let frizz = guide.frizz_mm.unwrap_or(0.8) * t * (if fine { 1. } else { 0.34 });
                let right = w.normalize();
                let out = d.normalize();
                c += w * offset
                    + d * (v * lift)
                    + frizz * (right * wave + out * (rand(3) + 0.6 * wave));
                if fine {
                    let lift = guide.flyaway_mm * rand(10).powi(3) * (PI * t * 0.86).sin();
                    c += lift * (out * (0.8 + 0.35 * wave) + right * (u + 0.48 * wave));
                }
                if i + 1 == sections.len() {
                    let prev = &sections[i - 1];
                    let spread = (1. - guide.clumping.unwrap_or(0.75))
                        * (0.22 + 0.82 * rand(4))
                        * prev.wide.length().min(s.center.distance(prev.center));
                    c += right * (u * spread)
                        + out * spread * (rand(5) - 0.3)
                        + (s.center - prev.center) * (0.24 * rand(6) - 0.15);
                }
                if fine {
                    let radius = guide.fiber_radius_mm.unwrap_or(0.145)
                        * (0.6 + 0.8 * rand(7))
                        * (1. - 0.82 * t.powi(4));
                    w = right * radius;
                    d = out * radius * 0.8;
                } else {
                    w *= ((0.92 + 0.34 * rand(7)) / n as f32).min(0.55) * (1. - 0.44 * t.powi(3));
                    d *= 0.22 + rand(8) * 0.15;
                    w -= out * (offset * w.length() * 0.22);
                }
            }
            rows.push(
                (0..cols)
                    .map(|j| {
                        let a = TAU * j as f32 / cols as f32;
                        let (y, x) = a.sin_cos();
                        let relief = if matches!(self, Self::Mass)
                            && ridges > 0
                            && detail != Detail::Game
                        {
                            0.065 * y.abs() * (PI * ridges as f32 * x + phase + 0.85 * wave).cos()
                        } else {
                            0.
                        };
                        c + w * x + d * (y * (1. + relief))
                    })
                    .collect(),
            );
        }
        let mut mesh = Loft {
            name: name.into(),
            rows,
            steps,
            around: 1,
            closed: true,
            caps: true,
            flip: false,
            color,
        }
        .build()?;
        let n = mesh.p.len() - 2;
        let tone = match self {
            Self::Mass => 1.,
            Self::Child(..) => 0.81 + 0.45 * rand(9),
            Self::Fiber(..) => 0.83 + 0.86 * rand(9),
        };
        for (i, c) in mesh.colors.iter_mut().enumerate() {
            let row = if i == n { 0 } else { i.min(n - 1) / cols };
            let t = row as f32 / (n / cols - 1) as f32;
            let streak = if i < n {
                0.08 * (phase + TAU * (i % cols) as f32 * 3. / cols as f32).cos()
            } else {
                0.
            };
            *c = (*c * (tone * (0.62 + 0.48 * (1. - (1. - t).powi(3)) + streak))).min(Vec3::ONE);
        }
        Ok(mesh)
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

impl Groom {
    fn layers(&self, base: &str, g: &Guide) -> Vec<(Layer, String)> {
        let mut layers = vec![(Layer::Mass, base.to_string())];
        if self.detail != Detail::Game {
            let n = g.children.unwrap_or(2);
            layers.extend((0..n).map(|i| (Layer::Child(i, n), format!("{base}_s{}", i + 1))));
        }
        if self.detail == Detail::Studio {
            let n = g.fibers.unwrap_or(8);
            layers.extend((0..n).map(|i| (Layer::Fiber(i, n), format!("{base}_f{}", i + 1))));
        }
        layers
    }
    pub(crate) fn families(&self) -> Vec<(String, String, usize)> {
        let mut out = vec![];
        for region in &self.regions {
            for g in &region.guides {
                let base = format!("{}_{}_{}", self.name, region.name, g.name);
                for (layer, name) in self.layers(&base, g) {
                    out.push((
                        name,
                        base.clone(),
                        layer.counts(self.detail, g.ridges.unwrap_or(5)).0,
                    ));
                }
            }
        }
        out
    }
    fn generate(&self, parts: &Objects, positions: bool) -> Result<(Objects, Deformation)> {
        ensure!(
            valid_name(&self.name) && !self.regions.is_empty(),
            "expected a groom name and regions"
        );
        let mut out = Objects::new();
        let mut report = Deformation::default();
        let mut budget = 16_000_000usize;
        let mut regions = HashSet::new();
        let mut strands = Vec::new();
        let mut solve_budget = 16_000_000usize;
        let collision = if let Some(sim) = &self.simulation {
            sim.validate()?;
            Environment::build(parts, &sim.obstacles)?
        } else {
            Environment::default()
        };
        for region in &self.regions {
            ensure!(
                valid_name(&region.name)
                    && regions.insert(&region.name)
                    && !region.guides.is_empty(),
                "invalid or duplicate region {}",
                region.name
            );
            let support = region
                .surface
                .as_ref()
                .map(|name| Environment::build(parts, &[Obstacle::support(vec![name.clone()])]))
                .transpose()?;
            for g in &region.guides {
                let base = format!("{}_{}_{}", self.name, region.name, g.name);
                ensure!(valid_name(&g.name), "invalid guide name {base}");
                ensure!(
                    self.simulation.is_some() || (g.pins.is_empty() && g.stiffness.is_none()),
                    "pins and stiffness require simulation on {base}"
                );
                g.validate().with_context(|| base.clone())?;
                let mut rest: Vec<_> = g
                    .path
                    .iter()
                    .map(|p| Vec3::from_slice(&p[..3]).as_dvec3())
                    .collect();
                let authored = rest[0];
                if let Some(s) = &support {
                    rest[0] = s.nearest(authored).context("no root surface")?.1;
                }
                ensure!(
                    rest.windows(2).all(|p| p[0].distance(p[1]) > 1e-5),
                    "coincident controls in {base}"
                );
                if let Some(sim) = &self.simulation {
                    solve_budget = solve_budget
                        .checked_sub(sim.steps * rest.len())
                        .context("groom exceeds 16M simulation samples")?;
                }
                strands.push(Strand {
                    name: base,
                    guide: g,
                    color: g.color.unwrap_or(region.color),
                    snap: rest[0].distance(authored),
                    x: rest.clone(),
                    rest,
                    stats: rod::Stats::default(),
                });
            }
        }
        if let Some(sim) = &self.simulation {
            rod::settle(&mut strands, sim, &collision)?;
        }
        for Strand {
            name: base,
            guide: g,
            color,
            rest,
            x,
            snap,
            stats,
        } in strands
        {
            let sections = g.sections(&x).with_context(|| base.clone())?;
            let mut emit = |layer: Layer, name: String| -> Result<()> {
                ensure!(!parts.contains_key(&name), "duplicate object {name}");
                let (cols, steps) = layer.counts(self.detail, g.ridges.unwrap_or(5));
                budget = budget
                    .checked_sub(cols * ((x.len() - 1) * steps + 1) + 2)
                    .context("groom exceeds 16M vertices")?;
                let mesh = layer
                    .build(
                        &sections,
                        g,
                        &name[self.name.len() + 1..],
                        self.detail,
                        color,
                        self.seed,
                    )
                    .with_context(|| name.clone())?;
                scene::insert(&mut out, &name, mesh)
            };
            let layers = self.layers(&base, g);
            let children = layers
                .iter()
                .filter(|(l, _)| matches!(l, Layer::Child(..)))
                .count();
            let fibers = layers.len() - 1 - children;
            for (layer, name) in layers {
                emit(layer, name)?;
            }
            let shift = x
                .iter()
                .zip(&rest)
                .map(|(a, b)| a.distance(*b))
                .fold(0., f64::max);
            let error = x
                .windows(2)
                .zip(rest.windows(2))
                .map(|(a, b)| (a[1].distance(a[0]) - b[1].distance(b[0])).abs())
                .fold(0., f64::max);
            report.max_error_mm = report.max_error_mm.max(error);
            report.max_move_mm = report.max_move_mm.max(shift as f32);
            let mut metric = json!({
                "guide":base, "children":children, "fibers":fibers,
                "root_snap_mm":snap,
                "max_move_mm":shift, "max_length_error_mm":error
            });
            if let Some(sim) = &self.simulation
                && !sim.obstacles.is_empty()
            {
                let radii: Vec<_> = g
                    .path
                    .iter()
                    .skip(1)
                    .map(|p| p[4] as f64 * sim.radius_scale)
                    .collect();
                let mut contact = collision.measure(&x[1..], &radii);
                if let Some(i) = contact["worst_contact"]["node"].as_u64() {
                    contact["worst_contact"]["node"] = json!(i + 1);
                }
                metric["contact"] = contact;
            }
            if self.simulation.is_some() {
                metric["pins"] = json!(g.pins);
                metric["settling"] = serde_json::to_value(stats)?;
                metric["tip_delta_mm"] = json!(x.last().unwrap() - *rest.last().unwrap());
            }
            if positions {
                metric["positions"] = json!(x);
            }
            report.simulations.push(metric);
        }
        report.changed_vertices = out.values().map(|m| m.p.len()).sum();
        Ok((out, report))
    }

    pub fn preview(&self, parts: &Objects, positions: bool) -> Result<Value> {
        let (meshes, report) = self.generate(parts, positions)?;
        Ok(
            json!({"detail":self.detail,"objects":meshes.len(),"vertices":report.changed_vertices,"triangles":meshes.values().map(|m|m.f.len()).sum::<usize>(),"guides":report.simulations,"max_move_mm":report.max_move_mm,"max_length_error_mm":report.max_error_mm}),
        )
    }

    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        let (meshes, report) = self.generate(parts, false)?;
        parts.extend(meshes);
        Ok(report)
    }
}
