mod patch;
mod strip;
use super::*;
use crate::{collider::Projector, crossings::Guard, normals::Finish};
use std::collections::BTreeSet;

#[derive(clap::Args)]
pub struct Options {
    source: PathBuf,
    mesh: PathBuf,
    #[arg(requires = "plan")]
    output: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', conflicts_with = "plan")]
    objects: Vec<String>,
    #[arg(long)]
    plan: Option<PathBuf>,
    #[arg(long)]
    target: Option<usize>,
    #[arg(long)]
    poses: Option<PathBuf>,
    #[arg(long)]
    contacts: Option<PathBuf>,
    #[arg(long)]
    strict: bool,
    #[arg(long)]
    max_error_mm: Option<f64>,
}
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    source_revision: Option<String>,
    target_revision: Option<String>,
    edits: Vec<Operation>,
}
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    object: String,
    strip: Option<strip::Strip>,
    fit: Option<strip::Fit>,
    patch: Option<patch::Patch>,
    finish: Option<Finish>,
    relax: Option<Relax>,
    remove_triangles: Option<usize>,
}
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Region {
    #[schemars(with = "[f32; 3]")]
    center_mm: Vec3,
    radius_mm: f32,
}
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Relax {
    region: Region,
    iterations: usize,
    strength: f32,
    max_move_mm: f32,
    offset_mm: f32,
}
fn edges(m: &Mesh) -> BTreeMap<(u32, u32), usize> {
    let mut e = BTreeMap::new();
    for t in &m.f {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *e.entry((a.min(b), a.max(b))).or_default() += 1
        }
    }
    e
}
impl Relax {
    fn apply(&self, m: &mut Mesh, surface: &Projector) -> Result<()> {
        let Region {
            center_mm: c,
            radius_mm: r,
        } = self.region;
        let limit = self.max_move_mm;
        ensure!(
            r > 0.
                && limit > 0.
                && (1..=100).contains(&self.iterations)
                && (0.0..=1.).contains(&self.strength),
            "invalid surface constraint"
        );
        let mut locked: BTreeSet<u32> = m.marks.values().copied().collect();
        let mut adj = vec![vec![]; m.p.len()];
        for ((a, b), count) in edges(m) {
            if count != 2 {
                locked.extend([a, b]);
            }
            adj[a as usize].push(b as usize);
            adj[b as usize].push(a as usize);
        }
        let original = m.p.clone();
        let directions = m.normals();
        for _ in 0..self.iterations {
            let mut next = m.p.clone();
            for (i, &p) in m.p.iter().enumerate() {
                if m.mask[i] > 0. || locked.contains(&(i as u32)) || adj[i].is_empty() {
                    continue;
                }
                let w = 1. - original[i].distance(c) / r;
                if w <= 0. {
                    continue;
                }
                let q = adj[i].iter().map(|&j| m.p[j]).sum::<Vec3>() / adj[i].len() as f32;
                let n = directions[i];
                let trial = p + (q - p - n * n.dot(q - p)) * self.strength * w;
                if let Some(hit) = surface.aligned(
                    trial.as_dvec3(),
                    n.as_dvec3(),
                    (limit + self.offset_mm.abs()) as f64,
                ) {
                    let projected = hit.point.as_vec3() + hit.normal.as_vec3() * self.offset_mm;
                    if projected.distance(original[i]) <= limit && hit.normal.dot(n.as_dvec3()) > 0.
                    {
                        next[i] = projected;
                    }
                }
            }
            for &f in &m.f {
                ensure!(
                    oriented(f.map(|i| m.p[i as usize]), f.map(|i| next[i as usize])),
                    "constraint inverted a triangle"
                );
            }
            m.p = next;
        }
        ensure!(
            original != m.p,
            "region contains no movable samples in range"
        );
        Ok(())
    }
}
fn inspect(name: &str, m: &Mesh) -> Result<Value> {
    let e = edges(m);
    let mut border = BTreeMap::<u32, Vec<u32>>::new();
    for (&(a, b), &n) in &e {
        if n == 1 {
            border.entry(a).or_default().push(b);
            border.entry(b).or_default().push(a);
        }
    }
    let mut seen = BTreeSet::new();
    let mut loops = vec![];
    for &i in border.keys() {
        if seen.contains(&i) {
            continue;
        }
        let mut stack: Vec<u32> = vec![i];
        let mut count = 0;
        let mut closed = true;
        while let Some(v) = stack.pop() {
            if seen.insert(v) {
                count += 1;
                closed &= border[&v].len() == 2;
                stack.extend(&border[&v]);
            }
        }
        loops.push(json!({"start_mm":m.p[i as usize],"vertices":count,"closed":closed}));
    }
    let render = m.render_split();
    let ns = render.shading_normals();
    let proj = Projector::new(m, name)?;
    let mut bad = 0;
    let mut samples = vec![];
    let mut widths = vec![];
    let stride = m.f.len().div_ceil(1024);
    for (i, &t) in render.f.iter().enumerate() {
        let [a, b, c] = t.map(|k| render.p[k as usize]);
        let center = (a + b + c) / 3.;
        let n = (b - a).cross(c - a).normalize_or_zero();
        let dots = t.map(|k| n.dot(ns[k as usize]));
        bad += dots.iter().filter(|&&v| v <= 0.).count();
        let d = dots.into_iter().fold(1., f32::min);
        if d < 0.25 {
            let r = center
                .distance(a)
                .max(center.distance(b))
                .max(center.distance(c));
            samples.push((d, center, r));
        }
        if i % stride == 0 && n.is_normalized() {
            let o = (a.as_dvec3() + b.as_dvec3() + c.as_dvec3()) / 3.;
            let dir = -n.as_dvec3();
            if let Some(hit) = proj.ray(o + dir * 0.0001, dir) {
                widths.push(o.distance(hit));
            }
        }
    }
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut findings = vec![];
    let mut used: Vec<(Vec3, f32)> = vec![];
    for (d, c, r) in samples {
        if used.iter().any(|(p, v)| p.distance(c) < *v) {
            continue;
        }
        findings.push(json!({"object":name,"min_dot":d,"region":{"center_mm":c,"radius_mm":r}}));
        used.push((c, r));
        if findings.len() == 12 {
            break;
        }
    }
    widths.sort_by(f64::total_cmp);
    let hits = widths.len();
    let crossings = Guard::new(m, 0.).self_hits().0;
    Ok(
        json!({"triangles":m.f.len(),"vertices":m.p.len(),"render_vertices":render.p.len(),"euler":m.p.len() as i64-e.len()as i64+m.f.len()as i64,"boundaries":loops,"boundary_edges":e.values().filter(|&&n|n==1).count(),"inward_corners":bad,"crossings":crossings,"strip":strip::info(m),"wall_probes":{"hits":hits,"samples":m.f.len().div_ceil(stride),"min_mm":widths.first(),"p10_mm":widths.get(hits/10)},"findings":findings,"finish":m.finish}),
    )
}
fn distance(m: &Mesh, p: &Projector) -> Result<f64> {
    let mut worst = 0f64;
    for t in &m.f {
        let [a, b, c] = t.map(|i| m.p[i as usize]);
        for q in [a, (a + b + c) / 3., b.midpoint(c)] {
            let point = q.as_dvec3();
            worst = worst.max(p.anchor(point)?.point.distance(point));
        }
    }
    Ok(worst)
}
impl Options {
    pub fn run(&self, no_cache: bool) -> Result<()> {
        if let Some(file) = &self.output {
            crate::extension(file, "qw")?;
            ensure!(!file.try_exists()?, "output exists");
        }
        let mut session = Session::default();
        let (src, _) = session.model(&self.source, &[], no_cache)?;
        let (dst, _) = session.model(&self.mesh, &[], no_cache)?;
        let rev = src.key.to_hex().to_string();
        let target = dst.key.to_hex().to_string();
        ensure!(
            self.max_error_mm.is_none_or(|x| x >= 0. && x.is_finite()),
            "invalid error limit"
        );
        let previous: Vec<_> = dst.project.history[..dst.project.cursor]
            .iter()
            .flat_map(Edit::steps)
            .filter_map(|step| match step {
                Edit::Replace(op) => op.cleanup_plan.as_deref(),
                _ => None,
            })
            .collect();
        let mut plan: Option<Plan> = self
            .plan
            .as_ref()
            .map(|p| -> Result<_> { Ok(serde_json::from_slice(&fs::read(p)?)?) })
            .transpose()?;
        let mut parts = dst.parts.clone();
        let mut selected = BTreeSet::new();
        if let Some(p) = &mut plan {
            ensure!(
                p.source_revision.as_ref().is_none_or(|r| r == &rev)
                    && p.target_revision.as_ref().is_none_or(|r| r == &target),
                "stale cleanup plan"
            );
            p.source_revision = Some(rev.clone());
            p.target_revision = Some(target.clone());
        }
        if let Some(p) = &plan {
            ensure!(
                dst.project.source.is_none() && !p.edits.is_empty(),
                "need an independent mesh and edits"
            );

            for op in &p.edits {
                let name = &op.object;
                let source = src.parts.get(name).context("missing source object")?;
                let m = parts.get_mut(name).context("missing target object")?;
                ensure!(
                    op.fit.is_some()
                        || op.patch.is_some()
                        || op.strip.is_some()
                        || op.relax.is_some()
                        || op.finish.is_some()
                        || op.remove_triangles.is_some(),
                    "empty edit"
                );
                ensure!(
                    op.patch.is_none() || op.strip.is_none(),
                    "split patch and strip into separate edits"
                );
                if let Some(p) = &op.patch {
                    *m = p.rebuild(m, &Projector::new(source, name)?)?;
                }
                if let Some(s) = &op.strip {
                    *m = s.rebuild(source, m).with_context(|| name.clone())?;
                }
                if let Some(fit) = &op.fit {
                    fit.apply(m, &dst.parts, name)?;
                }
                if let Some(n) = op.remove_triangles {
                    ensure!(
                        n > 0 && n % 2 == 0 && n < m.f.len(),
                        "expected positive even triangle removal"
                    );
                    let series = reduce::plan(m, &[], m.f.len() - n, None, vec![])?;
                    ensure!(
                        series.steps.len() >= n / 2,
                        "cannot remove {n} triangles on {name}"
                    );
                    *m = series.apply(m, n / 2).0;
                }
                if let Some(r) = &op.relax {
                    r.apply(m, &Projector::new(source, name)?)?;
                }
                if let Some(f) = &op.finish {
                    f.validate()?;
                    m.finish = Some(f.clone());
                }
                selected.insert(name.as_str());
            }
        } else if self.objects.is_empty() {
            selected.extend(dst.parts.keys().map(String::as_str));
        } else {
            selected = scene::selection(&dst.parts, &self.objects)?;
        }
        let mut error_met = true;
        let mut rows = vec![];
        let mut edits = vec![];
        let mut regressions = vec![];
        let poses = self
            .poses
            .as_deref()
            .map(|p| poses::Suite::read(p, &parts))
            .transpose()?
            .unwrap_or_default();
        let before_pose = poses.evaluate(&dst.parts)?;
        let after_pose = poses.evaluate(&parts)?;
        regressions.extend(poses.regressions(&before_pose, &after_pose));
        if after_pose["passed"] == false {
            regressions.push(json!("poses"));
        }
        for &name in &selected {
            let old = &dst.parts[name];
            let m = &parts[name];
            let source = src
                .parts
                .get(name)
                .with_context(|| format!("no source for {name}"))?;
            let surface = Projector::new(source, name)?;
            let before = inspect(name, old)?;
            let after = if plan.is_some() {
                inspect(name, m)?
            } else {
                before.clone()
            };
            for key in ["inward_corners", "crossings", "boundary_edges"] {
                if after[key].as_u64() > before[key].as_u64() {
                    regressions.push(json!({"object":name,"increased":key}));
                }
            }
            let changed = old.geometry_hash() != m.geometry_hash();
            let (mut entry, stat) =
                refine::indexed(name, &rev, source, m.clone(), None, None, false)?;
            entry.shading_normals = m.shading_normals();
            if plan.is_some() {
                edits.push(Edit::Replace(Box::new(entry)));
            }
            let error = distance(m, &surface)?;
            if self.max_error_mm.is_some_and(|limit| error > limit) {
                error_met = false;
                regressions.push(json!({"object":name,"max_sample_mm":error}));
            }
            let mut row = json!({"object":name,"source":inspect(name,source)?,"before":before,"after":after,"before_max_sample_mm":distance(old,&surface)?,"after_max_sample_mm":error,"anchors":stat,"geometry_changed":changed,"repack":old.f!=m.f || old.render_split().f!=m.render_split().f});
            if plan.is_none() {
                row.as_object_mut().unwrap().remove("before");
            }
            rows.push(row);
        }
        rows.sort_by_key(|v| std::cmp::Reverse(v["after"]["inward_corners"].as_u64()));
        let count: usize = parts.values().map(|m| m.f.len()).sum();
        let mut contacts = Value::Null;
        if let Some(path) = &self.contacts {
            let spec: crate::relations::Relations = serde_json::from_slice(&fs::read(path)?)?;
            let check = spec.evaluate(&parts)?;
            if check["passed"] != true {
                regressions.push(json!("contacts"));
            }
            contacts = check;
        }
        if plan.is_some() {
            audit(&parts)?;
        }
        let accepted = error_met
            && self.target.is_none_or(|n| n == count)
            && (!self.strict || regressions.is_empty());
        let unchanged_objects = parts.len() - selected.len();
        let recipe = serde_json::to_value(&plan)?;
        if accepted && let Some(file) = &self.output {
            let mut project = Project::read(&serde_json::to_vec(&dst.project)?)?;
            if let Some(Edit::Replace(entry)) = edits.first_mut() {
                entry.cleanup_plan = plan.map(Box::new);
            }
            project.push(Edit::Group {
                name: format!(
                    "cleanup {rev} {}",
                    blake3::hash(&serde_json::to_vec(&recipe)?).to_hex()
                ),
                edits,
            });
            crate::project::create(&project, file)?;
        }
        println!(
            "{}",
            json!({"source_revision":rev,"target_revision":target,"objects":rows,"triangles":count,"accepted":accepted,"unchanged_objects":unchanged_objects,"poses_tested":after_pose["poses_tested"],"regressions":regressions,"contacts":contacts,"plan":recipe,"history":previous})
        );
        ensure!(accepted, "cleanup failed budget or regression checks");
        Ok(())
    }
}
