use anyhow::{Context, Result, ensure};
use glam::{DVec2, DVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    pub origin: Vec2,
    pub scale: f32,
    pub axes: [Vec3; 3],
    pub center: Vec3,
    pub distance: Option<f32>,
}

impl Camera {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.origin.is_finite() && self.center.is_finite(),
            "invalid camera center or origin"
        );
        ensure!(
            self.scale.is_finite() && self.scale > 0.,
            "scale must be positive mm per pixel"
        );
        ensure!(
            self.distance.is_none_or(|d| d.is_finite() && d > 0.),
            "camera distance must be positive"
        );
        let [r, u, f] = self.axes;
        ensure!(
            self.axes.iter().all(|v| v.is_normalized())
                && r.dot(u).abs() < 1e-4
                && (r.cross(u) - f).length() < 1e-4,
            "expected right-handed orthonormal camera axes"
        );
        Ok(())
    }

    pub fn project(&self, p: Vec3) -> Option<Vec3> {
        let [r, u, f] = self.axes;
        let q = p - self.center;
        let z = f.dot(q);
        let magnification = match self.distance {
            Some(d) if d > 0. && z < d => d / (d - z),
            Some(_) => return None,
            None => 1.,
        };
        let pixel = self.origin + Vec2::new(r.dot(q), -u.dot(q)) * (magnification / self.scale);
        let hit = pixel.extend(z);
        hit.is_finite().then_some(hit)
    }

    pub fn fit(&mut self, pairs: &[(Vec3, Vec2)]) -> Result<f32> {
        self.validate()?;
        ensure!(pairs.len() >= 2, "camera fit needs at least two pairs");
        ensure!(
            pairs.iter().all(|(p, q)| p.is_finite() && q.is_finite()),
            "non-finite camera landmarks"
        );
        let points: Vec<_> = pairs
            .iter()
            .map(|(p, q)| (p.as_dvec3() - self.center.as_dvec3(), q.as_dvec2()))
            .collect();
        let axes = self.axes.map(|a| a.as_dvec3());
        let distance = self.distance.map(f64::from);
        let fit = if pairs.len() == 2 {
            align(&points, axes, distance, false)
                .context("cannot fit positive scale in the supplied view")?
        } else {
            ensure!(
                spans_plane(points.iter().map(|(p, _)| *p))
                    && spans_plane(points.iter().map(|(_, q)| q.extend(0.))),
                "orientation needs non-collinear landmarks in both spaces"
            );
            orient(&points, axes, distance).context("cannot fit camera to visible landmarks")?
        };
        let candidate = Self {
            origin: fit.origin.as_vec2(),
            scale: fit.scale as f32,
            axes: fit.axes.map(|a| a.as_vec3()),
            ..*self
        };
        candidate.validate()?;
        let mut sum = 0.;
        for &(p, q) in pairs {
            let hit = candidate.project(p).context("landmark behind camera")?;
            sum += hit.truncate().as_dvec2().distance_squared(q.as_dvec2());
        }
        let rms = (sum / pairs.len() as f64).sqrt() as f32;
        ensure!(rms.is_finite(), "camera fit overflow");
        *self = candidate;
        Ok(rms)
    }
}

fn spans_plane(mut points: impl Iterator<Item = DVec3> + Clone) -> bool {
    let base = points.next().unwrap();
    let mut offsets = points.map(|p| p - base);
    let axis = offsets
        .clone()
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap();
    offsets.any(|v| axis.cross(v).length_squared() > 1e-14 * axis.length_squared().powi(2))
}

struct Fit {
    axes: [DVec3; 3],
    origin: DVec2,
    scale: f64,
    cost: f64,
}

fn align(
    points: &[(DVec3, DVec2)],
    axes: [DVec3; 3],
    distance: Option<f64>,
    roll: bool,
) -> Option<Fit> {
    let [r, u, f] = axes;
    let raw = |p: DVec3| {
        let factor = distance.map_or(1., |d| d / (d - f.dot(p)));
        DVec2::new(r.dot(p), -u.dot(p)) * factor
    };
    let mut a = DVec2::ZERO;
    let mut b = DVec2::ZERO;
    for &(p, q) in points {
        if distance.is_some_and(|d| f.dot(p) >= d) {
            return None;
        }
        a += raw(p);
        b += q;
    }
    a /= points.len() as f64;
    b /= points.len() as f64;
    let mut variance = 0.;
    let mut cross = DVec2::ZERO;
    for &(p, q) in points {
        let x = raw(p) - a;
        let y = q - b;
        variance += x.length_squared();
        cross += DVec2::new(x.dot(y), x.perp_dot(y));
    }
    if !roll {
        cross.y = 0.;
    }
    let scale = variance / cross.length();
    if !(scale.is_finite() && scale > 0.) || (!roll && cross.x <= 0.) {
        return None;
    }
    let rot = cross.normalize();
    let origin = b - rot.rotate(a) / scale;
    let cost = points
        .iter()
        .map(|&(p, q)| (origin + rot.rotate(raw(p)) / scale).distance_squared(q))
        .sum::<f64>();
    let axes = [r * rot.x + u * rot.y, u * rot.x - r * rot.y, f];
    cost.is_finite().then_some(Fit {
        axes,
        origin,
        scale,
        cost,
    })
}

fn orient(points: &[(DVec3, DVec2)], seed: [DVec3; 3], distance: Option<f64>) -> Option<Fit> {
    let forward = seed[2];
    let fit = |f: DVec3| {
        let r = f.any_orthonormal_vector();
        align(points, [r, f.cross(r), f], distance, true)
    };
    let mut starts: Vec<_> = (0..96)
        .filter_map(|i| {
            let z = (i as f64 + 0.5) / 48. - 1.;
            let xy = DVec2::from_angle(i as f64 * 2.399963229728653) * (1. - z * z).sqrt();
            fit(xy.extend(z))
        })
        .collect();
    starts.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    starts.truncate(4);
    starts.extend(fit(forward.normalize()));
    for best in &mut starts {
        let mut step = 0.3;
        for _ in 0..128 {
            let [r, u, f] = best.axes;
            for i in 0..8 {
                let (y, x) = (i as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
                if let Some(candidate) = fit((f + (r * x + u * y) * step).normalize())
                    && candidate.cost < best.cost
                {
                    *best = candidate;
                }
            }
            if best.axes[2] == f {
                step *= 0.5;
            }
            if step < 1e-9 || best.cost < 1e-18 {
                break;
            }
        }
    }
    let min = starts.iter().map(|s| s.cost).reduce(f64::min)?;
    starts
        .into_iter()
        .filter(|s| s.cost <= min + points.len() as f64 * 1e-8)
        .max_by(|a, b| a.axes[2].dot(forward).total_cmp(&b.axes[2].dot(forward)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn sample() -> Camera {
        Camera {
            origin: Vec2::new(420., 316.),
            center: Vec3::new(15., -17., 23.),
            scale: 0.325,
            distance: None,
            axes: [Vec3::X, Vec3::Y, Vec3::Z],
        }
    }

    #[test]
    fn perspective_origin_depth_and_eye_plane() {
        let mut cam = sample();
        cam.scale = 0.5;
        cam.distance = Some(100.);
        let p = cam.project(cam.center + Vec3::new(8., 13., 50.)).unwrap();
        assert_eq!(p, Vec3::new(452., 264., 50.));
        assert!(cam.project(cam.center + 100. * Vec3::Z).is_none());
        assert!(cam.project(cam.center + 110. * Vec3::Z).is_none());
    }

    #[test]
    fn two_landmarks_keep_axes() {
        let cam = sample();
        let pairs = [Vec3::ZERO, Vec3::new(-20., 30., 10.)]
            .map(|p| (p, cam.project(p).unwrap().truncate()));
        let mut est = Camera {
            scale: 4.,
            origin: Vec2::ZERO,
            ..cam.clone()
        };
        assert!(est.fit(&pairs).unwrap() < 0.001);
        assert_eq!(est.axes, cam.axes);
        assert!((est.scale - cam.scale).abs() < 0.00001);
        assert!(est.origin.distance(cam.origin) < 0.001);
    }

    #[test]
    fn recovers_arbitrary_orientation() {
        for distance in [None, Some(210.)] {
            let mut cam = sample();
            cam.distance = distance;
            let mut est = Camera {
                origin: Vec2::ZERO,
                scale: 1.,
                ..cam.clone()
            };
            let rot = Quat::from_rotation_y(1.82)
                * Quat::from_rotation_z(-0.9)
                * Quat::from_rotation_x(0.31);
            cam.axes = cam.axes.map(|a| rot * a);
            let pairs = [
                Vec3::ZERO,
                Vec3::new(31., -4., 12.),
                Vec3::new(-26., 4., 9.),
                Vec3::new(6., -23., 41.),
                Vec3::new(17., 32., -31.),
            ]
            .map(|p| (p, cam.project(p).unwrap().truncate()));
            let rms = est.fit(&pairs).unwrap();
            assert!(rms < 0.001, "{rms}");
            for (a, b) in est.axes.iter().zip(cam.axes) {
                assert!(a.distance(b) < 0.0001);
            }
            assert_eq!(est.distance, distance);
            assert_eq!(est.center, cam.center);
        }
    }

    #[test]
    fn rejects_degenerate_inputs_without_mutation() {
        let mut cam = sample();
        let a = (Vec3::ZERO, Vec2::ZERO);
        let b = (Vec3::X, Vec2::X);
        assert!(cam.fit(&[a]).is_err());
        assert!(cam.fit(&[a, a]).is_err());
        assert!(cam.fit(&[a, b, (2. * Vec3::X, Vec2::Y)]).is_err());
        assert!(cam.fit(&[a, b, (Vec3::Y, 2. * Vec2::X)]).is_err());
        assert_eq!(cam.origin, sample().origin);
        cam.axes[2] = -Vec3::Z;
        assert!(cam.validate().is_err());
    }
}
