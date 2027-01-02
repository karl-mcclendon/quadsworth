use super::*;
use crate::{mesh::Mesh, regions};
use std::collections::BTreeSet;
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    sources: Vec<String>,
    max_distance_mm: f32,
    min_normal_dot: f32,
    iterations: u16,
    own: Option<Weights>,
    own_fraction: Option<f32>,
}
impl Settings {
    pub(super) fn bind(
        &self,
        parts: &Objects,
        fields: &BTreeMap<String, Vec<Row>>,
        ids: &BTreeMap<String, usize>,
        mesh: &Mesh,
    ) -> Result<(Vec<Row>, Value)> {
        ensure!(
            self.max_distance_mm > 0.
                && self.max_distance_mm.is_finite()
                && (-1.0..=1.).contains(&self.min_normal_dot)
                && self.iterations <= 1024,
            "invalid transfer bounds"
        );
        let fraction = self.own_fraction.unwrap_or_default();
        ensure!(
            (0.0..=1.).contains(&fraction) && self.own.is_some() == (fraction > 0.),
            "independent controls require own and positive own_fraction"
        );
        let own = self
            .own
            .as_ref()
            .map(|w| weights::parse(w, ids))
            .transpose()?
            .unwrap_or_default();
        let mut faces = vec![];
        for name in scene::selection(parts, &self.sources)? {
            let m = &parts[name];
            let rows = fields
                .get(name)
                .with_context(|| format!("transfer needs a bound source before use: {name}"))?;
            for f in &m.f {
                let pts = f.map(|i| m.p[i as usize].as_dvec3());
                let normal = (pts[1] - pts[0])
                    .cross(pts[2] - pts[0])
                    .normalize_or_zero()
                    .as_vec3();
                faces.push((pts, normal, f.map(|i| &rows[i as usize])));
            }
        }
        let mut result = vec![Row::new(); mesh.p.len()];
        let mut max_gap = 0f64;
        let mut fixed = vec![false; mesh.p.len()];
        for (v, normal) in mesh.normals().into_iter().enumerate() {
            let p = mesh.p[v].as_dvec3();
            let mut best = f64::from(self.max_distance_mm).powi(2);
            let mut seed = None;
            for (verts, n, rows) in &faces {
                if n.dot(normal) < self.min_normal_dot {
                    continue;
                }
                if let Some((d, bary)) = regions::nearest(*verts, p)
                    && d <= best
                {
                    best = d;
                    seed = Some((bary, rows));
                }
            }
            if let Some((bary, rows)) = seed {
                max_gap = max_gap.max(best.sqrt());
                result[v] = mix(rows.iter().zip(bary).map(|(&row, w)| (row, w as f32)))?;
                fixed[v] = true;
            }
        }
        let mut links = vec![BTreeSet::new(); mesh.p.len()];
        for f in &mesh.f {
            for i in 0..3 {
                let (a, b) = (f[i] as usize, f[(i + 1) % 3] as usize);
                links[a].insert(b);
                links[b].insert(a);
            }
        }
        let matched = fixed.iter().filter(|v| **v).count();
        for _ in 0..self.iterations {
            if matched == result.len() {
                break;
            }
            let mut next = result.clone();
            for (i, adj) in links.iter().enumerate() {
                if fixed[i] {
                    continue;
                }
                if adj.iter().any(|&v| !result[v].is_empty()) {
                    next[i] = mix(adj.iter().map(|&v| (&result[v], 1.)))?;
                }
            }
            result = next;
        }
        let missing = result.iter().filter(|v| v.is_empty()).count();
        ensure!(
            missing == 0,
            "{missing} transfer vertices have no reachable seed; inspect distances, normals, connectivity and iterations"
        );
        if fraction > 0. {
            for row in &mut result {
                *row = mix([(&*row, 1. - fraction), (&own, fraction)])?
            }
        }
        Ok((
            result,
            json!({"matched":matched,"inpainted":mesh.p.len()-matched,"max_match_mm":max_gap,"own_fraction":fraction}),
        ))
    }
}
fn mix<'a>(rows: impl IntoIterator<Item = (&'a Row, f32)>) -> Result<Row> {
    let mut values = BTreeMap::new();
    for (row, t) in rows {
        for &(j, w) in row {
            *values.entry(j).or_insert(0.) += w * t
        }
    }
    weights::normalize(values.into_iter().collect())
}
