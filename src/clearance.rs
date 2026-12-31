use crate::{
    mesh::parse_vec,
    probe, scene,
    scene::{Edit, Objects, Project},
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use glam::{IVec2, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[group(id = "ClearanceArgs")]
pub struct Clearance {
    pub name: String,
    #[arg(long, value_delimiter = ',', required = true)]
    objects: Vec<String>,
    #[arg(long, value_delimiter = ',', required = true)]
    against: Vec<String>,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true,help="Outward projection direction")]
    along: Vec3,
    #[arg(long, help = "Minimum signed gap in mm")]
    gap: f32,
    #[arg(
        long,
        default_value_t = 0.,
        help = "Local displacement grid spacing in mm, zero moves as a rigid set"
    )]
    #[serde(default)]
    radius: f32,
    #[arg(
        long,
        help = "Keep the closest sample at the exact gap, rigid sets only"
    )]
    #[serde(default)]
    fit: bool,
    #[arg(long, help = "Reject corrections larger than this many mm")]
    limit: Option<f32>,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
    low: Option<Vec3>,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
    high: Option<Vec3>,
}

#[derive(Serialize)]
pub struct Report {
    gap_mm: f32,
    before_mm: f32,
    after_mm: f32,
    max_move_mm: f32,
    samples: usize,
    hits: usize,
    moved_vertices: usize,
    closest_before: Sample,
    closest_after: Option<Sample>,
}

#[derive(Serialize, Debug)]
struct Sample {
    object: String,
    vertex: usize,
    point_mm: Vec3,
    against: String,
    gap_mm: f32,
}

struct Contacts {
    closest: Sample,
    hits: Vec<(Vec3, f32)>,
}

struct Binding<'a> {
    spec: &'a Clearance,
    moving: BTreeSet<String>,
    targets: BTreeSet<String>,
    samples: Vec<(String, Vec<usize>)>,
}

fn select(parts: &Objects, patterns: &[String]) -> Result<BTreeSet<String>> {
    Ok(scene::selection(parts, patterns)?
        .into_iter()
        .map(str::to_owned)
        .collect())
}

impl Clearance {
    fn bind(&self, parts: &Objects) -> Result<Binding<'_>> {
        ensure!(
            !self.name.is_empty() && self.along.normalize_or_zero().is_normalized(),
            "invalid name or direction"
        );
        ensure!(
            self.gap.is_finite()
                && self.gap >= 0.
                && self.radius.is_finite()
                && self.radius >= 0.
                && self.limit.is_none_or(|d| d.is_finite() && d >= 0.),
            "expected nonnegative gap, radius and limit"
        );
        ensure!(
            !self.fit || self.radius == 0.,
            "fit requires rigid movement"
        );
        let (low, high) = self.bounds();
        ensure!(
            low.is_finite() && high.is_finite() && low.cmple(high).all(),
            "invalid sample bounds"
        );
        let moving = select(parts, &self.objects)?;
        let targets = select(parts, &self.against)?;
        ensure!(
            moving.is_disjoint(&targets),
            "cannot constrain an object against itself"
        );
        let samples = moving
            .iter()
            .map(|name| {
                let indices = parts[name]
                    .p
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| (p.cmpge(low).all() && p.cmple(high).all()).then_some(i))
                    .collect();
                (name.clone(), indices)
            })
            .collect();
        Ok(Binding {
            spec: self,
            moving,
            targets,
            samples,
        })
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        (
            self.low.unwrap_or(Vec3::splat(f32::MIN)),
            self.high.unwrap_or(Vec3::splat(f32::MAX)),
        )
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

struct Field {
    axis: Vec3,
    side: Vec3,
    pitch: f32,
    nodes: HashMap<IVec2, f32>,
}

impl Field {
    fn cell(&self, p: Vec3) -> (IVec2, Vec2) {
        let q = Vec2::new(self.axis.dot(p), self.side.dot(p)) / self.pitch;
        let k = q.floor();
        (k.as_ivec2(), q - k)
    }
    fn raise(&mut self, p: Vec3, d: f32) -> Result<()> {
        let (k, _) = self.cell(p);
        ensure!(
            k.max_element() < i32::MAX && k.min_element() > i32::MIN,
            "clearance grid overflow"
        );
        for offset in [IVec2::ZERO, IVec2::X, IVec2::Y, IVec2::ONE] {
            let node = self.nodes.entry(k + offset).or_default();
            *node = node.max(d);
        }
        Ok(())
    }
    fn value(&self, p: Vec3) -> f32 {
        let (k, t) = self.cell(p);
        if k.max_element() == i32::MAX {
            return 0.;
        }
        let at = |key| self.nodes.get(&key).copied().unwrap_or_default();
        let row = |key| at(key) * (1. - smooth(t.x)) + at(key + IVec2::X) * smooth(t.x);
        row(k) * (1. - smooth(t.y)) + row(k + IVec2::Y) * smooth(t.y)
    }
}

impl Binding<'_> {
    fn contact(&self, parts: &Objects) -> Result<Contacts> {
        let points: Vec<_> = self
            .samples
            .iter()
            .flat_map(|(name, indices)| {
                let p = &parts[name].p;
                indices.iter().map(|&i| p[i])
            })
            .collect();
        ensure!(!points.is_empty(), "no selected source vertices in bounds");
        let targets = self.targets.iter().map(|name| (name, &parts[name]));
        let hits = probe::hits(targets, &points, self.spec.along)?;
        let mut samples = self
            .samples
            .iter()
            .flat_map(|(name, indices)| indices.iter().map(move |&vertex| (name, vertex)));
        let (index, (offset, against)) = hits
            .iter()
            .enumerate()
            .filter_map(|(i, h)| h.map(|v| (i, v)))
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0))
            .context("no projected overlap with target")?;
        let (name, vertex) = samples.nth(index).context("invalid contact index")?;
        let closest = Sample {
            object: name.clone(),
            vertex,
            point_mm: points[index],
            against: against.clone(),
            gap_mm: -offset,
        };
        let hits = points
            .into_iter()
            .zip(hits)
            .filter_map(|(p, h)| h.map(|(o, _)| (p, -o)))
            .collect();
        Ok(Contacts { closest, hits })
    }
    fn apply(&self, parts: &mut Objects) -> Result<Report> {
        let c = self.spec;
        let n = c.along.normalize();
        let axis = n.any_orthonormal_vector();
        let contacts = self.contact(parts)?;
        let before = contacts.closest.gap_mm;
        let rigid = c.gap - before;
        let mut field = Field {
            axis,
            side: n.cross(axis),
            pitch: c.radius,
            nodes: HashMap::new(),
        };
        if c.radius > 0. {
            for &(p, d) in &contacts.hits {
                if d < c.gap {
                    field.raise(p, c.gap - d)?;
                }
            }
        }
        let mut report = Report {
            gap_mm: c.gap,
            before_mm: before,
            after_mm: before,
            max_move_mm: 0.,
            hits: contacts.hits.len(),
            closest_before: contacts.closest,
            closest_after: None,
            samples: self.samples.iter().map(|(_, v)| v.len()).sum(),
            moved_vertices: 0,
        };
        let (low, high) = c.bounds();
        if rigid <= 0. && !c.fit {
            return Ok(report);
        }
        ensure!(
            c.limit.is_none_or(|limit| rigid.abs() <= limit),
            "required correction {rigid} mm exceeds limit at {:?}",
            report.closest_before
        );
        for name in &self.moving {
            let mesh = parts.get_mut(name).unwrap();
            let sphere = mesh.sphere;
            let positions = mesh
                .p
                .iter()
                .map(|p| {
                    let amount = if c.radius == 0. {
                        rigid
                    } else {
                        let distance = p.distance(p.clamp(low, high));
                        field.value(*p) * (1. - smooth(distance / c.radius))
                    };
                    *p + n * amount
                })
                .collect();
            let change = mesh.deform(positions).with_context(|| name.clone())?;
            if c.radius == 0. {
                mesh.sphere = sphere.map(|(p, r)| (p + n * rigid, r));
            }
            report.max_move_mm = report.max_move_mm.max(change.max_move_mm);
            report.moved_vertices += change.changed_vertices;
        }
        Ok(report)
    }
}

pub fn evaluate(project: &Project, parts: &mut Objects) -> Result<BTreeMap<String, Report>> {
    let mut active = Vec::<&Clearance>::new();
    for step in project.history[..project.cursor]
        .iter()
        .flat_map(Edit::steps)
    {
        match step {
            Edit::Clearance(rule) => {
                active.retain(|r| r.name != rule.name);
                active.push(rule);
            }
            Edit::Release { name } => {
                let i = active
                    .iter()
                    .position(|r| r.name == *name)
                    .with_context(|| format!("unknown clearance {name}"))?;
                active.remove(i);
            }
            _ => {}
        }
    }
    let mut pending = active
        .into_iter()
        .map(|rule| {
            rule.bind(parts)
                .with_context(|| format!("clearance {}", rule.name))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut results = BTreeMap::new();
    let mut applied = Vec::new();
    while !pending.is_empty() {
        let i = pending
            .iter()
            .position(|b| {
                pending
                    .iter()
                    .all(|other| b.targets.is_disjoint(&other.moving))
            })
            .context("cyclic clearance dependencies")?;
        let binding = pending.remove(i);
        let name = &binding.spec.name;
        let stats = binding
            .apply(parts)
            .with_context(|| format!("clearance {name}"))?;
        results.insert(name.clone(), stats);
        applied.push(binding);
    }
    for b in applied {
        let c = b.spec;
        let hits = b
            .contact(parts)
            .with_context(|| format!("checking clearance {}", c.name))?;
        let report = results.get_mut(&c.name).unwrap();
        report.after_mm = hits.closest.gap_mm;
        report.closest_after = Some(hits.closest);
        let diff = report.after_mm - c.gap;
        ensure!(
            diff >= -0.001 && (!c.fit || diff <= 0.001),
            "clearance {} conflicts with another rule, final gap {} mm at {:?}",
            c.name,
            report.after_mm,
            report.closest_after
        );
    }
    Ok(results)
}
