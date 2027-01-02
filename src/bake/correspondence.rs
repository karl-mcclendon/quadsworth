use super::*;

#[derive(Clone, Copy)]
struct Candidate {
    offset: Vec3,
    cost: f32,
}
pub(super) struct Field {
    pub offsets: Vec<Vec3>,
    pub reused: bool,
    pub key: String,
}
impl ContextData<'_> {
    pub fn field(&self, job: &Job, proj: &Projector) -> Result<Field> {
        let m = &job.original;
        let mut h = blake3::Hasher::new();
        h.update(env!("QUADSWORTH_BUILD").as_bytes());
        h.update(b"correspondence");
        h.update(m.geometry_hash().as_bytes());
        let normals = m.shading_normals();
        h.update(bytemuck::cast_slice(&normals));
        if let Some(prior) = &job.offsets {
            h.update(bytemuck::cast_slice(prior));
        }
        for &name in &job.sources {
            h.update(self.parts[name].geometry_hash().as_bytes());
        }
        h.update(job.name.as_bytes());
        let key = h.finalize().to_hex().to_string();
        let file = Path::new(".cache").join(&key);
        let old = self.opts.destination().join(&file);
        let new = self.stage.join(&file);
        if !self.no_cache && old.exists() {
            let data = fs::read(&old)?;
            ensure!(
                data.len() == 32 + 12 * m.p.len()
                    && blake3::hash(&data[32..]).as_bytes() == &data[..32],
                "invalid correspondence, use --no-cache"
            );
            let offsets = data[32..]
                .as_chunks::<12>()
                .0
                .iter()
                .map(|v| bytemuck::pod_read_unaligned(v))
                .collect();
            fs::write(new, data)?;
            return Ok(Field {
                offsets,
                reused: true,
                key,
            });
        }
        let mut graph = vec![BTreeSet::new(); m.p.len()];
        for f in &m.f {
            for k in 0..3 {
                let a = f[k] as usize;
                let b = f[(k + 1) % 3] as usize;
                if normals[a].dot(normals[b]) > 0.45 {
                    graph[a].insert(b);
                    graph[b].insert(a);
                }
            }
        }
        let mut choices = vec![];
        for (i, &v) in m.p.iter().enumerate() {
            let p = v.as_dvec3();
            let dir = normals[i].as_dvec3();
            let len = graph[i].iter().map(|&j| m.p[j].distance(v)).sum::<f32>()
                / (graph[i].len().max(1) as f32);
            let scale = len.max(0.01);
            let mut list = vec![];
            let mut add = |hit: Projection, prior: f32| {
                let delta = hit.point.as_vec3() - v;
                let score =
                    delta.length() / scale + (1. - hit.normal.dot(dir) as f32) * 0.55 + prior;
                list.push(Candidate {
                    offset: delta,
                    cost: score,
                });
            };
            let hit = proj.anchor(p)?;
            let range = (0.55 * scale as f64).max(hit.point.distance(p) * 1.2);
            add(hit, 0.);
            if let Some(existing) = &job.offsets {
                add(proj.anchor((v + existing[i]).as_dvec3())?, -0.1);
            }
            if let Some(other) = proj.aligned(p, dir, range) {
                add(other, 0.);
            }
            if let Some(point) = proj.ray(p + range * dir, -dir)
                && point.distance(p) <= range
            {
                add(proj.anchor(point)?, 0.);
            }
            choices.push(list);
        }
        let mut offsets: Vec<Vec3> = choices.iter().map(|v| v[0].offset).collect();
        for _ in 0..4 {
            for (i, list) in choices.iter().enumerate() {
                let score = |c: &Candidate| {
                    let penalty = graph[i]
                        .iter()
                        .map(|&j| {
                            let local = m.p[i].distance(m.p[j]).max(0.001);
                            (c.offset.distance(offsets[j]) / local).min(1.)
                        })
                        .sum::<f32>();
                    c.cost + 0.7 * penalty / graph[i].len().max(1) as f32
                };
                offsets[i] = list
                    .iter()
                    .min_by(|a, b| score(a).total_cmp(&score(b)))
                    .unwrap()
                    .offset;
            }
        }
        let bytes = bytemuck::cast_slice(&offsets);
        let mut data = blake3::hash(bytes).as_bytes().to_vec();
        data.extend(bytes);
        fs::write(new, data)?;
        Ok(Field {
            offsets,
            reused: false,
            key,
        })
    }
}
