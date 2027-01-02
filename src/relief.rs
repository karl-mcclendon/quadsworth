use crate::{
    scene::Objects,
    surface::{cubic, indices},
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    object: String,
    #[schemars(with = "[f32; 3]")]
    direction: Vec3,
    guides: Vec<Guide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection: Option<crate::selection::Selection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    protect: Vec<crate::selection::Selection>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guide {
    name: Option<String>,
    points: Vec<[f32; 5]>,
    depth_mm: Option<f32>,
    #[serde(default)]
    closed: bool,
}

#[derive(Clone, Copy)]
struct Point {
    p: Vec3,
    radius: f32,
    height: f32,
}

fn smooth(t: f32) -> f32 {
    let u = t.clamp(0., 1.);
    u * u * (3. - 2. * u)
}

impl Guide {
    fn path(&self, axis: Vec3) -> Result<Vec<Point>> {
        let n = self.points.len();
        ensure!(
            n >= if self.closed { 3 } else { 1 } && n <= 4096,
            "expected 1–4096 controls, at least 3 for a loop"
        );
        ensure!(
            self.depth_mm.is_none_or(|v| v.is_finite() && v > 0.),
            "invalid depth_mm"
        );
        let mut out = Vec::new();
        for &[x, y, z, radius, height] in &self.points {
            ensure!(
                Vec3::new(x, y, z).is_finite()
                    && radius.is_finite()
                    && radius > 0.
                    && height.is_finite(),
                "invalid control or radius"
            );
        }
        for i in 0..if self.closed { n } else { n - 1 } {
            let knots = indices(i, n, self.closed).map(|j| self.points[j]);
            let p = knots.map(|k| Vec3::from_slice(&k));
            ensure!(
                (p[2] - p[1]).cross(axis).length_squared() > 1e-12,
                "coincident projected controls"
            );
            let [a, b] = [knots[1], knots[2]];
            let steps = ((p[1].distance(p[2]) * 9. / a[3].min(b[3])).ceil() as usize).max(8);
            ensure!(
                steps <= 4096 && out.len() + steps <= 65536,
                "guide too long relative to its radius"
            );
            for j in 0..steps {
                let t = j as f32 / steps as f32;
                let u = smooth(t);
                out.push(Point {
                    p: cubic(p, t),
                    radius: a[3] + u * (b[3] - a[3]),
                    height: a[4] + u * (b[4] - a[4]),
                });
            }
        }
        let [x, y, z, radius, height] = self.points[if self.closed { 0 } else { n - 1 }];
        out.push(Point {
            p: Vec3::new(x, y, z),
            radius,
            height,
        });
        if n == 1 {
            out.push(out[0]);
        }
        Ok(out)
    }
    fn apply(&self, axis: Vec3, vertices: &[Vec3], weights: &[f32], sum: &mut [f32]) -> Result<()> {
        let path = self.path(axis)?;
        let project = |p: Vec3| p - axis * p.dot(axis);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for sample in &path {
            let q = project(sample.p);
            lo = lo.min(q - sample.radius);
            hi = hi.max(q + sample.radius);
        }
        let active: Vec<_> = vertices
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| {
                let q = project(p);
                (weights[i] > 0. && q.cmpge(lo).all() && q.cmple(hi).all()).then_some(i)
            })
            .collect();
        let mut contributions = vec![(0.0f64, 0.0f64); active.len()];
        for (j, &a) in path.iter().enumerate() {
            let extent = |b: Point| (b.p - a.p).cross(axis).length();
            let length = if path.len() == 2 {
                1.
            } else {
                extent(path[j.saturating_sub(1)]) + extent(path[(j + 1).min(path.len() - 1)])
            };
            for (i, &index) in active.iter().enumerate() {
                let d = vertices[index] - a.p;
                let z = d.dot(axis);
                let ratio = (d - axis * z).length_squared() / (a.radius * a.radius);
                if ratio >= 1. {
                    continue;
                }
                let gate = self
                    .depth_mm
                    .map_or(1., |depth| smooth(2. - 2. * z.abs() / depth));
                let weight = length as f64 * (1. - ratio as f64).powi(24);
                contributions[i].0 += weight * (a.height * gate * smooth(1. - ratio.sqrt())) as f64;
                contributions[i].1 += weight;
            }
        }
        let mut affected = false;
        for (index, (height, weight)) in active.into_iter().zip(contributions) {
            if weight > 0. {
                let delta = (height / weight) as f32;
                sum[index] += delta;
                affected |= delta != 0.;
            }
        }
        ensure!(affected, "guide misses the active surface");
        Ok(())
    }
}
impl Relief {
    pub fn run(&self, objects: &mut Objects) -> Result<()> {
        let axis = self
            .direction
            .try_normalize()
            .context("invalid relief direction")?;
        ensure!(!self.guides.is_empty(), "no relief guides");
        let active = self
            .selection
            .as_ref()
            .map(|s| s.area(objects))
            .transpose()?;
        let mobility =
            crate::selection::mobility(objects, &self.object, active.as_ref(), &self.protect)?;
        let m = objects
            .get_mut(&self.object)
            .context("missing relief object")?;
        ensure!(m.mask.len() == m.p.len(), "invalid relief mask");
        let weights: Vec<_> = m
            .normals()
            .into_iter()
            .zip(mobility)
            .map(|(n, weight)| smooth(n.dot(axis) / 0.42) * weight)
            .collect();
        let mut offsets = vec![0.; m.p.len()];
        for (i, g) in self.guides.iter().enumerate() {
            g.apply(axis, &m.p, &weights, &mut offsets)
                .with_context(|| {
                    format!(
                        "{} relief guide {} {}",
                        self.object,
                        i + 1,
                        g.name.as_deref().unwrap_or_default()
                    )
                })?;
        }
        let mut points = m.p.clone();
        for ((p, d), w) in points.iter_mut().zip(offsets).zip(weights) {
            *p += axis * (d * w);
        }
        m.deform(points)?;
        m.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guide(points: Vec<[f32; 5]>) -> Guide {
        Guide {
            name: None,
            points,
            depth_mm: None,
            closed: false,
        }
    }
    #[test]
    fn signed_falloff_is_masked_and_depth_limited() {
        let mut g = guide(vec![[0., 0., 1., 2., -2.]]);
        g.depth_mm = Some(3.);
        let mut out = [0.; 5];
        g.apply(
            Vec3::Z,
            &[Vec3::Z, Vec3::X, Vec3::Z * 5., Vec3::X * 2., Vec3::ZERO],
            &[1., 1., 1., 1., 0.],
            &mut out,
        )
        .unwrap();
        assert_eq!(out, [-2., -1., 0., 0., 0.]);
        assert!(g.apply(Vec3::Z, &[Vec3::ZERO], &[0.], &mut [0.]).is_err());
    }

    #[test]
    fn opposite_faces_and_topology_are_preserved() {
        let mut objects = Objects::new();
        let mesh = crate::scene::Sphere {
            center: Vec3::ZERO,
            radius: 12.,
            segments: 64,
            color: None,
        }
        .build(64)
        .unwrap();
        let old = mesh.p.clone();
        let faces = mesh.f.clone();
        objects.insert("badge".into(), mesh);
        let op: Relief =
            serde_json::from_value(json!({"object":"badge","direction":[0,0,2],"guides":[
            {"points":[[0,0,12,4,3]]},{"points":[[0,0,12,3,-1]]}]}))
            .unwrap();
        op.run(&mut objects).unwrap();
        let m = &objects["badge"];
        assert_eq!(m.f, faces);
        assert!(m.p.iter().any(|p| p.z > 13.99));
        for (a, b) in old.iter().zip(&m.p) {
            if a.z <= 0. || a.truncate().length() >= 4. {
                assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn tapered_bends_are_continuous_and_invalid_paths_fail() {
        let g = guide(vec![
            [-2., 0., 0., 2., 0.1],
            [0., 1., 0., 3., 2.],
            [1., -1., 0., 2., 0.3],
        ]);
        let points: Vec<_> = (-200..=200).map(|i| Vec3::X * (i as f32 * 0.01)).collect();
        let mut result = [0.; 401];
        g.apply(Vec3::Z, &points, &[1.; 401], &mut result).unwrap();
        assert!(result.windows(2).all(|w| (w[1] - w[0]).abs() < 0.05));
        assert!(guide(vec![]).path(Vec3::Z).is_err());
        assert!(guide(vec![[0., 0., 0., 0., 1.]]).path(Vec3::Z).is_err());
        assert!(
            guide(vec![[0., 0., 0., 2., 1.], [0., 0., 1., 3., 2.]])
                .path(Vec3::Z)
                .is_err()
        );
    }
}
