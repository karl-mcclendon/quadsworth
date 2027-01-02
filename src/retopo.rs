pub mod cleanup;
mod grid;
mod metrics;
pub mod poses;
mod refine;
mod repair;
mod views;
pub use refine::Refine;
pub(crate) use refine::projection_offsets;
mod reduce;
mod remesh;

use crate::{
    mesh::Mesh,
    probe,
    scene::{self, Edit, Objects, Project},
    session::Session,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(clap::Args)]
pub struct Options {
    source: PathBuf,
    #[arg(
        conflicts_with = "dry_run",
        help = "Destination for a standalone copy. Defaults to a project variant named by budget"
    )]
    output: Option<PathBuf>,
    #[arg(long, help = "Total triangle budget across all objects")]
    target: usize,
    #[arg(
        long,
        help = "JSON file with rules for object or local surface priorities"
    )]
    plan: Option<PathBuf>,
    #[arg(
        long,
        help = "Refine allocations against a contact suite within the same budget"
    )]
    contacts: Option<PathBuf>,
    #[arg(
        long,
        help = "JSON camera priorities and screen-space acceptance limits"
    )]
    views: Option<PathBuf>,
    #[arg(long, help = "Require the budget and all contact checks before saving")]
    strict: bool,
    #[arg(
        long,
        help = "Reject transverse intersections between nonadjacent faces within an object"
    )]
    reject_self_intersections: bool,
    #[arg(
        long,
        help = "Include a revision-locked plan with the selected per-object budgets"
    )]
    lock_allocation: bool,
    #[arg(long, help = "Evaluate and report without creating a project")]
    dry_run: bool,
    #[arg(long, default_value_t = 12)]
    limit: usize,
    #[arg(long, help = "Refuse a different source revision")]
    revision: Option<String>,
    #[arg(
        long,
        help = "Refuse output without a verified bidirectional surface bound"
    )]
    max_error_mm: Option<f64>,
}

#[derive(Deserialize, Default, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    rules: Vec<Rule>,
    source_revision: Option<String>,
    allocation: Option<BTreeMap<String, usize>>,
}
#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
struct Rule {
    objects: Vec<String>,
    center_mm: Option<Vec3>,
    radius_mm: Option<f64>,
    #[serde(default)]
    protect: bool,
    weight: Option<f64>,
    min_triangles: Option<usize>,
    grid: Option<grid::Resolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    against: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gap_mm: Option<f64>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Indexed {
    pub name: String,
    #[schemars(with = "Vec<[f32; 3]>")]
    positions: Vec<Vec3>,
    #[schemars(with = "Vec<[f32; 3]>")]
    shading_normals: Vec<Vec3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    finish: Option<crate::normals::Finish>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cleanup_plan: Option<Box<cleanup::Plan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    surface: Option<refine::Binding>,
    triangles: Vec<[u32; 3]>,
    #[schemars(with = "Vec<[f32; 3]>")]
    colors: Vec<Vec3>,
    mask: Vec<f32>,
    marks: BTreeMap<String, u32>,
}
impl Indexed {
    pub(crate) fn snapshot(name: &str, m: &Mesh) -> Self {
        Self {
            name: name.to_owned(),
            positions: m.p.clone(),
            triangles: m.f.clone(),
            colors: m.colors.clone(),
            marks: m.marks.clone(),
            mask: m.mask.clone(),
            shading_normals: m.shading_normals(),
            finish: m.finish.clone(),
            cleanup_plan: None,
            surface: None,
        }
    }

    pub fn attach_shading(&self, m: &mut Mesh) -> Result<()> {
        ensure!(
            self.shading_normals.len() == self.positions.len()
                && self
                    .shading_normals
                    .iter()
                    .all(|n| n.is_normalized() || *n == Vec3::ZERO),
            "invalid shading normals"
        );
        if m.p.len() == self.positions.len() && m.f == self.triangles {
            let mut normals = self.shading_normals.clone();
            if m.p != self.positions {
                let geometric = m.normals();
                for f in &m.f {
                    if f.iter()
                        .any(|&v| self.positions[v as usize] != m.p[v as usize])
                    {
                        for &v in f {
                            normals[v as usize] = geometric[v as usize];
                        }
                    }
                }
            }
            if let Some(rule) = &self.finish {
                rule.validate()?;
            }
            m.finish.clone_from(&self.finish);
            m.shading = Some((m.geometry_hash(), normals));
        }
        Ok(())
    }
    pub fn build(&self) -> Result<Mesh> {
        let m = Mesh {
            p: self.positions.clone(),
            f: self.triangles.clone(),
            colors: self.colors.clone(),
            mask: self.mask.clone(),
            marks: self.marks.clone(),
            ..Mesh::default()
        };
        if let Some(b) = &self.surface {
            b.validate(m.p.len())?;
        }
        validate(&m)?;
        Ok(m)
    }
}
fn validate(m: &Mesh) -> Result<()> {
    m.check()?;
    ensure!(
        m.mask.len() == m.p.len() && m.mask.iter().all(|x| (0.0..=1.).contains(x)),
        "invalid mask"
    );
    ensure!(
        m.marks.values().all(|&v| (v as usize) < m.p.len()),
        "invalid landmark"
    );
    for &[a, b, c] in &m.f {
        ensure!(
            (a.max(b).max(c) as usize) < m.p.len() && a != b && a != c && b != c,
            "invalid triangle"
        );
    }
    Ok(())
}
fn oriented(old: [Vec3; 3], new: [Vec3; 3]) -> bool {
    let cross = |tri: [Vec3; 3]| {
        let [a, b, c] = tri.map(|p| p.as_dvec3());
        (b - a).cross(c - a)
    };
    let (u, v) = (cross(old), cross(new));
    v.length_squared() > 1e-22 && u.dot(v) > 0.1 * u.length() * v.length()
}
fn audit(parts: &Objects) -> Result<Value> {
    let a = probe::audit(parts);
    for key in [
        "degenerate_faces",
        "inconsistent_edges",
        "nonmanifold_edges",
        "inverted_objects",
    ] {
        ensure!(
            a[key] == 0,
            "{key} detected, inspect audit findings: {}",
            a["findings"]
        );
    }
    Ok(a)
}

pub(crate) fn parallel<T: Send>(n: usize, f: impl Fn(usize) -> Result<T> + Sync) -> Result<Vec<T>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(6)
        .min(n);
    let mut out: Vec<_> = (0..n).map(|_| None).collect();
    std::thread::scope(|scope| -> Result<()> {
        let mut jobs = Vec::new();
        let f = &f;
        for start in 0..workers {
            jobs.push(scope.spawn(move || {
                (start..n)
                    .step_by(workers)
                    .map(|i| Ok((i, f(i)?)))
                    .collect::<Result<Vec<_>>>()
            }));
        }
        for job in jobs {
            for (i, t) in job.join().expect("retopology worker")? {
                out[i] = Some(t);
            }
        }
        Ok(())
    })?;
    Ok(out.into_iter().map(Option::unwrap).collect())
}

impl Plan {
    fn prepare(&self, parts: &Objects, views: &views::Views) -> Result<Vec<reduce::Series>> {
        if let Some(a) = &self.allocation {
            ensure!(
                self.source_revision.is_some() && a.keys().eq(parts.keys()),
                "allocation requires the original revision and all object names"
            );
        }
        let mut selected = BTreeMap::<&str, Vec<_>>::new();
        for (i, r) in self.rules.iter().enumerate() {
            ensure!(
                !r.against.is_empty()
                    || r.grid.is_some()
                    || r.protect
                    || r.weight.is_some()
                    || r.min_triangles.is_some(),
                "rule {i} has no goal"
            );
            ensure!(
                r.weight.is_none_or(|w| w.is_finite() && w > 0.),
                "invalid weight in rule {i}"
            );
            if r.center_mm.is_some() || r.radius_mm.is_some() {
                ensure!(
                    r.center_mm.is_some_and(|c| c.is_finite())
                        && r.radius_mm.is_some_and(|r| r.is_finite() && r > 0.)
                        && r.min_triangles.is_none()
                        && r.grid.is_none(),
                    "rule {i} requires a center and positive radius, floors are per object"
                );
            }
            ensure!(
                r.gap_mm
                    .is_none_or(|g| !r.against.is_empty() && g.is_finite() && g >= 0.)
                    && (r.against.is_empty() || r.center_mm.is_none()),
                "invalid clearance rule {i}"
            );
            for name in scene::selection(parts, &r.objects)? {
                selected.entry(name).or_default().push((i, r));
            }
        }
        let input: Vec<_> = parts.iter().collect();
        let series = parallel(input.len(), |i| {
            let (name, m) = input[i];
            let rules = selected.get(name.as_str()).map_or(&[][..], Vec::as_slice);
            let floor = rules
                .iter()
                .filter_map(|(_, r)| r.min_triangles)
                .max()
                .unwrap_or(4);
            let mut floor = floor.min(m.f.len());
            if let Some(a) = &self.allocation {
                let pinned = a[name];
                ensure!(
                    pinned > 0 && pinned <= m.f.len(),
                    "invalid allocation on {name}"
                );
                if rules.iter().all(|(_, r)| r.grid.is_none()) {
                    floor = floor.max(pinned);
                }
            }
            solve(name, m, rules, floor, parts, views)
        })?;
        let mut hit = vec![false; self.rules.len()];
        for s in &series {
            for &i in &s.hits {
                hit[i] = true;
            }
        }
        for (i, hit) in hit.into_iter().enumerate() {
            ensure!(hit, "rule {i} missed every surface");
        }
        Ok(series)
    }
}
fn allocate(series: &[reduce::Series], requested: usize) -> Vec<usize> {
    let mut order = Vec::new();
    for (i, seq) in series.iter().enumerate() {
        for step in &seq.steps {
            order.push((step.cost, i));
        }
    }
    let n = order.len().min(requested);
    if n < order.len() {
        order.select_nth_unstable_by(n, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    let mut counts = vec![0; series.len()];
    for &(_, i) in &order[..n] {
        counts[i] += 1;
    }
    counts
}

fn solve(
    name: &str,
    m: &Mesh,
    rules: &[(usize, &Rule)],
    floor: usize,
    parts: &Objects,
    views: &views::Views,
) -> Result<reduce::Series> {
    let mut guards = vec![];
    for (_, r) in rules {
        if !r.against.is_empty() {
            ensure!(
                rules.iter().all(|(_, r)| r.grid.is_none()),
                "fixed grid conflicts with collapse guards"
            );
            for peer in scene::selection(parts, &r.against)? {
                ensure!(peer != name, "cannot guard an object against itself");
                guards.push(crate::crossings::Guard::new(
                    &parts[peer],
                    r.gap_mm.unwrap_or(0.),
                ));
            }
        }
    }
    reduce::plan(m, rules, floor, views.weights.get(name), guards)
        .with_context(|| format!("reducing {name}"))
}

fn build_one(
    name: &str,
    source: &Mesh,
    seq: &reduce::Series,
    count: usize,
) -> Result<(Mesh, remesh::Check)> {
    let (mut m, locked) = seq.apply(source, count);
    ensure!(
        seq.grid.is_some() || m.f.len() + count * 2 == source.f.len(),
        "invalid collapse on {name}"
    );
    let check = if m.f.len() != source.f.len() {
        remesh::finish(name, source, &mut m, &locked, &seq.guards)?
    } else {
        remesh::Check::default()
    };
    validate(&m)?;
    Ok((m, check))
}

fn rebuild(
    input: &[(&String, &Mesh)],
    series: &[reduce::Series],
    counts: &[usize],
) -> Result<(Objects, Vec<remesh::Check>)> {
    let result = parallel(input.len(), |i| {
        let (name, m) = input[i];
        let (out, check) = build_one(name, m, &series[i], counts[i])?;
        Ok(((name.clone(), out), check))
    })?;
    Ok(result.into_iter().unzip())
}

impl Options {
    pub fn run(&self, no_cache: bool) -> Result<()> {
        ensure!(
            self.target > 0 && self.max_error_mm.is_none_or(|v| v.is_finite() && v >= 0.),
            "invalid target or tolerance"
        );
        let nested = self.output.is_none() && !self.dry_run;
        let output = self.output.clone().or_else(|| {
            nested.then(|| {
                self.source
                    .join("variants")
                    .join(format!("{}.qw", self.target))
            })
        });
        if let Some(path) = &output {
            crate::extension(path, "qw")?;
            ensure!(
                !path.try_exists()?,
                "refusing to overwrite {}",
                path.display()
            );
        }
        let mut plan = match &self.plan {
            Some(path) => serde_json::from_slice::<Plan>(&fs::read(path)?)?,
            None => Plan::default(),
        };
        let (model, _) = Session::default().model(&self.source, &[], no_cache)?;
        let revision = model.key.to_hex().to_string();
        ensure!(
            self.revision
                .iter()
                .chain(plan.source_revision.iter())
                .all(|r| r == &revision),
            "source revision changed: {revision}"
        );
        let parts = &model.parts;
        for (name, m) in parts {
            validate(m).with_context(|| format!("invalid object {name}"))?;
        }
        let before = audit(parts)?;
        let input: Vec<_> = parts.iter().collect();
        let source_count: usize = parts.values().map(|m| m.f.len()).sum();
        let views = views::Views::read(self.views.as_deref(), parts)?;
        let mut series = plan.prepare(parts, &views)?;
        let grid_removed: usize = input
            .iter()
            .zip(&series)
            .map(|((_, m), s)| s.grid.as_ref().map_or(0, |g| m.f.len() - g.f.len()))
            .sum();
        let requested = if plan.allocation.is_some() {
            usize::MAX
        } else {
            (source_count - grid_removed)
                .saturating_sub(self.target)
                .div_ceil(2)
        };
        let suite = self
            .contacts
            .as_ref()
            .map(|p| -> Result<crate::relations::Relations> {
                Ok(serde_json::from_slice(&fs::read(p)?)?)
            })
            .transpose()?;
        let mut passes = vec![];
        let mut counts = allocate(&series, requested);
        let minimum =
            source_count - grid_removed - series.iter().map(|s| 2 * s.steps.len()).sum::<usize>();
        let mut best = None;
        let mut best_score = (u64::MAX, usize::MAX);
        for pass in 0..=4 {
            let (target, stats) = rebuild(&input, &series, &counts)?;
            let Some(suite) = &suite else {
                best = Some((target, stats, counts, pass));
                break;
            };
            let status = suite.evaluate(&target)?;
            let mut failed = 0;
            let mut affected = std::collections::BTreeSet::new();
            let mut checks = Vec::new();
            for check in status["checks"].as_array().unwrap() {
                ensure!(
                    check["missing"] == json!([]),
                    "unmatched contact selectors: {}",
                    check["missing"]
                );
                if check["passed"] == true {
                    continue;
                }
                checks.push(&check["name"]);
                for result in check["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| v["passed"] == false)
                {
                    failed += 1;
                    for key in ["object", "against"] {
                        if let Some(name) = result[key].as_str() {
                            affected.insert(name);
                        }
                    }
                    for pair in result["crossing_pairs"].as_array().unwrap() {
                        if let Some(name) = pair["against"].as_str() {
                            affected.insert(name);
                        }
                    }
                }
            }
            let current = source_count - grid_removed - 2 * counts.iter().sum::<usize>();
            let score = (status["failed"].as_u64().unwrap(), failed);
            passes.push(json!({"triangles":current,"failed_checks":checks,"failed_pairs":failed,"checked":status["checked"]}));
            if score < best_score {
                best_score = score;
                best = Some((target, stats, counts.clone(), pass));
            }
            if failed == 0 || pass == 4 {
                break;
            }
            if pass == 0 {
                let reserve = (self.target.min(source_count - grid_removed) / 5)
                    .min(current.saturating_sub(minimum));
                if reserve < 2 {
                    break;
                }
                counts = allocate(&series, requested + reserve / 2);
                continue;
            }
            let available = self.target.saturating_sub(current) / 2;
            let mut claims = vec![];
            for (i, (name, m)) in input.iter().enumerate() {
                if counts[i] > 0 && affected.contains(name.as_str()) {
                    let remaining = m.f.len() - counts[i] * 2;
                    for j in 0..counts[i].min(remaining.div_ceil(2)) {
                        claims.push((j as f64 / remaining as f64, i));
                    }
                }
            }
            if claims.is_empty() || available == 0 {
                break;
            }
            claims.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            for (_, i) in claims.into_iter().take(available) {
                counts[i] -= 1;
            }
        }
        let (mut target, mut stats, mut counts, selected) = best.unwrap();
        let repairs = if let Some(s) = &suite {
            repair::Work {
                src: parts,
                target: &mut target,
                stats: &mut stats,
                series: &mut series,
                counts: &mut counts,
                plan: &mut plan,
                views: &views,
            }
            .run(s)?
        } else {
            Value::Null
        };
        let after = audit(&target)?;
        ensure!(
            before["boundary_edges"] == after["boundary_edges"],
            "boundary count changed"
        );
        let achieved: usize = target.values().map(|m| m.f.len()).sum();
        let grids: Vec<_> = series.iter().map(|s| s.grid.is_some()).collect();
        let mut report = metrics::evaluate(
            parts,
            &target,
            self.max_error_mm,
            self.limit,
            &grids,
            &plan.rules,
        )?;
        let appearance = views.evaluate(&target, self.limit)?;
        let accepted = report["symmetric_mm"]["bound_met"] == true
            && appearance["passed"] == true
            && (!self.reject_self_intersections || report["self_intersections"]["pairs"] == 0)
            && (!self.strict || (achieved <= self.target && repairs["passed"] != false));
        if self.lock_allocation {
            plan.source_revision = Some(revision.clone());
            plan.allocation = Some(
                target
                    .iter()
                    .map(|(name, m)| (name.clone(), m.f.len()))
                    .collect(),
            );
        }
        let mut correspondence = refine::Stats::default();
        if let Some(path) = &output
            && accepted
        {
            let items: Vec<_> = target.iter().collect();
            let entries = parallel(items.len(), |i| {
                let (name, m) = items[i];
                let history = series[i].history(counts[i]);
                refine::indexed(
                    name,
                    &revision,
                    &parts[name],
                    m.clone(),
                    history,
                    None,
                    false,
                )
            })?;
            let mut edits: Vec<_> = entries
                .into_iter()
                .map(|(data, stat)| {
                    correspondence.add(&stat);
                    Edit::Indexed(Box::new(data))
                })
                .collect();
            edits.push(Edit::Frame(Some(model.frame)));
            let project = Project {
                version: Project::VERSION,
                source: None,
                primitive: None,
                cursor: 1,
                history: vec![Edit::Group {
                    name: format!("retopo {revision}"),
                    edits,
                }],
            };
            if nested {
                let dir = self.source.join("variants");
                ensure!(!dir.is_symlink(), "expected a local variants directory");
                fs::create_dir_all(dir)?;
            }
            crate::project::create(&project, path)?;
        }
        let summary = json!({"source":self.source,"source_revision":revision,"output":output.as_ref().filter(|_|accepted),
            "source_triangles":source_count,"target":self.target,"triangles":achieved,"budget_met":achieved<=self.target,
            "grid_objects":grids.iter().filter(|g|**g).count(),"grid_triangles_removed":grid_removed,
            "minimum_reached_by_solver":minimum,"blocked_collapses":series.iter().map(|s|s.blocked).sum::<usize>(),
            "transferred_normals":stats.iter().map(|s|s.transferred).sum::<usize>(),"edge_collapses":counts.iter().sum::<usize>(),
            "edge_flips":stats.iter().map(|s|s.flips).sum::<usize>(),"projected_moves":stats.iter().map(|s|s.moves).sum::<usize>(),
            "before":before,"after":after,"appearance":appearance,"correspondence":correspondence,
            "accepted":accepted,"max_error_mm":self.max_error_mm,"poses_tested":0,
            "contact_passes":passes,"selected_pass":selected,"contact_repair":repairs,
            "not_measured":["coplanar_self_overlap","unlisted_contacts","deformation"],
            "not_transferred":["edit_history","procedural_dependencies","surface_anchors","uv_layout","rig"]});
        report
            .as_object_mut()
            .unwrap()
            .extend(summary.as_object().unwrap().clone());
        if self.lock_allocation {
            report["locked_plan"] = serde_json::to_value(plan)?;
        }
        println!("{report}");
        ensure!(accepted, "retopology goals unmet, inspect report");
        Ok(())
    }
}
