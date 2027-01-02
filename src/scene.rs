use crate::{
    cache::Cache,
    fit::Fit,
    glb,
    mesh::{CLAY, Deformation, Frame, Mesh},
    sculpt::Stroke,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    f32::consts::{PI, TAU},
    path::{Path, PathBuf},
};
pub type Objects = BTreeMap<String, Mesh>;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Sphere {
    pub center: Vec3,
    pub radius: f32,
    pub segments: u32,
    pub color: Option<Vec3>,
}
impl Sphere {
    pub fn build(&self, n: u32) -> Result<Mesh> {
        ensure!(
            self.radius.is_finite() && self.radius > 0. && self.center.is_finite(),
            "invalid sphere"
        );
        ensure!(
            n >= 8 && n.is_multiple_of(4),
            "segments must be a multiple of four >=8"
        );
        let rings = n / 2;
        let count = u64::from(rings - 1) * u64::from(n) + 2;
        ensure!(count <= u64::from(u32::MAX), "32-bit index overflow");
        let mut m = Mesh::default();
        m.p.try_reserve_exact(count as usize)?;
        m.f.try_reserve_exact((count as usize - 2) * 2)?;
        m.p.push(self.center - Vec3::Y * self.radius);
        for row in 1..rings {
            let (s, c) = (PI * row as f32 / rings as f32).sin_cos();
            for j in 0..n {
                let (x, z) = (TAU * j as f32 / n as f32).sin_cos();
                m.p.push(self.center + Vec3::new(s * x, -c, s * z) * self.radius);
                let a = 1 + (row - 1) * n + j;
                let b = 1 + (row - 1) * n + (j + 1) % n;
                if row == 1 {
                    m.f.push([0, b, a]);
                }
                if row == rings - 1 {
                    m.f.push([a, b, count as u32 - 1]);
                } else {
                    m.f.extend([[a, b, a + n], [b, b + n, a + n]]);
                }
            }
        }
        m.p.push(self.center + Vec3::Y * self.radius);
        m.sphere = Some((self.center, self.radius));
        m.colors = vec![self.color.unwrap_or(CLAY); m.p.len()];
        m.mask = vec![0.; m.p.len()];
        m.check()?;
        Ok(m)
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Edit {
    Group {
        name: String,
        edits: Vec<Edit>,
    },
    Frame(Option<Frame>),
    Join(crate::join::Join),
    Volume(crate::join::Volume),
    Construct(Box<crate::construct::Construct>),
    Stitch(Box<crate::stitch::Stitch>),
    Remap(Box<crate::remap::Remap>),
    Revise(Box<crate::construct::Revise>),
    Parametric(Box<crate::parametric::Parametric>),
    #[serde(rename = "fit_curves")]
    FitCurves(Box<crate::distributed::Fit>),
    Field(Box<crate::field::Field>),
    Search(Box<crate::shape::Search>),
    Require(Box<crate::goals::Goal>),
    #[serde(rename = "drop_goal")]
    DropGoal {
        name: String,
    },
    Blend(Box<crate::shape::Blend>),
    Optimize(Box<crate::shape::Optimize>),
    Shell(Box<crate::shell::Shell>),
    Route(Box<crate::route::Route>),
    Assembly(Box<crate::assembly::Assembly>),
    Relations(Box<crate::relations::Relations>),
    Settle(Box<crate::settle::Settle>),
    Groom(Box<crate::groom::Groom>),
    Tailor(Box<crate::settle::pattern::Pattern>),
    Clearance(crate::clearance::Clearance),
    Release {
        name: String,
    },
    Stroke(Stroke),
    Relief(crate::relief::Relief),
    Density(u32),
    Mark {
        name: String,
        at: String,
        object: Option<String>,
    },
    Clear {
        object: Option<String>,
    },
    Sphere {
        name: String,
        #[schemars(with = "[f32; 3]")]
        center: Vec3,
        radius: f32,
        segments: u32,
        #[schemars(with = "Option<[f32; 3]>")]
        color: Option<Vec3>,
    },
    Mirror {
        object: String,
        name: String,
    },
    Paint {
        object: String,
        #[schemars(with = "[f32; 3]")]
        center: Vec3,
        #[schemars(with = "Vec<(f32, [f32; 3])>")]
        stops: Vec<(f32, Vec3)>,
        striation: Option<(u32, f32, u32)>,
        band: Option<[f32; 2]>,
    },
    Conform(Box<crate::covering::Conform>),
    Distribute(Box<crate::covering::Distribute>),
    Indexed(Box<crate::retopo::Indexed>),
    Replace(Box<crate::retopo::Indexed>),
    Loft(crate::surface::Loft),
    Sweep(crate::surface::Sweep),
    Transform {
        objects: Vec<String>,
        #[schemars(with = "[f32; 3]")]
        scale: Vec3,
        #[schemars(with = "[f32; 3]")]
        translate: Vec3,
    },
    Tint {
        object: String,
        #[schemars(with = "[f32; 3]")]
        multiply: Vec3,
    },
    Fit(Fit),
    Solve(crate::solve::Solve),
    Profile(crate::section::Profile),
    Unmark {
        object: String,
        name: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u32,
    pub source: Option<PathBuf>,
    pub primitive: Option<Sphere>,
    pub cursor: usize,
    pub history: Vec<Edit>,
}

pub fn select<'a>(parts: &'a mut Objects, name: Option<&str>) -> Result<&'a mut Mesh> {
    if name.is_none() && parts.len() == 1 {
        return Ok(parts.values_mut().next().unwrap());
    }
    let name = name.unwrap_or("base");
    parts
        .get_mut(name)
        .with_context(|| format!("missing object {name}, select --object"))
}
pub(crate) fn insert(parts: &mut Objects, name: &str, m: Mesh) -> Result<()> {
    ensure!(
        !name.is_empty() && !parts.contains_key(name),
        "empty or duplicate object name {name}"
    );
    parts.insert(name.to_string(), m);
    Ok(())
}
impl Edit {
    pub fn steps(&self) -> &[Self] {
        match self {
            Self::Group { edits, .. } => edits,
            _ => std::slice::from_ref(self),
        }
    }
    pub(crate) fn run(&self, objects: &mut Objects) -> Result<Option<Deformation>> {
        match self {
            Self::Group { .. } => anyhow::bail!("groups cannot nest"),
            Self::Frame(Some(f)) => ensure!(
                f.center.is_finite() && f.span.is_finite() && f.span > 0.,
                "invalid camera"
            ),
            Self::Frame(None) | Self::Density(_) | Self::Clearance(_) | Self::Release { .. } => {}
            Self::Join(op) => op.run(objects)?,
            Self::Volume(op) => op.run(objects)?,
            Self::Construct(op) => return op.run(objects).map(Some),
            Self::Stitch(op) => return op.run(objects).map(Some),
            Self::Remap(op) => return op.run(objects).map(Some),
            Self::Revise(_) => {}
            Self::Parametric(op) => insert(objects, &op.name, op.build()?)?,
            Self::FitCurves(op) => return op.run(objects).map(Some),
            Self::Field(op) => return op.run(objects).map(Some),
            Self::Search(op) => return op.run(objects).map(Some),
            Self::Require(_) | Self::DropGoal { .. } => {}
            Self::Blend(op) => return op.run(objects).map(Some),
            Self::Optimize(op) => return op.run(objects).map(Some),
            Self::Relief(op) => op.run(objects)?,
            Self::Shell(op) => return op.run(objects).map(Some),
            Self::Route(_) | Self::Assembly(_) | Self::Relations(_) => {}
            Self::Groom(op) => return op.run(objects).map(Some),
            Self::Tailor(op) => return op.run(objects).map(Some),
            Self::Settle(op) => return op.run(objects).map(Some),
            Self::Conform(op) => op.run(objects)?,
            Self::Distribute(op) => op.run(objects)?,
            Self::Replace(op) => {
                *objects
                    .get_mut(&op.name)
                    .context("missing replacement target")? = op.build()?
            }
            Self::Indexed(op) => insert(objects, &op.name, op.build()?)?,
            Self::Loft(op) => insert(
                objects,
                &op.name,
                op.build().with_context(|| format!("loft {}", op.name))?,
            )?,
            Self::Sweep(op) => insert(
                objects,
                &op.name,
                op.build().with_context(|| format!("sweep {}", op.name))?,
            )?,
            Self::Transform {
                objects: names,
                scale,
                translate,
            } => {
                ensure!(
                    !names.is_empty()
                        && scale.is_finite()
                        && scale.min_element() > 0.
                        && translate.is_finite(),
                    "invalid transform"
                );
                for name in names {
                    let m = select(objects, Some(name))?;
                    for p in &mut m.p {
                        *p = *p * *scale + *translate;
                    }
                    m.sphere = m.sphere.and_then(|(c, r)| {
                        (scale.min_element() == scale.max_element())
                            .then_some((c * *scale + *translate, r * scale.x))
                    });
                    m.check()?;
                }
            }
            Self::Tint { object, multiply } => {
                ensure!(
                    multiply.is_finite() && multiply.min_element() >= 0.,
                    "invalid color multiplier"
                );
                let m = select(objects, Some(object))?;
                for c in &mut m.colors {
                    *c = (*c * *multiply).min(Vec3::ONE);
                }
            }
            Self::Stroke(s) => select(objects, s.object.as_deref())?.stroke(s)?,
            Self::Mark { name, at, object } => {
                let m = select(objects, object.as_deref())?;
                ensure!(
                    !name.is_empty() && !name.contains(':') && !m.marks.contains_key(name),
                    "invalid or duplicate landmark"
                );
                let h = m.resolve(at, &m.normals())?;
                m.marks.insert(name.clone(), h.vertex);
            }
            Self::Clear { object } => select(objects, object.as_deref())?.mask.fill(0.),
            Self::Sphere {
                name,
                center,
                radius,
                segments,
                color,
            } => {
                let s = Sphere {
                    center: *center,
                    radius: *radius,
                    segments: *segments,
                    color: *color,
                };
                insert(objects, name, s.build(*segments)?)?;
            }
            Self::Mirror { object, name } => {
                let mut m = select(objects, Some(object))?.clone();
                for p in &mut m.p {
                    p.x = -p.x;
                }
                if let Some((p, _)) = &mut m.sphere {
                    p.x = -p.x;
                }
                for tri in &mut m.f {
                    tri.swap(0, 1);
                }
                insert(objects, name, m)?;
            }
            Self::Unmark { object, name } => {
                ensure!(
                    select(objects, Some(object))?.marks.remove(name).is_some(),
                    "unknown landmark {name}"
                );
            }
            Self::Paint {
                object,
                center,
                stops,
                striation,
                band,
            } => {
                if let Some((f, amp, _)) = striation {
                    ensure!(
                        *f > 0 && (0.0..=1.).contains(amp),
                        "frequency must be positive and amplitude in [0,1]"
                    );
                }
                if let Some([a, b]) = band {
                    ensure!(*a >= 0. && b > a, "invalid radial band");
                }
                ensure!(
                    stops.len() >= 2
                        && stops[0].0 >= 0.
                        && stops.windows(2).all(|pair| pair[0].0 < pair[1].0)
                        && stops.iter().all(|(r, c)| r.is_finite()
                            && c.min_element() >= 0.
                            && c.max_element() <= 1.),
                    "expected increasing radii and linear RGB in [0,1]"
                );
                let m = select(objects, Some(object))?;
                for (p, c) in m.p.iter().zip(&mut m.colors) {
                    let d = p.distance(*center);
                    let i = stops.partition_point(|s| s.0 < d);
                    if i == 0 {
                        *c = stops[0].1;
                    } else if i < stops.len() {
                        let (a, b) = (stops[i - 1], stops[i]);
                        *c = a.1.lerp(b.1, (d - a.0) / (b.0 - a.0));
                    } else {
                        continue;
                    }
                    if let Some((f, amp, seed)) = *striation {
                        let [lo, hi] = band.unwrap_or([0., stops.last().unwrap().0]);
                        let weight = ((d - lo).min(hi - d) / ((hi - lo) * 0.12)).clamp(0., 1.);
                        let v = *p - *center;
                        let a = v.y.atan2(v.x);
                        let phase = seed as f32 + 0.8 * (7. * a + seed as f32).sin() + 0.14 * d;
                        let value = 0.45 * (a * f as f32 + phase).sin()
                            + 0.35 * (a * (f as f32 * 0.41).round() - 2. * phase).sin()
                            + 0.20 * (a * (f as f32 * 0.23).round() + 3. * phase).cos();
                        *c = (*c * (1. + value * weight * amp)).clamp(Vec3::ZERO, Vec3::ONE);
                    }
                }
            }
            Self::Fit(f) => f.run(objects)?,
            Self::Solve(s) => return s.run(objects).map(Some),
            Self::Profile(p) => {
                return p
                    .run(select(objects, p.section.object.as_deref())?)
                    .map(Some);
            }
        }
        Ok(None)
    }
}
pub fn selection<'a>(parts: &'a Objects, patterns: &[String]) -> Result<BTreeSet<&'a str>> {
    ensure!(!patterns.is_empty(), "empty object selection");
    let mut names = BTreeSet::new();
    for pattern in patterns {
        let mut found = parts
            .keys()
            .map(String::as_str)
            .filter(|name| matches(name, pattern))
            .peekable();
        ensure!(found.peek().is_some(), "no objects match {pattern}");
        names.extend(found);
    }
    Ok(names)
}

pub fn matches(name: &str, pattern: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or(name == pattern, |prefix| name.starts_with(prefix))
}

pub fn canonical_patterns(patterns: &[String]) -> Vec<&str> {
    let mut names: Vec<_> = patterns.iter().map(String::as_str).collect();
    names.sort_unstable();
    names.dedup();
    names
}
impl Project {
    pub const VERSION: u32 = 5;

    pub fn read(bytes: &[u8]) -> Result<Self> {
        let project: Self = serde_json::from_slice(bytes)?;
        ensure!(
            project.version == Self::VERSION,
            "expected project version {}",
            Self::VERSION
        );
        ensure!(project.cursor <= project.history.len(), "invalid history");
        Ok(project)
    }

    pub fn visible_frame(&self, parts: &mut Objects, only: &[String]) -> Result<Frame> {
        let frame = if only.is_empty() {
            self.camera(self.cursor).unwrap_or_else(|| framing(parts))
        } else {
            let selected: BTreeSet<_> = selection(parts, only)?
                .into_iter()
                .map(str::to_owned)
                .collect();
            parts.retain(|name, _| selected.contains(name));
            framing(parts)
        };
        for m in parts.values_mut() {
            m.frame = Some(frame);
        }
        Ok(frame)
    }
    pub fn camera(&self, cursor: usize) -> Option<Frame> {
        self.history[..cursor]
            .iter()
            .flat_map(Edit::steps)
            .rev()
            .find_map(|e| {
                if let Edit::Frame(frame) = e {
                    Some(*frame)
                } else {
                    None
                }
            })
            .flatten()
    }
    pub fn push(&mut self, edit: Edit) {
        self.history.truncate(self.cursor);
        self.history.push(edit);
        self.cursor += 1;
    }
    pub fn build(
        &self,
        dir: &Path,
        mut cache: Option<&mut Cache>,
        report_from: Option<usize>,
        save_checkpoint: bool,
    ) -> Result<(Objects, BTreeMap<usize, Deformation>)> {
        let mut stats = BTreeMap::<usize, Deformation>::new();
        let edits = &self.history[..self.cursor];
        let plans = crate::construct::plans(edits)?;
        let density = edits
            .iter()
            .rev()
            .flat_map(|e| e.steps().iter().rev())
            .find_map(|e| {
                if let Edit::Density(n) = e {
                    Some(*n)
                } else {
                    None
                }
            });
        let source = if let Some(path) = &self.source {
            ensure!(
                self.primitive.is_none() && density.is_none(),
                "density is for generated primitives only"
            );
            Some(
                std::fs::read(dir.join(path))
                    .with_context(|| format!("loading {}", path.display()))?,
            )
        } else {
            None
        };
        let restored = cache
            .as_deref_mut()
            .and_then(|c| c.restore(self, source.as_deref(), report_from.unwrap_or(self.cursor)));
        let mut parts = match restored {
            Some(parts) => parts,
            None => self.initial(source.as_deref(), density)?,
        };
        drop(source);
        let start = cache.as_deref().map_or(0, Cache::start);
        let mut camera = self.camera(start);
        let mut steps = edits
            .iter()
            .enumerate()
            .skip(start)
            .flat_map(|(i, e)| {
                e.steps()
                    .iter()
                    .enumerate()
                    .map(move |(j, step)| (i, j, step))
            })
            .peekable();
        while let Some((i, j, e)) = steps.next() {
            let (record, result) = if let Edit::Construct(c) = e {
                let (record, plan) = &plans[&c.name];
                (*record, plan.run(&mut parts).map(Some))
            } else {
                (i, e.run(&mut parts))
            };
            let result = result.with_context(|| format!("edit {}, step {}", i + 1, j + 1))?;
            if let Edit::Frame(frame) = e {
                camera = *frame;
            }
            if let Some(summary) = result
                && report_from.is_some_and(|first| record >= first)
            {
                let group = stats.entry(record + 1).or_default();
                group.simulations.extend(summary.simulations);
                group.shape_reports.extend(summary.shape_reports);
                group.changed_vertices += summary.changed_vertices;
                group.max_move_mm = group.max_move_mm.max(summary.max_move_mm);
                group.max_error_mm = group.max_error_mm.max(summary.max_error_mm);
            }
            if matches!(
                steps.peek().map(|(_, _, step)| *step),
                Some(
                    Edit::Clearance(_)
                        | Edit::Release { .. }
                        | Edit::Replace(_)
                        | Edit::Indexed(_)
                        | Edit::Stitch(_)
                        | Edit::Relief(_)
                        | Edit::Loft(_)
                        | Edit::Sweep(_)
                        | Edit::Sphere { .. }
                        | Edit::Mirror { .. }
                        | Edit::Transform { .. }
                        | Edit::Tint { .. }
                        | Edit::Unmark { .. }
                )
            ) {
                continue;
            }
            let next = camera.unwrap_or_else(|| framing(&parts));
            for m in parts.values_mut() {
                m.frame = Some(next);
            }
        }
        ensure!(
            !parts.is_empty(),
            "empty composition, keep at least one object"
        );
        if let Some(cache) = cache
            && save_checkpoint
        {
            cache.checkpoint(&parts, self.cursor);
        }
        for step in edits.iter().flat_map(Edit::steps) {
            if let Edit::Indexed(data) | Edit::Replace(data) = step
                && let Some(mesh) = parts.get_mut(&data.name)
            {
                data.attach_shading(mesh)?;
            }
        }
        Ok((parts, stats))
    }
    fn initial(&self, source: Option<&[u8]>, density: Option<u32>) -> Result<Objects> {
        if source.is_none() && self.primitive.is_none() {
            ensure!(density.is_none(), "invalid composition metadata");
            return Ok(Objects::new());
        }
        let mut parts = if let Some(bytes) = source {
            let mut m = glb::load(bytes)?;
            if m.len() == 1 {
                let (_, mesh) = m.pop_first().unwrap();
                m.insert("base".to_owned(), mesh);
            }
            m
        } else {
            let s = self
                .primitive
                .as_ref()
                .context("missing source or primitive")?;
            Objects::from([("base".into(), s.build(density.unwrap_or(s.segments))?)])
        };
        let frame = framing(&parts);
        ensure!(
            frame.span.is_finite() && frame.span > 0. && frame.center.is_finite(),
            "invalid frame"
        );
        for m in parts.values_mut() {
            m.frame = Some(frame);
        }
        Ok(parts)
    }
}
pub fn framing(parts: &Objects) -> Frame {
    let mut low = Vec3::splat(f32::MAX);
    let mut high = Vec3::splat(f32::MIN);
    for m in parts.values() {
        let [a, b] = m.bounds();
        low = low.min(a);
        high = high.max(b);
    }
    Frame::around([low, high])
}
