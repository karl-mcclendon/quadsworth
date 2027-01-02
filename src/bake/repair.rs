use super::*;
use crate::{
    crossings::Guard,
    reference_camera::Camera,
    reference_raster,
    scene::{Edit, Project},
};
use raster::Tile;

#[derive(clap::Args)]
pub struct Repair {
    #[command(flatten)]
    bake: Options,
    #[arg(
        long = "target",
        help = "Require this exact input and output triangle count"
    )]
    budget: Option<usize>,
    #[arg(long, help = "New editable project for accepted topology changes")]
    write_target: Option<PathBuf>,
    #[arg(long, default_value_t = 8)]
    attempts: usize,
    #[arg(long, value_delimiter = ',')]
    protect: Vec<String>,
    #[arg(long)]
    preserve_silhouette: bool,
}
type Triangle = [u32; 3];
type UV = [Vec2; 3];
struct Candidate {
    mesh: Mesh,
    uv: Vec<UV>,
    from: Vec3,
    to: Vec3,
}
fn oriented(m: &Mesh, f: Triangle) -> Vec3 {
    let [a, b, c] = f.map(|v| m.p[v as usize]);
    (b - a).cross(c - a).normalize_or_zero()
}
fn area([a, b, c]: UV) -> f32 {
    (b - a).perp_dot(c - a)
}
fn protected(m: &Mesh, v: u32) -> bool {
    m.mask[v as usize] > 0. || m.marks.values().any(|&i| i == v)
}
struct Topology {
    incident: Vec<Vec<usize>>,
    adjacent: Vec<BTreeSet<u32>>,
    edges: BTreeMap<(u32, u32), Vec<usize>>,
    coords: Vec<Option<Vec2>>,
}
impl Topology {
    fn new(m: &Mesh, uv: &[UV]) -> Self {
        let mut incident = vec![vec![]; m.p.len()];
        let mut adjacent = vec![BTreeSet::new(); m.p.len()];
        let mut edges = BTreeMap::<_, Vec<_>>::new();
        let mut coords = vec![None; m.p.len()];
        let mut split = BTreeSet::new();
        for (fi, f) in m.f.iter().enumerate() {
            for k in 0..3 {
                let a = f[k];
                let b = f[(k + 1) % 3];
                incident[a as usize].push(fi);
                adjacent[a as usize].insert(b);
                adjacent[b as usize].insert(a);
                edges.entry((a.min(b), a.max(b))).or_default().push(fi);
                let u = uv[fi][k];
                if coords[a as usize].replace(u).is_some_and(|v| v != u) {
                    split.insert(a);
                }
            }
        }
        for (&(a, b), faces) in &edges {
            if faces.len() != 2 {
                split.extend([a, b]);
            }
        }
        for i in split {
            coords[i as usize] = None;
        }
        Self {
            incident,
            adjacent,
            edges,
            coords,
        }
    }
    fn donor(&self, m: &Mesh, uv: &[UV], a: u32, b: u32, errors: &[usize]) -> Option<f32> {
        let x = a as usize;
        let y = b as usize;
        self.coords[x]?;
        let dest = self.coords[y]?;
        if protected(m, a)
            || protected(m, b)
            || self.adjacent[x].intersection(&self.adjacent[y]).count() != 2
        {
            return None;
        }
        let mut cost = 0.0f32;
        for &fi in &self.incident[x] {
            let f = m.f[fi];
            if errors[fi] > 0 || f.iter().any(|&v| protected(m, v)) {
                return None;
            }
            let n = oriented(m, f);
            cost = cost.max(n.dot(m.p[y] - m.p[x]).abs());
            if f.contains(&b) {
                continue;
            }
            let mut next = uv[fi];
            next[f.iter().position(|&v| v == a)?] = dest;
            if area(next) / area(uv[fi]) < 0.2
                || oriented(m, f.map(|v| if v == a { b } else { v })).dot(n) < 0.97
            {
                return None;
            }
        }
        Some(cost + 0.002 * m.p[x].distance(m.p[y]))
    }
}
fn candidates(
    j: &Job,
    uv: &[UV],
    tile: &Tile,
    source: &Mesh,
    limit: usize,
) -> Result<Vec<Candidate>> {
    let m = &j.original;
    let topo = Topology::new(m, uv);
    let mut errors = vec![0usize; m.f.len()];
    for p in &tile.pixels {
        if p.rejected != 0 && p.missed == 0 {
            errors[p.face as usize] += 1;
        }
    }
    let mut donors = vec![];
    let mut receivers = vec![];
    for (&(u, v), faces) in &topo.edges {
        if faces.len() != 2 {
            continue;
        }
        for (a, b) in [(u, v), (v, u)] {
            if let Some(cost) = topo.donor(m, uv, a, b, &errors) {
                donors.push((cost, a, b));
            }
        }
        let score = errors[faces[0]] + errors[faces[1]];
        if score > 0
            && faces
                .iter()
                .all(|&i| m.f[i].iter().all(|&v| !protected(m, v)))
        {
            receivers.push((score, u, v, faces));
        }
    }
    if donors.is_empty() || receivers.is_empty() {
        return Ok(vec![]);
    }
    donors.sort_by(|x, y| x.0.total_cmp(&y.0));
    receivers.sort_by_key(|r| std::cmp::Reverse(r.0));
    let proj = Projector::new(source, j.name)?;
    let normals = m.shading_normals();
    let mut out = vec![];
    for (_, u, v, faces) in receivers {
        let a = m.p[u as usize];
        let b = m.p[v as usize];
        let mid = a.midpoint(b);
        let length = a.distance(b);
        let n = (normals[u as usize] + normals[v as usize]).normalize_or_zero();
        let Some(hit) = proj.aligned(mid.as_dvec3(), n.as_dvec3(), length as f64 * 0.3) else {
            continue;
        };
        let point = hit.point.as_vec3();
        if hit.normal.dot(n.as_dvec3()) < 0.45 {
            continue;
        }
        let Some(&(_, x, y)) = donors.iter().find(|&&(_, x, y)| {
            faces
                .iter()
                .all(|&i| !m.f[i].contains(&x) && !m.f[i].contains(&y))
        }) else {
            continue;
        };
        let mut mesh = m.clone();
        let mut charts = uv.to_vec();
        let mut removed = vec![];
        for &i in &topo.incident[x as usize] {
            if mesh.f[i].contains(&y) {
                removed.push(i);
                continue;
            }
            let k = mesh.f[i].iter().position(|&p| p == x).unwrap();
            mesh.f[i][k] = y;
            charts[i][k] = topo.coords[y as usize].unwrap();
        }
        if removed.len() != 2 {
            continue;
        }
        mesh.p[x as usize] = point;
        mesh.colors[x as usize] = m.colors[u as usize].midpoint(m.colors[v as usize]);
        let mut ns = normals.clone();
        ns[x as usize] = hit.normal.as_vec3();
        let mut valid = true;
        for (&fi, free) in faces.iter().zip(removed) {
            let f = m.f[fi];
            let k = f.iter().position(|&p| p != u && p != v).unwrap();
            let [l, r] = [(k + 1) % 3, (k + 2) % 3];
            let t = uv[fi];
            let middle = t[l].midpoint(t[r]);
            mesh.f[fi] = [f[l], x, f[k]];
            mesh.f[free] = [x, f[r], f[k]];
            charts[fi] = [t[l], middle, t[k]];
            charts[free] = [middle, t[r], t[k]];
            valid &= [fi, free]
                .iter()
                .all(|&i| oriented(&mesh, mesh.f[i]).dot(oriented(m, f)) > 0.75);
        }
        if !valid {
            continue;
        }
        mesh.shading = Some((mesh.geometry_hash(), ns));
        mesh.check()?;
        out.push(Candidate {
            mesh,
            uv: charts,
            from: m.p[x as usize],
            to: point,
        });
        if out.len() == limit {
            break;
        }
    }
    Ok(out)
}
fn silhouettes(m: &Mesh, full: [Vec3; 2]) -> Result<Vec<bool>> {
    let [lo, hi] = full;
    let parts = Objects::from([("part".into(), m.clone())]);
    let mut mask = vec![];
    for axes in [
        [Vec3::X, Vec3::Y, Vec3::Z],
        [Vec3::Z, Vec3::Y, -Vec3::X],
        [Vec3::X, Vec3::Z, -Vec3::Y],
    ] {
        let cam = Camera {
            axes,
            origin: Vec2::splat(256.),
            center: hi.midpoint(lo),
            distance: None,
            scale: (hi - lo).max_element() / 508.,
        };
        mask.extend(
            reference_raster::raster(&parts, &cam, [0, 0, 512, 512], false)?
                .into_iter()
                .map(|p| p.is_some()),
        );
    }
    Ok(mask)
}
fn quality(tile: &Tile, visibility: &crate::collider::Projector) -> [usize; 4] {
    let mut open = 0;
    for p in &tile.pixels {
        if p.rejected == 0 {
            continue;
        }
        let pos = Vec3::from(p.pos).as_dvec3();
        if super::output::exposed(visibility, pos) {
            open += 1;
        }
    }
    [
        open,
        tile.stats.rejected,
        tile.stats.missed,
        tile.stats.uncovered_faces + tile.stats.zero_area,
    ]
}
impl Repair {
    pub(super) fn protected(&self, name: &str) -> bool {
        self.protect.iter().any(|p| scene::matches(name, p))
    }
    pub fn run(&self, no_cache: bool) -> Result<()> {
        ensure!(self.attempts <= 128, "maximum 128 geometry trials");
        self.bake.process(no_cache, Some(self))
    }
    fn target(&self) -> PathBuf {
        self.write_target
            .clone()
            .unwrap_or_else(|| self.bake.destination().with_extension("repaired.qw"))
    }
    pub(super) fn optimize(
        &self,
        ctx: &ContextData,
        jobs: &mut [Job],
        tiles: &mut [Tile],
        atlas: &mut atlas::Atlas,
        report: &mut Value,
        dst: &Model,
    ) -> Result<Option<(Project, PathBuf)>> {
        let budget = report["triangles"].as_u64().unwrap() as usize;
        ensure!(
            self.budget.is_none_or(|n| n == budget),
            "requested budget must equal the current target triangle count ({budget})"
        );
        let file = self.target();
        ensure!(
            file.extension().is_some_and(|e| e == "qw"),
            "expected .qw repair output"
        );
        crate::output::outside(&file, Some(&ctx.opts.destination()))?;
        let protected = if self.protect.is_empty() {
            BTreeSet::new()
        } else {
            scene::selection(&dst.parts, &self.protect)?
        };
        let mut order: Vec<_> = (0..jobs.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(tiles[i].stats.rejected - tiles[i].stats.missed));
        let mut trials = vec![];
        let mut parts = dst.parts.clone();
        let mut edits = vec![];
        let mut all = Mesh::default();
        for m in parts.values() {
            all.append(m);
        }
        let mut visibility = Projector::new(&all, "target")?;
        for i in order {
            let j = &jobs[i];
            if trials.len() >= self.attempts {
                break;
            }
            if protected.contains(j.name) || j.sources.len() != 1 || tiles[i].stats.rejected == 0 {
                continue;
            }
            let name = j.name;
            let source = &ctx.parts[*j.sources.first().unwrap()];
            let attempts = candidates(
                j,
                &atlas.uv[name],
                &tiles[i],
                source,
                (self.attempts - trials.len()).min(2),
            )?;
            if attempts.is_empty() {
                continue;
            }
            let base = quality(&tiles[i], &visibility);
            let bounds = j.original.bounds();
            let mask = if self.preserve_silhouette {
                silhouettes(&j.original, bounds)?
            } else {
                vec![]
            };
            let mut accepted = None;
            for candidate in attempts {
                let mut trial = json!({"object":name,"from_mm":candidate.from,"to_mm":candidate.to,"before":base,"kept":false});
                if self.preserve_silhouette && silhouettes(&candidate.mesh, bounds)? != mask {
                    trial["reason"] = json!("silhouette");
                    trials.push(trial);
                    continue;
                }
                let mut scene = Mesh::default();
                for (key, m) in &parts {
                    scene.append(if name == key { &candidate.mesh } else { m });
                }
                if Guard::new(&scene, 0.).self_hits().0 > Guard::new(&all, 0.).self_hits().0 {
                    trial["reason"] = json!("crossings");
                    trials.push(trial);
                    continue;
                }
                let (mesh, stream) = atlas::split(&candidate.mesh, &candidate.uv)?;
                let next = Job {
                    name,
                    sources: j.sources.clone(),
                    extras: j.extras.clone(),
                    rules: j.rules.clone(),
                    original: candidate.mesh,
                    mesh,
                    stream,
                    offsets: None,
                };
                let tile = ctx.tile(&next)?;
                let vis = Projector::new(&scene, "candidate")?;
                let after = quality(&tile, &vis);
                trial["after"] = json!(after);
                let no_regression = after.iter().zip(base).all(|(&a, b)| a <= b)
                    && tile.stats.light_error <= tiles[i].stats.light_error + 0.0001;
                if no_regression
                    && after < base
                    && super::seam::trial_ok(j, &tiles[i], &next, &tile, ctx.opts)
                {
                    trial["kept"] = json!(true);
                    trial["reason"] = json!("lower projection error");
                    accepted = Some((next, tile, candidate.uv, scene, vis));
                    trials.push(trial);
                    break;
                }
                trial["reason"] = json!("no improvement within error limits");
                trials.push(trial);
            }
            if let Some((next, tile, uv, scene, vis)) = accepted {
                edits.push(Edit::Replace(Box::new(retopo::Indexed::snapshot(
                    name,
                    &next.original,
                ))));
                parts.insert(name.to_owned(), next.original.clone());
                atlas.uv.insert(name.to_owned(), uv);
                jobs[i] = next;
                tiles[i] = tile;
                all = scene;
                visibility = vis;
            }
        }
        report["geometry"] = json!({"budget":budget,"preserve_silhouette":self.preserve_silhouette,"trials":trials,"accepted":edits.len(),"quality_order":["exposed_rejections","rejections","misses","uncovered"]});
        if edits.is_empty() && self.write_target.is_none() {
            return Ok(None);
        }
        ensure!(
            !file.try_exists()?,
            "repair target already exists: {}",
            file.display()
        );
        let mut project = crate::project::load(&dst.path)?;
        if let Some(source) = &mut project.source
            && source.is_relative()
        {
            *source = crate::parent(&dst.path).join(&source).canonicalize()?;
        }
        if !edits.is_empty() {
            project.push(Edit::Group {
                name: "redistribute triangles for normal transfer".into(),
                edits,
            });
        }
        let plan = if let Some(path) = &self.bake.plan {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            Plan::default()
        };
        atlas.refresh(ctx.opts, &parts, &plan)?;
        fs::write(ctx.stage.join("atlas.json"), serde_json::to_vec(atlas)?)?;
        report["geometry"]["output"] = json!(file);
        report["input_revision"] = report["target_revision"].take();
        let key = crate::session::file_key(&serde_json::to_vec(&project)?, &[])?;
        report["target_revision"] = json!(
            crate::session::revision(key, project.source.as_deref())?
                .to_hex()
                .to_string()
        );
        Ok(Some((project, file)))
    }
}
