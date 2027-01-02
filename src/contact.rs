use anyhow::{Result, ensure};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(schemars::JsonSchema, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Contacts {
    pub colliders: Vec<Capsule>,
    pub friction: f64,
    pub self_distance: f64,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capsule {
    #[schemars(with = "[f64; 3]")]
    pub a: DVec3,
    #[schemars(with = "Option<[f64; 3]>")]
    pub b: Option<DVec3>,
    pub radius: f64,
    #[serde(default)]
    #[schemars(with = "[f64; 3]")]
    pub motion: DVec3,
}

impl Capsule {
    fn offset(&self, p: DVec3, phase: f64) -> DVec3 {
        let d = p - (self.a + phase * self.motion);
        let line = self.b.unwrap_or(self.a) - self.a;
        let len2 = line.length_squared();
        if len2 > 0. {
            d - line * (d.dot(line) / len2).clamp(0., 1.)
        } else {
            d
        }
    }

    fn fallback_normal(&self, previous: DVec3, phase: f64) -> DVec3 {
        let axis = self.b.unwrap_or(self.a) - self.a;
        let old = self.offset(previous, phase);
        if let Some(unit) = axis.try_normalize() {
            old.reject_from_normalized(unit)
                .normalize_or(unit.any_orthonormal_vector())
        } else {
            old.normalize_or(DVec3::Y)
        }
    }
}

type Exclusions = BTreeSet<(usize, usize)>;

impl Contacts {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.friction.is_finite()
                && self.friction >= 0.
                && self.self_distance.is_finite()
                && self.self_distance >= 0.,
            "friction and self_distance must be finite and nonnegative"
        );
        for (i, c) in self.colliders.iter().enumerate() {
            let b = c.b.unwrap_or(c.a);
            ensure!(
                c.a.is_finite()
                    && b.is_finite()
                    && (b - c.a).length_squared().is_finite()
                    && (c.a + c.motion).is_finite()
                    && (b + c.motion).is_finite()
                    && c.radius.is_finite()
                    && c.radius > 0.,
                "invalid endpoints, motion or radius of collider {i}"
            );
        }
        Ok(())
    }

    fn pairs(&self, x: &[DVec3], radii: &[f64], excluded: &Exclusions) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        if self.self_distance == 0. || x.len() < 2 {
            return pairs;
        }
        let lo = x.iter().copied().fold(x[0], DVec3::min);
        let hi = x.iter().copied().fold(x[0], DVec3::max);
        let axis = (hi - lo).max_position();
        let mut order: Vec<_> = x
            .iter()
            .enumerate()
            .map(|(i, p)| (p[axis] - radii[i], i))
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (k, &(_, i)) in order.iter().enumerate() {
            let end = x[i][axis] + radii[i] + self.self_distance;
            for &(start, j) in &order[k + 1..] {
                if start >= end {
                    break;
                }
                let gap = self.self_distance + radii[i] + radii[j];
                let pair = (i.min(j), i.max(j));
                if x[i].distance_squared(x[j]) < gap * gap && !excluded.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
        pairs
    }

    fn correction(
        &self,
        delta: DVec3,
        gap: f64,
        travel: DVec3,
        fallback: impl FnOnce() -> DVec3,
    ) -> DVec3 {
        if delta.length_squared() >= gap * gap {
            return DVec3::ZERO;
        }
        let normal = delta.try_normalize().unwrap_or_else(fallback);
        let depth = gap - delta.length();
        let tangent = travel.reject_from_normalized(normal);
        depth * normal - tangent.clamp_length_max(self.friction * depth)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn project(
        &self,
        x: &mut [DVec3],
        previous: &[DVec3],
        inverse_mass: &[f64],
        radii: &[f64],
        excluded: &Exclusions,
        phase: f64,
        prev_phase: f64,
    ) {
        for c in &self.colliders {
            let motion = (phase - prev_phase) * c.motion;
            for (i, p) in x.iter_mut().enumerate() {
                if inverse_mass[i] > 0. {
                    *p += self.correction(
                        c.offset(*p, phase),
                        c.radius + radii[i],
                        *p - previous[i] - motion,
                        || c.fallback_normal(previous[i], prev_phase),
                    );
                }
            }
        }
        for (i, j) in self.pairs(x, radii, excluded) {
            let sum = inverse_mass[i] + inverse_mass[j];
            if sum > 0. {
                let delta = x[i] - x[j];
                let old = previous[i] - previous[j];
                let correction = self.correction(
                    delta,
                    self.self_distance + radii[i] + radii[j],
                    delta - old,
                    || old.normalize_or(DVec3::X),
                );
                x[i] += correction * (inverse_mass[i] / sum);
                x[j] -= correction * (inverse_mass[j] / sum);
            }
        }
    }

    pub fn worst_contact(
        &self,
        x: &[DVec3],
        radii: &[f64],
        excluded: &Exclusions,
        phase: f64,
    ) -> Option<(usize, Option<usize>, Option<usize>, f64)> {
        let mut worst = None;
        let mut depth = 0.;
        for (j, c) in self.colliders.iter().enumerate() {
            for (i, &p) in x.iter().enumerate() {
                let d = c.radius + radii[i] - c.offset(p, phase).length();
                if d > depth {
                    depth = d;
                    worst = Some((i, Some(j), None, d));
                }
            }
        }
        for (i, j) in self.pairs(x, radii, excluded) {
            let d = self.self_distance + radii[i] + radii[j] - x[i].distance(x[j]);
            if d > depth {
                depth = d;
                worst = Some((i, None, Some(j), d));
            }
        }
        worst
    }
    #[cfg(test)]
    pub fn penetration(
        &self,
        x: &[DVec3],
        radii: &[f64],
        excluded: &Exclusions,
        phase: f64,
    ) -> f64 {
        self.worst_contact(x, radii, excluded, phase)
            .map_or(0., |v| v.3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translating_capsule_and_friction() {
        let c: Contacts = serde_json::from_str(
            r#"{"colliders":[{"a":[-4,0,0],"b":[4,0,0],"radius":2,"motion":[4,0,0]}],"friction":0.5}"#
        ).unwrap();
        c.validate().unwrap();
        let mut x = [DVec3::Y, 2.9 * DVec3::Y, DVec3::X * 7., DVec3::ZERO];
        let old = x;
        let pins = [1., 0., 1., 1.];
        let radii = [1.; 4];
        let skip = Exclusions::new();
        c.project(&mut x, &old, &pins, &radii, &skip, 0.5, 0.);
        assert_eq!(x[0], DVec3::new(1., 3., 0.));
        assert_eq!(x[1], old[1]);
        assert_eq!(x[2], 9. * DVec3::X);
        assert!((x[3].reject_from_normalized(DVec3::X).length() - 3.).abs() < 1e-9);
        assert!((c.penetration(&x, &radii, &skip, 0.5) - 0.1).abs() < 1e-9);
    }

    #[test]
    fn sphere_and_coincident_point() {
        let c: Contacts =
            serde_json::from_str(r#"{"colliders":[{"a":[0,0,0],"radius":3}]}"#).unwrap();
        let mut x = [DVec3::ZERO];
        c.project(
            &mut x,
            &[DVec3::NEG_Z],
            &[1.],
            &[1.],
            &Exclusions::new(),
            1.,
            1.,
        );
        assert_eq!(x[0], 4. * DVec3::NEG_Z);
    }

    #[test]
    fn self_contact_respects_radii_masses_and_exclusions() {
        let c = Contacts {
            self_distance: 1.,
            ..Default::default()
        };
        let mut x = [DVec3::X, DVec3::ZERO, -10. * DVec3::X, -10. * DVec3::X];
        let old = x;
        let radii = [2., 0., 0., 0.];
        let skip = Exclusions::from([(2, 3)]);
        assert_eq!(c.penetration(&x, &radii, &skip, 1.), 2.);
        c.project(&mut x, &old, &[1., 3., 1., 1.], &radii, &skip, 1., 1.);
        assert_eq!(x[0], 1.5 * DVec3::X);
        assert_eq!(x[1], -1.5 * DVec3::X);
        assert_eq!(x[2..], old[2..]);
        assert_eq!(c.penetration(&x, &radii, &skip, 1.), 0.);
        assert_eq!(c.penetration(&x, &radii, &Exclusions::new(), 1.), 1.);
        assert_eq!(
            Contacts::default().penetration(&x, &radii, &Exclusions::new(), 1.),
            0.
        );
    }
}
