use super::*;

pub(super) fn resolve<'a>(
    ctx: &ContextData<'a>,
    jobs: &mut [Job<'a>],
    plan: &Plan,
) -> Result<Value> {
    let discard = if plan.discard.is_empty() {
        BTreeSet::new()
    } else {
        scene::selection(ctx.parts, &plan.discard)?
    };
    let mut base = BTreeMap::new();
    let mut assigned = BTreeSet::new();
    let mut target = Mesh::default();
    let mut owner = vec![];
    for (i, j) in jobs.iter().enumerate() {
        for &s in &j.sources {
            base.entry(s).or_insert(i);
        }
        assigned.extend(j.sources.iter().chain(&j.extras).copied());
        target.append(&j.original);
        owner.resize(target.f.len(), i);
    }
    ensure!(
        assigned.is_disjoint(&discard),
        "discard intersects an explicit detail or base source"
    );
    let projector = Projector::new(&target, "target")?;
    let [lo, hi] = target.bounds();
    let extent = lo.distance(hi);
    let mut inferred = vec![];
    let mut unmatched = vec![];
    for (name, m) in ctx.parts {
        if assigned.contains(name.as_str()) || discard.contains(name.as_str()) {
            continue;
        }
        if let Some((parent, _)) = ctx.library.families.get(name)
            && let Some(&i) = base.get(parent.as_str())
        {
            jobs[i].extras.insert(name);
            inferred.push(
                json!({"source":name,"target":jobs[i].name,"basis":"construction","confidence":1.}),
            );
            continue;
        }
        let [a, b] = m.bounds();
        let radius = (a.distance(b) * 0.4).clamp(extent * 0.003, extent * 0.035);
        let mut votes = BTreeMap::<usize, f32>::new();
        let mut count = 0;
        for t in m.f.iter().step_by(m.f.len().div_ceil(32).max(1)) {
            count += 1;
            let [a, b, c] = t.map(|v| m.p[v as usize]);
            let p = ((a + b + c) / 3.).as_dvec3();
            let n = (b - a).cross(c - a).normalize_or_zero().as_dvec3();
            let h = projector.anchor(p)?;
            let nearest = owner[h.face];
            let visible = ctx
                .scene
                .segment(p + n * 0.002, n, radius as f64, (0, usize::MAX))
                .is_none();
            let aligned = projector
                .aligned(p, n, radius as f64)
                .filter(|v| owner[v.face] != nearest);
            for hit in std::iter::once(h).chain(aligned) {
                let i = owner[hit.face];
                let d = hit.point.distance(p) as f32 / radius;
                if d > 1. {
                    continue;
                }
                let material = jobs[i]
                    .sources
                    .iter()
                    .any(|s| ctx.library.material(s) == ctx.library.material(name));
                let alignment = hit.normal.dot(n).max(0.) as f32;
                let score = (1. - d)
                    * (0.4 + 0.6 * alignment)
                    * if material { 1.6 } else { 1. }
                    * if visible { 1. } else { 0.55 };
                *votes.entry(i).or_default() += score;
            }
        }
        let sum = votes.values().sum::<f32>();
        if let Some((&i, &v)) = votes.iter().max_by(|a, b| a.1.total_cmp(b.1))
            && v > 0.04 * count as f32
        {
            jobs[i].extras.insert(name);
            inferred.push(json!({"source":name,"target":jobs[i].name,"basis":"spatial","confidence":v/sum,"support":v/count as f32}));
        } else {
            unmatched.push(name);
        }
    }
    let findings = visibility(ctx, jobs, &assigned, &discard, [lo, hi])?;
    unmatched.retain(|name| !jobs.iter().any(|j| j.extras.contains(name.as_str())));
    let rules: Vec<_> = jobs
        .iter()
        .filter(|j| !j.extras.is_empty())
        .map(|j| json!({"objects":[j.name],"details":j.extras}))
        .collect();
    Ok(
        json!({"visibility":{"views":8,"decisions":findings},"sources":ctx.parts.len(),"assigned":assigned.len(),"inferred":inferred,"unmatched":unmatched,"discard":discard,"rules":rules}),
    )
}

#[derive(Default)]
struct Support {
    samples: usize,
    views: u8,
    score: f32,
}
fn visibility<'a>(
    ctx: &ContextData<'a>,
    jobs: &mut [Job<'a>],
    assigned: &BTreeSet<&str>,
    discard: &BTreeSet<&str>,
    bounds: [Vec3; 2],
) -> Result<Vec<Value>> {
    use crate::{reference_camera::Camera, reference_raster::raster};
    if ctx
        .parts
        .keys()
        .all(|s| assigned.contains(s.as_str()) || discard.contains(s.as_str()))
    {
        return Ok(vec![]);
    }
    let [lo, hi] = bounds;
    let target: Objects = jobs
        .iter()
        .map(|j| (j.name.to_owned(), j.mesh.clone()))
        .collect();
    let lookup: Vec<_> = target
        .keys()
        .map(|s| jobs.iter().position(|j| j.name == s).unwrap())
        .collect();
    let keys: Vec<_> = ctx.parts.keys().map(String::as_str).collect();
    let size = ctx.opts.size.clamp(192, 1024);
    let mut votes: BTreeMap<&str, BTreeMap<usize, Support>> = BTreeMap::new();
    for view in 0..8 {
        let sign = |k| if view & k == 0 { -1. } else { 1. };
        let front = Vec3::new(sign(1), 0.55 * sign(2), sign(4)).normalize();
        let right = Vec3::Y.cross(front).normalize();
        let up = front.cross(right);
        let span = (hi - lo).dot(right.abs()).max((hi - lo).dot(up.abs()));
        let cam = Camera {
            axes: [right, up, front],
            center: (hi + lo) * 0.5,
            origin: Vec2::splat(size as f32 / 2.),
            scale: span / (size - 2) as f32,
            distance: None,
        };
        let high = raster(ctx.parts, &cam, [0, 0, size, size], false)?;
        let low = raster(&target, &cam, [0, 0, size, size], false)?;
        for (a, b) in high.into_iter().zip(low) {
            let (Some(a), Some(b)) = (a, b) else { continue };
            let name = keys[a.object as usize];
            if assigned.contains(name) || discard.contains(name) {
                continue;
            }
            let i = lookup[b.object as usize];
            let job = &jobs[i];
            let [u, v, w] = job.mesh.f[b.face as usize].map(|id| id as usize);
            let n = job.stream.normals[u] * b.barycentric.x
                + job.stream.normals[v] * b.barycentric.y
                + job.stream.normals[w] * b.barycentric.z;
            let alignment = n.dot(front);
            if alignment < 0.32 {
                continue;
            }
            let [x, y, z] = [u, v, w].map(|id| job.mesh.p[id]);
            let reach = job
                .rules
                .iter()
                .rev()
                .filter(|r| r.center_mm.is_none())
                .find_map(|r| r.cage_mm)
                .unwrap_or_else(|| {
                    ((x.distance(y) + x.distance(z) + y.distance(z)) * 0.15).max(0.5)
                });
            let offset = (a.depth - b.depth).abs() / reach;
            if offset > 1. {
                continue;
            }
            let vote = votes.entry(name).or_default().entry(i).or_default();
            vote.samples += 1;
            vote.views |= 1 << view;
            vote.score += alignment / (1. + offset * offset);
        }
    }
    let mut findings = vec![];
    for (s, options) in votes {
        let total = options.values().map(|v| v.score).sum::<f32>();
        let owner = jobs.iter().position(|j| j.extras.contains(s));
        let prior = owner.and_then(|i| options.get(&i)).map_or(0., |v| v.score);
        let Some((&i, top)) = options
            .iter()
            .filter(|(i, _)| Some(**i) != owner)
            .max_by(|a, b| a.1.score.total_cmp(&b.1.score))
        else {
            continue;
        };
        let compatible = owner.is_none_or(|o| {
            jobs[o].sources.iter().any(|a| {
                jobs[i]
                    .sources
                    .iter()
                    .any(|b| ctx.library.material(a) == ctx.library.material(b))
            })
        });
        let support = top.score / total;
        let related = ctx.library.families.contains_key(s)
            && jobs[i]
                .sources
                .iter()
                .any(|part| ctx.library.families.contains_key(*part));
        let adopt = compatible
            && top.views.count_ones() >= 2
            && top.samples >= 5
            && ((support >= 0.60 && top.score > 2. * prior) || (related && support >= 0.25));
        findings.push(json!({"source":s,"shared_family_type":related,"original":owner.map(|o|jobs[o].name),"candidate":jobs[i].name,"views":top.views.count_ones(),"samples":top.samples,"weight":support,"compatible":compatible,"applied":adopt}));
        if adopt {
            jobs[i].extras.insert(s);
        }
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f["samples"].as_u64().unwrap()));
    Ok(findings)
}
