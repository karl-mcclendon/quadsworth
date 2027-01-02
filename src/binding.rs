use crate::{
    mesh::{Deformation, Mesh},
    scene,
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::{DMat3, DQuat, DVec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub objects: Vec<String>,
    #[serde(default)]
    pub nodes: Vec<usize>,
    pub radius: Option<f64>,
    pub rigid: Option<usize>,
}

fn principal(mut a: [[f64; 4]; 4]) -> DQuat {
    let mut v: [[f64; 4]; 4] =
        std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1. } else { 0. }));
    let tol = a.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs())) * 4. * f64::EPSILON;
    for _ in 0..10 {
        let mut converged = true;
        for (p, q) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
            let off = a[p][q];
            if off.abs() <= tol {
                continue;
            }
            converged = false;
            let tau = (a[q][q] - a[p][p]) / (2. * off);
            let t = tau.signum() / (tau.abs() + (1. + tau * tau).sqrt());
            let c = (1. + t * t).sqrt().recip();
            let s = c * t;
            let rotate = |row: &mut [f64; 4]| {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            };
            for row in &mut v {
                rotate(row);
            }
            a[p][p] -= off * t;
            a[q][q] += off * t;
            a[p][q] = 0.;
            a[q][p] = 0.;
            for k in 0..4 {
                if k != p && k != q {
                    rotate(&mut a[k]);
                    a[p][k] = a[k][p];
                    a[q][k] = a[k][q];
                }
            }
        }
        if converged {
            break;
        }
    }
    let best = (1..4).fold(0, |i, j| if a[i][i] < a[j][j] { j } else { i });
    DQuat::from_xyzw(v[1][best], v[2][best], v[3][best], v[0][best]).normalize()
}

pub fn fit(rest: &[DVec3], x: &[DVec3], indices: &[usize], masses: &[f64]) -> (DQuat, DVec3) {
    let mut weight = 0.;
    let (mut before, mut after) = (DVec3::ZERO, DVec3::ZERO);
    for &i in indices {
        weight += masses[i];
        before += rest[i] * masses[i];
        after += x[i] * masses[i];
    }
    before /= weight;
    after /= weight;
    let mut covariance = DMat3::ZERO;
    for &i in indices {
        let p = (rest[i] - before) * masses[i];
        let q = x[i] - after;
        covariance += DMat3::from_cols(q * p.x, q * p.y, q * p.z);
    }
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = covariance.to_cols_array_2d();
    let rotation = principal([
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, yy - xx - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, zz - xx - yy],
    ]);
    (rotation, after - rotation * before)
}

fn rigid_move(mesh: &mut Mesh, rotation: DQuat, translation: DVec3) -> Result<Deformation> {
    let transform = |p: glam::Vec3| (rotation * p.as_dvec3() + translation).as_vec3();
    let mut stats = Deformation::default();
    let points: Vec<_> = mesh
        .p
        .iter()
        .map(|&p| {
            let next = transform(p);
            if p != next {
                stats.changed_vertices += 1;
                stats.max_move_mm = stats.max_move_mm.max(p.distance(next));
            }
            next
        })
        .collect();
    ensure!(
        points.iter().all(|p| p.is_finite()) && stats.max_move_mm.is_finite(),
        "non-finite rigid motion"
    );
    for face in &mesh.f {
        let [a, b, c] = face.map(|i| mesh.p[i as usize].as_dvec3());
        let [d, e, f] = face.map(|i| points[i as usize].as_dvec3());
        let normal = rotation * (b - a).cross(c - a);
        ensure!(
            normal.length_squared() == 0.
                || normal.dot((e - d).cross(f - d)) > normal.length_squared() * 1e-6,
            "rigid transfer loses triangle precision near {a}"
        );
    }
    mesh.sphere = mesh.sphere.map(|(p, r)| (transform(p), r));
    mesh.p = points;
    Ok(stats)
}

fn displacement(p: DVec3, samples: &[(DVec3, DVec3)], radius2: f64) -> Option<DVec3> {
    let mut sum = 0.;
    let mut delta = DVec3::ZERO;
    for &(center, offset) in samples {
        let d = p.distance_squared(center);
        if d < radius2 {
            let u = 1. - d / radius2;
            let w = u * u * u;
            sum += w;
            delta += w * offset;
        }
    }
    if sum == 0. {
        return None;
    }
    let fade = (4. * sum).min(1.);
    Some(delta * (fade * fade * (3. - 2. * fade) / sum))
}

pub fn transfer(
    bindings: &[Binding],
    parts: &mut Objects,
    rest: &[DVec3],
    x: &[DVec3],
    clusters: &[Vec<usize>],
    masses: &[f64],
) -> Result<Deformation> {
    ensure!(
        rest.len() == x.len()
            && rest.len() == masses.len()
            && rest.iter().chain(x).all(|p| p.is_finite())
            && masses.iter().all(|m| m.is_finite() && *m > 0.),
        "invalid transfer data"
    );
    let mut claimed = BTreeSet::new();
    let mut total = Deformation::default();
    for (index, binding) in bindings.iter().enumerate() {
        let selection = scene::selection(parts, &binding.objects)?;
        let names: Vec<_> = selection.into_iter().map(str::to_owned).collect();
        for name in &names {
            ensure!(
                claimed.insert(name.clone()),
                "binding {index} repeats object {name}"
            );
        }
        let mut supported = 0;
        let mut samples = Vec::new();
        let mut radius2 = 0.;
        let transform = if let Some(id) = binding.rigid {
            ensure!(
                binding.nodes.is_empty() && binding.radius.is_none(),
                "binding {index} rigid transform cannot use nodes or radius"
            );
            let nodes = clusters
                .get(id)
                .with_context(|| format!("binding {index} unknown rigid cluster {id}"))?;
            ensure!(
                nodes.len() >= 3 && nodes.iter().all(|&i| i < rest.len()),
                "invalid rigid cluster {id}"
            );
            Some(fit(rest, x, nodes, masses))
        } else {
            let radius = binding
                .radius
                .with_context(|| format!("binding {index} needs a radius in mm"))?;
            radius2 = radius * radius;
            ensure!(
                radius > 0. && radius2 > 0. && radius2.is_finite(),
                "binding {index} invalid radius"
            );
            let nodes: BTreeSet<_> = binding.nodes.iter().copied().collect();
            ensure!(
                nodes.len() == binding.nodes.len() && nodes.last().is_none_or(|&i| i < rest.len()),
                "binding {index} duplicate or unknown node"
            );
            samples.extend(
                (0..rest.len())
                    .filter(|i| nodes.is_empty() || nodes.contains(i))
                    .map(|i| (rest[i], x[i] - rest[i])),
            );
            None
        };
        for name in names {
            let mesh = parts.get_mut(&name).unwrap();
            let change = if let Some((rotation, translation)) = transform {
                supported += mesh.p.len();
                rigid_move(mesh, rotation, translation)
            } else {
                let [lo, hi] = mesh.bounds().map(|p| p.as_dvec3());
                let nearby: Vec<_> = samples
                    .iter()
                    .copied()
                    .filter(|(p, _)| p.distance_squared(p.clamp(lo, hi)) < radius2)
                    .collect();
                if nearby.is_empty() {
                    continue;
                }
                let points = mesh
                    .p
                    .iter()
                    .map(|&p| {
                        let point = p.as_dvec3();
                        match displacement(point, &nearby, radius2) {
                            Some(delta) => {
                                supported += 1;
                                (point + delta).as_vec3()
                            }
                            None => p,
                        }
                    })
                    .collect();
                mesh.deform(points)
            }
            .with_context(|| format!("binding {index} on {name}"))?;
            total.changed_vertices += change.changed_vertices;
            total.max_move_mm = total.max_move_mm.max(change.max_move_mm);
        }
        ensure!(
            supported > 0,
            "binding {index} supports no vertices, check the radius and node positions"
        );
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn sample() -> Objects {
        let triangle = Mesh {
            p: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            f: vec![[0, 1, 2]],
            ..Mesh::default()
        };
        Objects::from([("piece".into(), triangle)])
    }

    #[test]
    fn planar_fit_handles_half_turn_and_oblique_rotation() {
        let rest = [
            DVec3::new(120., 900., 320.),
            DVec3::new(111., 930., 320.),
            DVec3::new(140., 920., 320.),
        ];
        for angle in [std::f64::consts::PI, 1.7, -0.4] {
            let rot = DQuat::from_axis_angle(DVec3::new(1., 2., 3.).normalize(), angle);
            let delta = DVec3::new(20., 50., -40.);
            let target = rest.map(|p| rot * p + delta);
            let (r, t) = fit(&rest, &target, &[0, 1, 2], &[2., 1., 4.]);
            assert!((r * DVec3::Z).distance(rot * DVec3::Z) < 1e-11);
            assert!(t.distance(delta) < 1e-9);
        }
    }

    #[test]
    fn light_outlier_does_not_pull_heavy_cluster() {
        let rest = [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z];
        let mut target = rest;
        target[3] += DVec3::Y * 20.;
        let (r, t) = fit(&rest, &target, &[0, 1, 2, 3], &[1., 1., 1., 1e-10]);
        assert!((r * DVec3::Z).distance(DVec3::Z) < 1e-7);
        assert!(t.length() < 1e-7);
    }

    #[test]
    fn rigid_half_turn_preserves_distances_and_deduplicates_selectors() -> Result<()> {
        let mut scene = sample();
        let bindings: Vec<Binding> =
            serde_json::from_str(r#"[{"objects":["piece","pi*"],"rigid":0}]"#)?;
        let rest = [DVec3::ZERO, DVec3::X, DVec3::Y];
        let target = [DVec3::ZERO, DVec3::X, -DVec3::Y];
        transfer(
            &bindings,
            &mut scene,
            &rest,
            &target,
            &[vec![0, 1, 2]],
            &[1.; 3],
        )?;
        assert_eq!(scene["piece"].p, [Vec3::ZERO, Vec3::X, -Vec3::Y]);
        Ok(())
    }

    #[test]
    fn displacement_blends_and_fades_outside_support() {
        let samples = [(-DVec3::X, DVec3::Y), (DVec3::X, DVec3::Z)];
        assert_eq!(
            displacement(DVec3::ZERO, &samples, 4.),
            Some((DVec3::Y + DVec3::Z) * 0.5)
        );
        assert!(
            displacement(DVec3::X * 2.99, &samples, 4.)
                .unwrap()
                .length()
                < 1e-7
        );
        assert_eq!(displacement(DVec3::X * 3., &samples, 4.), None);
    }

    #[test]
    fn soft_binding_respects_node_filter() -> Result<()> {
        let mut scene = sample();
        let bindings: Vec<Binding> =
            serde_json::from_str(r#"[{"objects":["piece"],"nodes":[0],"radius":0.75}]"#)?;
        let rest = [DVec3::ZERO, DVec3::X];
        let target = [DVec3::Z, DVec3::X + DVec3::Z];
        let stats = transfer(&bindings, &mut scene, &rest, &target, &[], &[1.; 2])?;
        assert_eq!(stats.changed_vertices, 1);
        assert_eq!(scene["piece"].p, [Vec3::Z, Vec3::X, Vec3::Y]);
        Ok(())
    }

    #[test]
    fn invalid_bindings_are_rejected() -> Result<()> {
        for json in [
            r#"[{"objects":["piece"],"radius":0}]"#,
            r#"[{"objects":["piece"],"nodes":[3],"radius":4}]"#,
            r#"[{"objects":["piece"],"nodes":[0,0],"radius":4}]"#,
            r#"[{"objects":["piece"],"rigid":0}]"#,
            r#"[{"objects":["piece"],"radius":4,"rigid":0}]"#,
            r#"[{"objects":["absent*"],"radius":4}]"#,
            r#"[{"objects":["piece"],"radius":4},{"objects":["*"],"radius":4}]"#,
            r#"[{"objects":["piece"],"radius":0.1}]"#,
        ] {
            let bindings: Vec<Binding> = serde_json::from_str(json)?;
            let rest = [DVec3::Z];
            assert!(
                transfer(&bindings, &mut sample(), &rest, &rest, &[], &[1.]).is_err(),
                "{json}"
            );
        }
        Ok(())
    }
}
