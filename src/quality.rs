use crate::{mesh::Mesh, probe, regression::Rule, scene::Objects};
use anyhow::{Context, Result, ensure};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    pub name: String,
    object: String,
    #[schemars(with = "[f64;3]")]
    center_mm: DVec3,
    #[schemars(with = "[f64;3]")]
    axis: DVec3,
    radius_mm: f64,
}

fn surrounds(m: &Mesh, center: DVec3, axis: DVec3) -> bool {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    let angle: Vec<_> =
        m.p.iter()
            .map(|p| {
                let q = p.as_dvec3() - center;
                q.dot(v).atan2(q.dot(u)) / std::f64::consts::TAU
            })
            .collect();
    let mut edges = vec![Vec::new(); angle.len()];
    for &[a, b, c] in &m.f {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            edges[i as usize].push(j as usize);
            edges[j as usize].push(i as usize);
        }
    }
    let mut turns = vec![None; angle.len()];
    let mut stack = Vec::new();
    for root in 0..angle.len() {
        if turns[root].is_some() {
            continue;
        }
        turns[root] = Some(0_i64);
        stack.push(root);
        while let Some(i) = stack.pop() {
            for &j in &edges[i] {
                let next = turns[i].unwrap() + (angle[i] - angle[j]).round() as i64;
                if let Some(known) = turns[j] {
                    if known != next {
                        return true;
                    }
                } else {
                    turns[j] = Some(next);
                    stack.push(j);
                }
            }
        }
    }
    false
}

impl Opening {
    pub fn evaluate(&self, parts: &Objects) -> Result<Value> {
        ensure!(
            !self.name.is_empty()
                && self.radius_mm.is_finite()
                && self.radius_mm > 0.
                && self.center_mm.is_finite(),
            "invalid opening"
        );
        let (name, m) = parts
            .get_key_value(&self.object)
            .with_context(|| format!("unknown opening object {}", self.object))?;
        let axis = self.axis.try_normalize().context("invalid opening axis")?;
        let center = self.center_mm;
        let hit = probe::hits(
            std::iter::once((name, m)),
            &[center.as_vec3()],
            axis.as_vec3(),
        )?[0];
        let radial = |p: DVec3| (p - center) - axis * (p - center).dot(axis);
        let mut nearest = if let Some((d, _)) = hit {
            center + axis * d as f64
        } else {
            m.p[0].as_dvec3()
        };
        let mut gap = if hit.is_some() {
            0.
        } else {
            radial(nearest).length()
        };
        if hit.is_none() {
            for &[a, b, c] in &m.f {
                for (i, j) in [(a, b), (b, c), (c, a)] {
                    let p = m.p[i as usize].as_dvec3();
                    let q = m.p[j as usize].as_dvec3();
                    let edge = radial(q) - radial(p);
                    let d = edge.length_squared();
                    let t = if d > 0. {
                        (-radial(p).dot(edge) / d).clamp(0., 1.)
                    } else {
                        0.
                    };
                    let point = p.lerp(q, t);
                    let distance = radial(point).length();
                    if distance < gap {
                        nearest = point;
                        gap = distance;
                    }
                }
            }
        }
        let wraps = gap > 0. && surrounds(m, center, axis);
        Ok(
            json!({"object":name,"required_radius_mm":self.radius_mm,"clear_radius_mm":gap,
            "nearest_mm":nearest,"wraps_axis":wraps,"passed":gap>=self.radius_mm && wraps}),
        )
    }
}

pub fn limits(local: &[Rule], suite: &[Rule], prior: &Value) -> Vec<Rule> {
    let mut result = local.to_vec();
    let Some(area) = prior["coverage"]["surface_px"].as_f64() else {
        return result;
    };
    for (metric, delta, loss) in [
        ("coverage.surface_px", area * 0.15, true),
        ("highlights.saturated_px", (area * 0.002).max(4.), false),
        ("shadow.ridge_with_risk_px", (area * 0.01).max(8.), false),
        ("motion.compensated_rms", 0.005, false),
    ] {
        let rule = local
            .iter()
            .chain(suite)
            .find(|r| r.metric == metric)
            .cloned();
        let mut r = rule.unwrap_or_else(|| Rule {
            metric: metric.into(),
            min: None,
            max: None,
            max_increase: None,
            max_decrease: None,
        });
        if loss {
            r.max_decrease.get_or_insert(delta);
        } else {
            r.max_increase.get_or_insert(delta);
        }
        if let Some(existing) = result.iter_mut().find(|r| r.metric == metric) {
            *existing = r;
        } else {
            result.push(r);
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::Loft;
    use glam::Vec3;

    #[test]
    fn verifies_bore_radius_and_surrounding_walls() {
        let mut sleeve = Loft {
            name: "hub".into(),
            color: Vec3::ONE,
            rows: [-4., 4.]
                .map(|y| {
                    (0..32)
                        .map(|i| {
                            let (s, c) = (std::f32::consts::TAU * i as f32 / 32.).sin_cos();
                            Vec3::new(10. * s, y, 10. * c)
                        })
                        .collect()
                })
                .to_vec(),
            steps: 1,
            around: 1,
            closed: true,
            caps: false,
            flip: false,
        };
        let mut opening = Opening {
            name: "bore".into(),
            object: "hub".into(),
            axis: DVec3::Y,
            center_mm: DVec3::ZERO,
            radius_mm: 9.,
        };
        let parts = Objects::from([(sleeve.name.clone(), sleeve.build().unwrap())]);
        assert_eq!(opening.evaluate(&parts).unwrap()["passed"], true);
        let mut tilted = parts.clone();
        for p in &mut tilted.get_mut("hub").unwrap().p {
            p.y += p.x * 2.;
        }
        assert_eq!(opening.evaluate(&tilted).unwrap()["passed"], true);
        tilted.get_mut("hub").unwrap().f.truncate(60);
        assert_eq!(opening.evaluate(&tilted).unwrap()["passed"], false);
        opening.radius_mm = 10.;
        assert_eq!(opening.evaluate(&parts).unwrap()["passed"], false);
        opening.radius_mm = 9.;
        opening.center_mm = DVec3::X * 50.;
        assert_eq!(opening.evaluate(&parts).unwrap()["passed"], false);
        opening.center_mm = DVec3::ZERO;
        sleeve.caps = true;
        let parts = Objects::from([(sleeve.name.clone(), sleeve.build().unwrap())]);
        let result = opening.evaluate(&parts).unwrap();
        assert_eq!(result["passed"], false);
        assert_eq!(result["clear_radius_mm"], 0.);
    }

    #[test]
    fn limits_scale_with_visible_area_and_keep_explicit_thresholds() {
        let prior = json!({"coverage":{"surface_px":20000}});
        let custom: Rule =
            serde_json::from_value(json!({"metric":"motion.compensated_rms","max_increase":0.001}))
                .unwrap();
        let rules = limits(&[], &[custom], &prior);
        assert_eq!(rules.len(), 4);
        let find = |name: &str| rules.iter().find(|r| r.metric == name).unwrap();
        assert_eq!(find("coverage.surface_px").max_decrease, Some(3000.));
        assert_eq!(find("motion.compensated_rms").max_increase, Some(0.001));
        assert_eq!(find("shadow.ridge_with_risk_px").max_increase, Some(200.));
    }
}
