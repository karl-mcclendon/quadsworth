use super::{Environment, Mesh};
use anyhow::{Result, ensure};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Smoothing {
    iterations: usize,
    strength: f64,
}

struct Neighborhood {
    links: Vec<Vec<usize>>,
    boundary: Vec<bool>,
}

impl Neighborhood {
    fn new(mesh: &Mesh) -> Result<Self> {
        let mut links = vec![Vec::new(); mesh.p.len()];
        for face in &mesh.f {
            let [a, b, c] = face.map(|v| v as usize);
            ensure!(
                a < links.len() && b < links.len() && c < links.len(),
                "invalid vertex in contact mesh"
            );
            links[a].extend([b, c]);
            links[b].extend([a, c]);
            links[c].extend([a, b]);
        }
        let mut boundary = vec![false; links.len()];
        for (i, neighbors) in links.iter_mut().enumerate() {
            neighbors.sort_unstable();
            boundary[i] = neighbors.chunk_by(|a, b| a == b).any(|run| run.len() != 2);
            neighbors.dedup();
        }
        Ok(Self { links, boundary })
    }
    fn average(&self, points: &[DVec3], i: usize) -> DVec3 {
        let links = &self.links[i];
        if links.is_empty() {
            return points[i];
        }
        links.iter().map(|&j| points[j]).sum::<DVec3>() / links.len() as f64
    }
}

impl Smoothing {
    pub(super) fn default_proxy() -> Option<Self> {
        Some(Self {
            iterations: 2,
            strength: 0.30,
        })
    }

    pub(crate) fn default_relaxation() -> Option<Self> {
        Some(Self {
            iterations: 12,
            strength: 0.7,
        })
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100).contains(&self.iterations) && self.strength > 0. && self.strength <= 1.,
            "smoothing requires 1..=100 iterations and 0 < strength <= 1"
        );
        Ok(())
    }
    pub(super) fn proxy(&self, mesh: &Mesh, p: &mut [DVec3]) -> Result<f64> {
        self.validate()?;
        let graph = Neighborhood::new(mesh)?;
        let mut lap = vec![DVec3::ZERO; p.len()];
        for _ in 0..self.iterations {
            for (i, l) in lap.iter_mut().enumerate() {
                if !graph.boundary[i] {
                    *l = graph.average(p, i) - p[i];
                }
            }
            for (i, q) in p.iter_mut().enumerate() {
                if !graph.boundary[i] {
                    *q += 0.5 * self.strength * (lap[i] - graph.average(&lap, i));
                }
            }
        }
        for f in &mesh.f {
            let [a, b, c] = f.map(|i| mesh.p[i as usize].as_dvec3());
            let [u, v, w] = f.map(|i| p[i as usize]);
            let n = (b - a).cross(c - a);
            ensure!(
                n == DVec3::ZERO || n.dot((v - u).cross(w - u)) > 0.,
                "proxy smoothing folded a face, reduce iterations or strength"
            );
        }
        Ok(mesh
            .p
            .iter()
            .zip(p)
            .map(|(a, b)| b.distance(a.as_dvec3()))
            .fold(0., f64::max))
    }

    pub(crate) fn relax(
        &self,
        mesh: &Mesh,
        points: &mut [DVec3],
        weights: &[f64],
        env: &Environment,
        radii: &[f64],
    ) -> Result<Value> {
        self.validate()?;
        let graph = Neighborhood::new(mesh)?;
        let reference: Vec<_> = mesh.p.iter().map(|p| p.as_dvec3()).collect();
        let mut displacement = vec![DVec3::ZERO; points.len()];
        let projected = points.to_vec();
        for _ in 0..self.iterations {
            for (i, d) in displacement.iter_mut().enumerate() {
                *d = points[i] - reference[i];
            }
            for (i, q) in points.iter_mut().enumerate() {
                if weights[i] > 0. {
                    let mean = graph.average(&displacement, i);
                    *q = reference[i] + displacement[i].lerp(mean, self.strength);
                }
            }
            env.project(points, &reference, weights, radii, 0.);
        }
        for _ in 0..2 {
            env.project(points, &reference, weights, radii, 0.);
        }
        let mut peak = 0.0_f64;
        let mut moved = 0;
        for (p, q) in projected.iter().zip(points.iter()) {
            let distance = p.distance(*q);
            peak = peak.max(distance);
            moved += usize::from(distance > 1e-5);
        }
        Ok(
            json!({"iterations":self.iterations,"strength":self.strength,"affected_vertices":moved,"max_adjustment_mm":peak}),
        )
    }
}
