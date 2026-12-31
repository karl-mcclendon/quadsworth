use super::{Mesh, PanelUv};
use anyhow::{Result, ensure};
use glam::{DVec2, Vec2};
use serde_json::{Value, json};
use std::collections::HashMap;

fn area([a, b, c]: [Vec2; 3]) -> f64 {
    let [a, b, c] = [a, b, c].map(|q| q.as_dvec2());
    (b - a).perp_dot(c - a)
}

pub(super) fn apply(
    mesh: &Mesh,
    panels: &PanelUv,
    limit: f64,
    relax_boundary: bool,
) -> Result<(Vec<[Vec2; 3]>, Value)> {
    let n = mesh.p.len();
    ensure!(
        panels.seam_mm.len() == n,
        "missing seam information for panel relaxation"
    );
    let mut active = vec![false; n];
    let mut bad = Vec::new();
    let mut ratios = Vec::with_capacity(mesh.f.len());
    let threshold = limit * limit;
    for (i, &face) in mesh.f.iter().enumerate() {
        let [a, b, c] = face.map(|v| mesh.p[v as usize].as_dvec3());
        let world = (b - a).cross(c - a).length();
        let flat = area(panels.coords[i]);
        let ratio = flat.abs() / world;
        let risk = ratio.max(1. / ratio);
        ratios.push((flat, world, risk));
        if risk.is_finite() && risk > threshold {
            bad.push(i);
            for v in face {
                active[v as usize] = true;
            }
        }
    }
    let affected = active.clone();
    let mut start = vec![None; n];
    let mut edges = HashMap::new();
    let mut adjacent = Vec::new();
    for (i, face) in mesh.f.iter().enumerate() {
        let ids = face.map(|v| v as usize);
        if !ids.iter().any(|&v| affected[v]) {
            continue;
        }
        adjacent.push(i);
        let (flat, world, _) = ratios[i];
        for (j, &v) in ids.iter().enumerate() {
            let q = panels.coords[i][j];
            if panels.seam_mm[v] == 0.
                || *start[v].get_or_insert(q) != q
                || flat == 0.
                || world == 0.
            {
                active[v] = false;
            }
            let other = ids[(j + 1) % 3];
            *edges.entry((v.min(other), v.max(other))).or_insert(0usize) += 1;
        }
    }
    for ((i, j), count) in edges {
        if count != 2 && !(relax_boundary && count == 1) {
            active[i] = false;
            active[j] = false;
        }
    }
    let mut moves = vec![DVec2::ZERO; n];
    let margin = (1. + (threshold - 1.) * 0.995).min(threshold);
    for _ in 0..8 {
        let mut changed = false;
        for &i in &bad {
            let ids = mesh.f[i].map(|v| v as usize);
            let [a, b, c] = std::array::from_fn(|k| panels.coords[i][k].as_dvec2() + moves[ids[k]]);
            let (flat, world, _) = ratios[i];
            let current = (b - a).perp_dot(c - a);
            let target = flat.signum() * current.abs().clamp(world / margin, world * margin);
            let gradients = [(c - b).perp(), (a - c).perp(), (b - a).perp()];
            let weight = ids
                .iter()
                .zip(&gradients)
                .filter(|(v, _)| active[**v])
                .map(|(_, g)| g.length_squared())
                .sum::<f64>();
            if weight == 0. || current == target {
                continue;
            }
            for (&v, g) in ids.iter().zip(gradients) {
                if active[v] {
                    moves[v] = (moves[v] + g * ((target - current) / weight)).clamp_length_max(0.5);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut result = panels.coords.clone();
    let mut scale = 1.0_f64;
    let mut after = bad.len();
    for _ in 0..12 {
        let mut remaining = 0;
        let ok = adjacent.iter().all(|&i| {
            let ids = mesh.f[i].map(|v| v as usize);
            result[i] = std::array::from_fn(|k| {
                (panels.coords[i][k].as_dvec2() + scale * moves[ids[k]]).as_vec2()
            });
            let (flat, world, risk) = ratios[i];
            let next = area(result[i]);
            if next == flat {
                remaining += usize::from(risk.is_finite() && risk > threshold);
                return true;
            }
            let ratio = next.abs() / world;
            let new_risk = ratio.max(1. / ratio);
            remaining += usize::from(new_risk > threshold);
            next * flat > 0. && new_risk <= risk.max(threshold)
        });
        if ok {
            after = remaining;
            break;
        }
        scale *= 0.5;
        for &i in &adjacent {
            result[i] = panels.coords[i];
        }
    }
    let mut moved = vec![0f32; n];
    for &i in &adjacent {
        for (j, &v) in mesh.f[i].iter().enumerate() {
            moved[v as usize] = result[i][j].distance(panels.coords[i][j]);
        }
    }
    let report = json!({"density_limit":limit,"relax_boundary":relax_boundary,"outliers_before":bad.len(),"outliers_after":after,
        "moved_vertices":moved.iter().filter(|&&d|d>0.).count(),
        "max_move_mm":moved.into_iter().fold(0.,f32::max)});
    Ok((result, report))
}

#[cfg(test)]
mod tests {
    use super::super::{Mapping, Mode, map};
    use super::*;
    use glam::Vec3;

    #[test]
    fn open_chart_corner_can_relax_without_moving_sewn_vertices() {
        let mesh = Mesh {
            p: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            f: vec![[0, 1, 2]],
            colors: vec![Vec3::ONE; 3],
            ..Default::default()
        };
        let panel = PanelUv {
            coords: vec![[Vec2::ZERO, Vec2::X, Vec2::Y * 1.4]],
            seam_mm: vec![0., 0., 1.],
            panels: 1,
        };
        let (kept, report) = apply(&mesh, &panel, 1.1, false).unwrap();
        assert_eq!(kept, panel.coords);
        assert_eq!(report["outliers_after"], 1);
        let (uv, report) = apply(&mesh, &panel, 1.1, true).unwrap();
        assert_eq!(&uv[0][..2], &panel.coords[0][..2]);
        assert_eq!(report["outliers_after"], 0);
        assert_eq!(report["moved_vertices"], 1);
        let mut panel = panel;
        panel.coords[0][2] = Vec2::Y * 4.1;
        let spec: Mapping = serde_json::from_str(r#"{"mode":"panel"}"#).unwrap();
        let out = map(&mesh, &spec, Some(&panel), Vec2::ONE).unwrap();
        let adjustment = &out.report["relaxation"];
        assert_eq!(adjustment["relax_boundary"], true);
        assert_eq!(adjustment["outliers_after"], 0);
        assert_eq!(adjustment["moved_vertices"], 1);
        assert_eq!(out.uv[..2], panel.coords[0][..2]);
    }
    #[test]
    fn sparse_adjustment_is_local_and_keeps_seams_fixed() {
        let mut m = Mesh {
            p: vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::new(1., 1., 0.),
                Vec3::Y,
                Vec3::new(0.5, 0.11, 0.),
            ],
            f: vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
            colors: vec![Vec3::ONE; 5],
            ..Default::default()
        };
        let mut panel = PanelUv {
            coords: m
                .f
                .iter()
                .map(|f| {
                    f.map(|v| {
                        if v == 4 {
                            Vec2::splat(0.5)
                        } else {
                            m.p[v as usize].truncate()
                        }
                    })
                })
                .collect(),
            seam_mm: vec![f32::INFINITY; 5],
            panels: 1,
        };
        let mapping = Mapping {
            mode: Mode::Panel,
            relax_boundary: Some(false),
            density_limit: Some(1.9),
            ..Default::default()
        };
        for _ in 0..2 {
            let out = map(&m, &mapping, Some(&panel), Vec2::ONE).unwrap();
            let report = &out.report["relaxation"];
            assert_eq!(report["outliers_before"], 1);
            assert_eq!(report["outliers_after"], 0);
            assert_eq!(report["moved_vertices"], 1);
            assert!(report["max_move_mm"].as_f64().unwrap() < 0.11);
            assert_eq!(out.mesh.f, m.f);
            assert_eq!(out.mesh.p, m.p);
            assert_eq!(out.report["unexpected_seams"], 0);
            assert_eq!(out.report["singular_triangles"], 0);
            assert_eq!(
                out.uv[0..4],
                m.p[0..4].iter().map(|p| p.truncate()).collect::<Vec<_>>()
            );
            assert!(out.uv[4].y < 0.4);
            assert!(panel.coords.iter().all(|f| f.contains(&Vec2::splat(0.5))));
            for f in &mut m.f {
                f.swap(0, 1)
            }
            for f in &mut panel.coords {
                f.swap(0, 1)
            }
        }
        panel.seam_mm[4] = 0.;
        let frozen = map(&m, &mapping, Some(&panel), Vec2::ONE).unwrap();
        assert_eq!(frozen.report["relaxation"]["outliers_after"], 1);
        assert_eq!(frozen.report["relaxation"]["moved_vertices"], 0);
        assert!(
            map(
                &m,
                &Mapping {
                    density_limit: Some(0.9),
                    ..mapping
                },
                Some(&panel),
                Vec2::ONE
            )
            .is_err()
        );
        assert!(
            map(
                &m,
                &Mapping {
                    mode: Mode::Box,
                    ..mapping
                },
                None,
                Vec2::ONE
            )
            .is_err()
        );
    }
}
