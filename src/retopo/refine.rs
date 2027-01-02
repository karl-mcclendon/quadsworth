use super::{Indexed, audit, metrics, poses::Suite, reduce, views::Views};
use crate::{
    collider::Projector,
    mesh::{Mesh, parse_vec},
    scene::{self, Edit, Objects, Project},
    session::Session,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

type History = Vec<(u32, u32, f32)>;
#[derive(schemars::JsonSchema, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    revision: String,
    anchors: Vec<Anchor>,
    collapses: Option<History>,
}
#[derive(schemars::JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    face: usize,
    barycentric: [f32; 3],
    signed_offset_mm: f32,
    normal_agreement: f32,
}
pub(crate) fn projection_offsets(
    project: &Project,
    name: &str,
    target: &Mesh,
    source: &Mesh,
    rev: &str,
) -> Option<Vec<Vec3>> {
    let op = project.history[..project.cursor]
        .iter()
        .flat_map(Edit::steps)
        .rev()
        .find_map(|e| match e {
            Edit::Indexed(op) | Edit::Replace(op) if op.name == name => Some(op),
            _ => None,
        })?;
    let b = op.surface.as_ref()?;
    if b.revision != rev || op.triangles != target.f || op.positions != target.p {
        return None;
    }
    b.anchors
        .iter()
        .zip(&target.p)
        .map(|(a, p)| {
            let [i, j, k] = source.f.get(a.face)?.map(|i| i as usize);
            let [x, y, z] = a.barycentric;
            Some(source.p[i] * x + source.p[j] * y + source.p[k] * z - *p)
        })
        .collect()
}
impl Binding {
    pub fn validate(&self, n: usize) -> Result<()> {
        ensure!(
            self.anchors.len() == n
                && self.anchors.iter().all(|h| h.signed_offset_mm.is_finite()
                    && h.normal_agreement.is_finite()
                    && h.barycentric.iter().all(|&v| (-0.001..=1.001).contains(&v))
                    && (h.barycentric.iter().sum::<f32>() - 1.).abs() < 1e-4),
            "invalid source mapping"
        );
        Ok(())
    }
}

#[derive(Serialize, Default)]
pub(super) struct Stats {
    anchors: usize,
    low_confidence: usize,
    reused: usize,
    reversible_steps: usize,
}
impl Stats {
    pub fn add(&mut self, b: &Self) {
        self.anchors += b.anchors;
        self.low_confidence += b.low_confidence;
        self.reused += b.reused;
        self.reversible_steps += b.reversible_steps;
    }
}

pub(super) fn indexed(
    name: &str,
    revision: &str,
    source: &Mesh,
    mut m: Mesh,
    history: Option<History>,
    prior: Option<&Indexed>,
    colors: bool,
) -> Result<(Indexed, Stats)> {
    let surface = Projector::new(source, name)?;
    let mut stats = Stats {
        anchors: m.p.len(),
        reversible_steps: history.as_ref().map_or(0, Vec::len),
        ..Stats::default()
    };
    let mut anchors = Vec::with_capacity(m.p.len());
    let mut shading = m.shading_normals();
    let normals = m.normals();
    let mut dirty = vec![true; m.p.len()];
    if let Some(old) = prior
        && old.surface.as_ref().is_some_and(|s| s.revision == revision)
        && old.positions.len() <= m.p.len()
        && old.triangles.len() <= m.f.len()
    {
        dirty[..old.positions.len()].fill(false);
        for (i, f) in m.f.iter().enumerate() {
            if old.triangles.get(i) != Some(f)
                || f.iter()
                    .any(|&v| old.positions.get(v as usize) != m.p.get(v as usize))
            {
                for &v in f {
                    dirty[v as usize] = true;
                }
                if let Some(prev) = old.triangles.get(i) {
                    for &v in prev {
                        dirty[v as usize] = true;
                    }
                }
            }
        }
    }
    for (i, &p) in m.p.iter().enumerate() {
        let anchor = if let Some(old) = prior
            && !dirty[i]
            && let Some(b) = &old.surface
        {
            stats.reused += 1;
            shading[i] = old.shading_normals[i];
            b.anchors[i].clone()
        } else {
            let hit = surface.anchor(p.as_dvec3())?;
            let dot = normals[i].dot(hit.normal.as_vec3()).clamp(-1., 1.);
            if prior.is_some() && dot > 0.25 {
                shading[i] = normals[i]
                    .lerp(hit.normal.as_vec3(), ((dot - 0.25) * 2.).min(1.))
                    .normalize();
            }
            Anchor {
                face: hit.face,
                barycentric: hit.barycentric.map(|x| x as f32),
                signed_offset_mm: (p.as_dvec3() - hit.point).dot(hit.normal) as f32,
                normal_agreement: dot,
            }
        };
        let f = source
            .f
            .get(anchor.face)
            .context("mapping references missing source face")?;
        if anchor.normal_agreement <= 0.25 {
            stats.low_confidence += 1;
        } else if colors {
            let [a, b, c] = f.map(|i| source.colors[i as usize]);
            let [x, y, z] = anchor.barycentric;
            m.colors[i] = (a * x + b * y + c * z).clamp(Vec3::ZERO, Vec3::ONE);
        }
        anchors.push(anchor);
    }
    let data = Indexed {
        name: name.to_owned(),
        positions: m.p,
        triangles: m.f,
        mask: m.mask,
        marks: m.marks,
        colors: m.colors,
        shading_normals: shading,
        finish: m.finish,
        cleanup_plan: None,
        surface: Some(Binding {
            revision: revision.into(),
            anchors,
            collapses: history,
        }),
    };
    data.build()?;
    Ok((data, stats))
}

#[derive(clap::Args)]
pub struct Refine {
    source: PathBuf,
    target: PathBuf,
    output: PathBuf,
    #[arg(long, value_delimiter = ',', required_unless_present = "poses")]
    objects: Vec<String>,
    #[arg(long,group="mode",required_unless_present_any=["restore","rebind"],help="Maximum additional triangles inside the selected sphere")]
    add: Option<usize>,
    #[arg(
        long,
        group = "mode",
        help = "Reverse N collapses per selected unedited object"
    )]
    restore: Option<usize>,
    #[arg(
        long,
        group = "mode",
        help = "Update source correspondence after editing vertex positions"
    )]
    rebind: bool,
    #[arg(
        long,
        requires = "rebind",
        help = "Explicitly reproject all objects from this previously bound source revision to the supplied source"
    )]
    from_revision: Option<String>,
    #[arg(
        long,
        requires = "rebind",
        help = "Transfer source vertex colors at reliable anchors"
    )]
    colors: bool,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true,requires="add")]
    center: Option<Vec3>,
    #[arg(long, requires = "add")]
    radius_mm: Option<f32>,
    #[arg(long)]
    views: Option<PathBuf>,
    #[arg(
        long,
        requires = "add",
        help = "Allocate added triangles by measured bend error across a JSON pose suite"
    )]
    poses: Option<PathBuf>,
    #[arg(long)]
    contacts: Option<PathBuf>,
    #[arg(long)]
    strict: bool,
    #[arg(long)]
    reject_self_intersections: bool,
    #[arg(long)]
    max_error_mm: Option<f64>,
}

struct Candidate<'a> {
    name: &'a str,
    score: f64,
    edge: [u32; 2],
    triangles: [usize; 2],
    p: Vec3,
}

fn split(
    parts: &mut Objects,
    source: &Objects,
    selected: &BTreeSet<&str>,
    region: Option<(Vec3, f32)>,
    budget: usize,
    poses: &Suite,
) -> Result<()> {
    let mut normals = BTreeMap::new();
    let mut surfaces = BTreeMap::new();
    let mut count = 0;
    while count < budget / 2 {
        let mut candidates = vec![];
        for &name in selected {
            let m = &parts[name];
            let mut edges = BTreeMap::<(u32, u32), Vec<usize>>::new();
            let eligible: Vec<_> =
                m.p.iter()
                    .enumerate()
                    .map(|(i, &p)| {
                        m.mask[i] == 0.
                            && region.is_none_or(|(c, r)| p.distance(c) <= r)
                            && (!poses.active() || poses.eligible(name, p))
                    })
                    .collect();
            for (i, f) in m.f.iter().enumerate() {
                for k in 0..3 {
                    let (a, b) = (f[k], f[(k + 1) % 3]);
                    if eligible[a as usize] && eligible[b as usize] {
                        edges.entry((a.min(b), a.max(b))).or_default().push(i);
                    }
                }
            }
            for ((a, b), faces) in edges {
                let Ok(triangles): Result<[usize; 2], _> = faces.try_into() else {
                    continue;
                };
                let (u, v) = (m.p[a as usize], m.p[b as usize]);
                let len = u.distance(v);
                if len < 1e-5 {
                    continue;
                }
                let mid = u.midpoint(v);
                let (p, score) = if poses.active() {
                    let opposite = triangles.map(|i| {
                        m.p[*m.f[i].iter().find(|&&x| x != a && x != b).unwrap() as usize]
                    });
                    let score = poses.gain(name, [u, v], opposite);
                    if score <= 1e-14 {
                        continue;
                    }
                    (mid, score)
                } else {
                    if let std::collections::btree_map::Entry::Vacant(e) = surfaces.entry(name) {
                        e.insert(Projector::new(&source[name], name)?);
                    }
                    let hit = surfaces[name].sample(mid.as_dvec3())?.0.as_vec3();
                    let d = mid.distance(hit);
                    if d > 0.35 * len || region.is_some_and(|(c, r)| hit.distance(c) > r) {
                        continue;
                    }
                    (hit, (d + len * 0.005) as f64)
                };
                candidates.push(Candidate {
                    name,
                    score,
                    edge: [a, b],
                    triangles,
                    p,
                });
            }
        }
        candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut touched = BTreeSet::new();
        let before = count;
        for Candidate {
            name,
            edge: [a, b],
            triangles,
            p,
            ..
        } in candidates
        {
            if count >= budget / 2 {
                break;
            }
            if triangles.iter().any(|&i| touched.contains(&(name, i))) {
                continue;
            }
            let m = parts.get_mut(name).unwrap();
            let mut halves = vec![];
            let id = m.p.len() as u32;
            for i in triangles {
                let f = m.f[i];
                let k = f.iter().position(|&v| v != a && v != b).unwrap();
                let [u, v, w] = [f[(k + 1) % 3], f[(k + 2) % 3], f[k]];
                let old = f.map(|v| m.p[v as usize]);
                let [x, y, z] = [u, v, w].map(|v| m.p[v as usize]);
                if !super::oriented(old, [x, p, z]) || !super::oriented(old, [p, y, z]) {
                    break;
                }
                halves.push((i, [u, id, w], [id, v, w]));
            }
            if halves.len() != 2 {
                continue;
            }
            if poses.active() {
                let n = normals.entry(name).or_insert_with(|| m.shading_normals());
                n.push((n[a as usize] + n[b as usize]).normalize_or_zero());
            }
            for (i, x, y) in halves {
                touched.insert((name, i));
                m.f[i] = x;
                m.f.push(y);
            }
            m.p.push(p);
            m.colors
                .push(m.colors[a as usize].midpoint(m.colors[b as usize]));
            m.mask.push(0.);
            count += 1;
        }
        if count == before {
            break;
        }
    }
    for (name, n) in normals {
        let m = parts.get_mut(name).unwrap();
        m.shading = Some((m.geometry_hash(), n));
    }
    Ok(())
}

impl Refine {
    pub fn run(&self, no_cache: bool) -> Result<()> {
        crate::extension(&self.output, "qw")?;
        ensure!(
            !self.output.try_exists()?,
            "refusing to overwrite an existing file"
        );
        ensure!(
            self.max_error_mm.is_none_or(|x| x.is_finite() && x >= 0.),
            "invalid error limit"
        );
        let mut session = Session::default();
        let (src, _) = session.model(&self.source, &[], no_cache)?;
        let (dst, _) = session.model(&self.target, &[], no_cache)?;
        let rev = src.key.to_hex().to_string();
        ensure!(
            dst.project.source.is_none() && src.parts.keys().eq(dst.parts.keys()),
            "expected an independent target with matching objects"
        );
        let mut project = Project::read(&serde_json::to_vec(&dst.project)?)?;
        let mut target: Objects = dst.parts.clone();
        let poses = self
            .poses
            .as_deref()
            .map(|p| Suite::read(p, &dst.parts))
            .transpose()?
            .unwrap_or_default();
        let pose_objects = poses.objects();
        let selected = scene::selection(
            &dst.parts,
            if self.objects.is_empty() {
                &pose_objects
            } else {
                &self.objects
            },
        )?;
        let before_pose = poses.evaluate(&dst.parts)?;
        if let Some(budget) = self.add {
            ensure!(budget >= 2, "need at least two triangles");
            let region = match (self.center, self.radius_mm) {
                (Some(c), Some(r)) if c.is_finite() && r.is_finite() && r > 0. => Some((c, r)),
                (None, None) if poses.active() => None,
                _ => anyhow::bail!("supply --center and a positive --radius-mm, or --poses"),
            };
            if poses.active() {
                ensure!(
                    selected
                        .iter()
                        .all(|&name| pose_objects.iter().any(|n| n == name)),
                    "selected object has no pose"
                );
            }
            split(&mut target, &src.parts, &selected, region, budget, &poses)?;
        }
        ensure!(
            self.from_revision.is_none() || selected.len() == dst.parts.len(),
            "a source change requires all target objects"
        );
        let mut edits = vec![];
        let mut stats = Stats::default();
        let mut added = 0;

        let mut details = vec![];
        for name in selected {
            let old = dst.project.history[..dst.project.cursor]
                .iter()
                .flat_map(Edit::steps)
                .rev()
                .find_map(|e| match e {
                    Edit::Indexed(op) | Edit::Replace(op) if op.name == name => Some(&**op),
                    _ => None,
                })
                .context("missing indexed base")?;
            let binding = old
                .surface
                .as_ref()
                .context("target has no surface correspondence")?;
            ensure!(
                binding.revision == self.from_revision.as_deref().unwrap_or(&rev),
                "source revision changed for {name}"
            );
            let source = &src.parts[name];
            let mut m = target[name].clone();
            let original = dst.parts[name].f.len();
            let had_flow = crate::uv::flow::Flow::new(&dst.parts[name], None).is_ok();
            let pristine = old.positions == m.p
                && old.triangles == m.f
                && old.mask == m.mask
                && old.marks == m.marks
                && old.colors == m.colors;
            let mut history = None;
            if let Some(n) = self.restore {
                ensure!(
                    pristine && n > 0,
                    "restoration would overwrite edits on {name}, use localized --add"
                );
                let steps = binding
                    .collapses
                    .as_ref()
                    .context("no collapse sequence for this object")?;
                ensure!(
                    n <= steps.len(),
                    "only {} steps available for {name}",
                    steps.len()
                );
                let keep = steps.len() - n;
                m = reduce::Series::restore(source, &steps[..keep])?;
                history = Some(steps[..keep].to_vec());
            } else if self.rebind {
                ensure!(old.triangles == m.f, "topology changed for {name}");
                if pristine && !self.colors && binding.revision == rev {
                    history = binding.collapses.clone();
                }
            } else if original == m.f.len() {
                continue;
            }
            added += m.f.len() - original;
            let preserved = poses.active().then(|| m.shading_normals());
            let (mut op, stat) = indexed(name, &rev, source, m, history, Some(old), self.colors)?;
            if let Some(n) = preserved {
                op.shading_normals = n;
            }
            stats.add(&stat);
            target.insert(name.to_owned(), op.build()?);
            op.attach_shading(target.get_mut(name).unwrap())?;
            details.push(json!({"object":name,"before":original,"flow_invalidated":had_flow && crate::uv::flow::Flow::new(&target[name],None).is_err(),"after":op.triangles.len(),"correspondence":stat}));
            edits.push(Edit::Replace(Box::new(op)));
        }
        ensure!(!edits.is_empty(), "no eligible interior edges in region");
        let after = audit(&target)?;
        let views = Views::read(self.views.as_deref(), &src.parts)?;
        let appearance = views.evaluate(&target, 12)?;
        let contacts = self
            .contacts
            .as_ref()
            .map(|path| -> Result<_> {
                serde_json::from_slice::<crate::relations::Relations>(&fs::read(path)?)?
                    .evaluate(&target)
            })
            .transpose()?;
        let grids: Vec<_> = target
            .iter()
            .map(|(name, m)| {
                crate::uv::flow::Grid::infer(m).is_ok_and(|g| g.caps || g.looped && g.wrapped)
                    && crate::uv::flow::Flow::new(m, None).is_ok()
                    && crate::uv::flow::Flow::new(&src.parts[name], None).is_ok()
            })
            .collect();
        let mut report =
            metrics::evaluate(&src.parts, &target, self.max_error_mm, 12, &grids, &[])?;
        let after_pose = poses.evaluate(&target)?;
        let regressed = poses.regressions(&before_pose, &after_pose);
        let accepted = after_pose["passed"] == true
            && regressed.is_empty()
            && appearance["passed"] == true
            && (!self.reject_self_intersections || report["self_intersections"]["pairs"] == 0)
            && (!self.strict || contacts.as_ref().is_none_or(|v| v["passed"] == true))
            && report["symmetric_mm"]["bound_met"] == true;
        if accepted {
            project.push(Edit::Group {
                name: format!("refine {rev}"),
                edits,
            });
            crate::project::create(&project, &self.output)?;
        }
        report.as_object_mut().unwrap().extend(json!({"changed":details,"output":accepted.then_some(&self.output),"source_revision":rev,"target_revision":dst.key.to_hex().to_string(),"triangles_added":added,"correspondence":stats,"appearance":appearance,"contacts":contacts,"after":after,"accepted":accepted,"poses_tested":after_pose["poses_tested"],"deformation":{"before":before_pose,"after":after_pose,"regressions":regressed}}).as_object().unwrap().clone());
        println!("{report}");
        ensure!(accepted, "refinement goals unmet");
        Ok(())
    }
}
