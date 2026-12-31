use crate::{
    collider::{self, Environment},
    material::Wear,
    mesh::Mesh,
    settle::pattern::PanelUv,
};
use anyhow::Result;
use glam::{DVec3, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::HashMap;

fn folds(mesh: &Mesh) -> Vec<Vec2> {
    let mut response = vec![Vec2::ZERO; mesh.p.len()];
    let mut edges = HashMap::new();
    for &tri in &mesh.f {
        let [a, b, c] = tri.map(|v| mesh.p[v as usize]);
        let Some(n) = (b - a).cross(c - a).try_normalize() else {
            continue;
        };
        for j in 0..3 {
            let i = tri[j] as usize;
            let k = tri[(j + 1) % 3] as usize;
            if let Some(previous) = edges.remove(&(k, i)) {
                let dir = (mesh.p[k] - mesh.p[i]).normalize_or_zero();
                let angle =
                    n.cross(previous).dot(dir).atan2(n.dot(previous)) * std::f32::consts::FRAC_2_PI;
                let pair = Vec2::new(angle, -angle).clamp(Vec2::ZERO, Vec2::ONE);
                response[i] = response[i].max(pair);
                response[k] = response[k].max(pair);
            } else {
                edges.insert((i, k), n);
            }
        }
    }
    response
}

fn hemisphere(count: usize) -> Vec<DVec3> {
    let golden = std::f64::consts::PI * (3. - 5_f64.sqrt());
    (0..count)
        .map(|i| {
            let t = (i as f64 + 0.5) / count as f64;
            let (y, x) = (golden * i as f64).sin_cos();
            DVec3::new(t.sqrt() * x, t.sqrt() * y, (1. - t).sqrt())
        })
        .collect()
}

pub(crate) fn tint(
    name: &str,
    mesh: &Mesh,
    w: Wear,
    scale: f32,
    panel: Option<&PanelUv>,
    env: Option<&Environment>,
) -> Result<(Mesh, Value)> {
    let normals = mesh.normals();
    let mut weights = vec![Vec3::ZERO; mesh.p.len()];
    for (face, tri) in mesh.f.iter().enumerate() {
        for j in 0..3 {
            let a = tri[j] as usize;
            let b = tri[(j + 1) % 3] as usize;
            let d = mesh.p[b] - mesh.p[a];
            let length = d.length();
            if length < 1e-6 {
                continue;
            }
            let strain = panel.map_or(0., |p| {
                let f = p.coords[face];
                (length / f[j].distance(f[(j + 1) % 3]).max(1e-6) - 1.).clamp(0., 1.)
            });
            for (i, dir) in [(a, -d), (b, d)] {
                let curvature = 2. * dir.dot(normals[i]) * w.range_mm / (length * length);
                weights[i] += Vec3::new(curvature.clamp(-1., 1.), strain, 1.);
            }
        }
    }
    let creases = (w.crease_weight > 0.).then(|| folds(mesh));
    let ao = if w.ao > 0. {
        collider::obscurance(
            name,
            mesh,
            &normals,
            &hemisphere(w.ao_samples),
            w.ao_radius_mm as f64,
            w.ao_self,
            env.filter(|_| w.ao_against),
        )?
    } else {
        Vec::new()
    };
    let rays = if ao.is_empty() {
        0
    } else {
        normals.iter().filter(|n| **n != Vec3::ZERO).count() * w.ao_samples
    };
    let mut out = mesh.clone();
    let fade = |d: f32| {
        let t = (1. - d / w.range_mm).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let (mut contact_count, mut abrasion_count) = (0, 0);
    let (mut contact_sum, mut abrasion_sum, mut soil_sum) = (0f64, 0f64, 0f64);
    for (i, c) in out.colors.iter_mut().enumerate() {
        let v = weights[i] / weights[i].z.max(1.);
        let seam = panel.map_or(0., |p| fade(p.seam_mm[i]));
        let proximity = env
            .and_then(|e| {
                let p = mesh.p[i].as_dvec3();
                e.nearest_except(p, Some(name)).map(|(_, q)| p.distance(q))
            })
            .map_or(0., |d| fade(d as f32));
        let mut bend = Vec2::new(v.x, -v.x).max(Vec2::ZERO);
        if let Some(sharp) = &creases {
            bend = bend.lerp(sharp[i], w.crease_weight);
        }
        let abrasion = w.edge_abrasion * bend.x;
        let bleach = w.seam_fading * seam + abrasion + w.strain_fading * v.y;
        let soil = w.dirt * bend.y + w.contact_dirt * proximity;
        contact_count += i32::from(proximity > 0.);
        abrasion_count += i32::from(abrasion > 0.);
        contact_sum += proximity as f64;
        abrasion_sum += abrasion as f64;
        soil_sum += soil.min(1.) as f64;
        *c = (c.lerp(Vec3::ONE, bleach.min(1.)) * (1. - soil) * scale).clamp(Vec3::ZERO, Vec3::ONE)
            * (1. - w.ao * ao.get(i).copied().unwrap_or_default());
    }
    let n = mesh.p.len().max(1) as f64;
    let report = json!({
        "vertices":mesh.p.len(),"rays":rays,
        "ao_mean":ao.iter().map(|&x|x as f64).sum::<f64>()/n,
        "ao_max":ao.iter().copied().fold(0.,f32::max),
        "contact_vertices":contact_count,"contact_mean":contact_sum/n,
        "abrasion_mean":abrasion_sum/n,"abrasion_vertices":abrasion_count,"dirt_mean":soil_sum/n
    });
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collider::Obstacle, scene::Objects};

    fn plane(z: f32, size: f32) -> Mesh {
        Mesh {
            p: [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
                .map(|(x, y)| Vec3::new(x * size, y * size, z))
                .to_vec(),
            f: vec![[0, 1, 2], [0, 2, 3]],
            colors: vec![Vec3::splat(0.5); 4],
            mask: vec![0.; 4],
            ..Mesh::default()
        }
    }

    #[test]
    fn finite_radius_ao_and_contacts_use_nearby_triangles() {
        let bottom = plane(0., 1.);
        let top = plane(1., 100.);
        let parts = Objects::from([("cover".to_string(), top)]);
        let env = Environment::build(&parts, &[Obstacle::support(vec!["cover".into()])]).unwrap();
        let mut wear = Wear {
            ao: 1.,
            ao_self: false,
            ..Wear::default()
        };
        assert!(tint("panel", &bottom, wear, 1., None, None).is_err());
        let (dark, report) = tint("panel", &bottom, wear, 1., None, Some(&env)).unwrap();
        assert_eq!(report["rays"], 64);
        assert_eq!(report["contact_vertices"], 4);
        assert_eq!(report["contact_mean"], 0.5);
        assert!(report["ao_mean"].as_f64().unwrap() > 0.8);
        assert!(dark.colors[0].x < 0.1);
        assert_eq!(
            report,
            tint("panel", &bottom, wear, 1., None, Some(&env))
                .unwrap()
                .1
        );
        wear.ao_radius_mm = 0.5;
        let (clear, report) = tint("panel", &bottom, wear, 1., None, Some(&env)).unwrap();
        assert_eq!(report["ao_max"], 0.);
        assert_eq!(clear.colors, bottom.colors);
        wear.contact_dirt = 0.5;
        let (dusty, _) = tint("panel", &bottom, wear, 1., None, Some(&env)).unwrap();
        assert_eq!(dusty.colors[0].x, 0.375);
    }

    #[test]
    fn self_occlusion_excludes_origin_and_back_hemisphere() {
        let mut m = plane(0., 1.);
        m.append(&plane(1., 100.));
        let (legacy, r) = tint("panel", &m, Wear::default(), 1., None, None).unwrap();
        assert_eq!(legacy.colors, m.colors);
        assert_eq!(r["rays"], 0);
        let w = Wear {
            ao: 1.,
            ao_against: false,
            ..Wear::default()
        };
        let (out, _) = tint("panel", &m, w, 1., None, None).unwrap();
        assert!(out.colors[0].x < 0.1);
        assert_eq!(out.colors[4..], m.colors[4..]);
    }

    #[test]
    fn signed_dihedral_separates_ridge_from_groove() {
        let mut m = plane(0., 1.);
        m.p = vec![Vec3::ZERO, Vec3::X, Vec3::Y, -Vec3::Z];
        m.f = vec![[0, 1, 2], [1, 0, 3]];
        let wear = Wear {
            edge_abrasion: 0.5,
            dirt: 0.5,
            crease_weight: 1.,
            ..Wear::default()
        };
        let (ridge, s) = tint("panel", &m, wear, 1., None, None).unwrap();
        assert_eq!(s["abrasion_vertices"], 2);
        assert_eq!(ridge.colors[0].x, 0.75);
        assert_eq!(ridge.colors[2].x, 0.5);
        m.p[3] = Vec3::Z;
        let (groove, s) = tint("panel", &m, wear, 1., None, None).unwrap();
        assert_eq!(s["abrasion_vertices"], 0);
        assert_eq!(groove.colors[0].x, 0.25);
    }
}
