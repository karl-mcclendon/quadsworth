use crate::{
    mesh::{Frame, Mesh, View},
    scene::Sphere,
};
use glam::Vec3;
use serde_json::json;
use std::collections::HashMap;

fn ball(n: u32) -> Mesh {
    let mut mesh = Sphere {
        center: Vec3::ZERO,
        radius: 50.,
        segments: n,
        color: None,
    }
    .build(n)
    .unwrap();
    mesh.marks.insert("pole".into(), 1 + (n / 4 - 1) * n);
    mesh.marks
        .insert("offset".into(), 1 + (n / 4 - 1) * n + n / 8);
    mesh
}

#[test]
fn connected_closed_surface() {
    let mesh = ball(128);
    let mut edges = HashMap::new();
    for &[a, b, c] in &mesh.f {
        let [p, q, r] = [a, b, c].map(|i| mesh.p[i as usize]);
        assert!((q - p).cross(r - p).length_squared() > 0.);
        for (i, j) in [(a, b), (b, c), (c, a)] {
            let e = edges.entry((i.min(j), i.max(j))).or_insert((0, 0));
            e.0 += 1;
            e.1 += if i < j { 1 } else { -1 };
        }
    }
    assert!(edges.values().all(|&v| v == (2, 0)));
    assert_eq!(mesh.p.len() + mesh.f.len(), edges.len() + 2);
    assert!(mesh.normals().iter().all(|n| n.is_normalized()));
}

#[test]
fn visible_hits_reproject() {
    let mesh = ball(256);
    let n = mesh.normals();
    for (name, view) in [
        ("front", View::Front),
        ("three", View::Three),
        ("profile", View::Profile),
        ("back", View::Back),
        ("top", View::Top),
        ("left", View::Left),
        ("under", View::Under),
    ] {
        let h = mesh.resolve(&format!("{name}:505,509"), &n).unwrap();
        let p = view.project(h.point, Frame::around(mesh.bounds()));
        assert!((p.x - 505.).abs() < 0.001 && (p.y - 509.).abs() < 0.001);
        assert!(p.z > 45. && h.normal.dot(view.axes()[2]) > 0.);
    }
}

#[test]
fn mirrored_stroke_uses_one_falloff() {
    let mut mesh = ball(256);
    let i = mesh.marks["offset"] as usize;
    let j = i + 192;
    let p = mesh.p[i];
    let q = mesh.p[j];
    let stroke = serde_json::from_value(
        json!({"at":"offset","brush":"grab","delta":"2,0,1","radius":30,"mirror":true}),
    )
    .unwrap();
    mesh.stroke(&stroke).unwrap();
    assert!((mesh.p[i] - p).abs_diff_eq(Vec3::new(2., 0., 1.), 0.0001));
    assert!((mesh.p[j] - q).abs_diff_eq(Vec3::new(-2., 0., 1.), 0.0001));
    let pole = mesh.marks["pole"] as usize;
    let before = mesh.p[pole];
    mesh.stroke(
        &serde_json::from_value(
            json!({"at":"pole","brush":"grab","delta":"1,2,0","radius":15,"mirror":true}),
        )
        .unwrap(),
    )
    .unwrap();
    assert!((mesh.p[pole] - before).abs_diff_eq(Vec3::new(0., 2., 0.), 0.0001));
}
#[test]
fn local_brushes_keep_distant_points_fixed() {
    for brush in ["crease", "smooth", "flatten", "pinch", "clay", "inflate"] {
        let mut mesh = ball(256);
        let before = mesh.p.clone();
        let pole = mesh.marks["pole"] as usize;
        let stroke =
            serde_json::from_value(json!({"at":"pole","brush":brush,"radius":15,"amount":0.6}))
                .unwrap();
        mesh.stroke(&stroke).unwrap();
        assert_ne!(before, mesh.p);
        for (a, b) in before.iter().zip(&mesh.p) {
            if a.distance(before[pole]) >= 15. {
                assert_eq!(a, b);
            }
        }
    }
}

#[test]
fn scaled_paths_respect_mask_and_preserve_geometry_when_tinting() {
    let mut mesh = ball(128);
    let pole = mesh.marks["pole"] as usize;
    let side = pole + 5;
    let above = pole + 128 * 5;
    let before = mesh.p.clone();
    let tint = serde_json::from_value(json!({
        "brush":"tint","at":"pole","radius":10,"scale":[2.,0.6,1.],
        "color":[0.1,0.3,0.6],"amount":1.
    }))
    .unwrap();
    mesh.mask[pole] = 1.;
    mesh.stroke(&tint).unwrap();
    assert_eq!(mesh.p, before);
    assert!(mesh.sphere.is_some());
    assert_eq!(mesh.colors[pole], crate::mesh::CLAY);
    assert_eq!(mesh.colors[above], crate::mesh::CLAY);
    assert_ne!(mesh.colors[side], crate::mesh::CLAY);
    mesh.mask[pole] = 0.;
    mesh.stroke(&tint).unwrap();
    assert!(mesh.colors[pole].abs_diff_eq(Vec3::new(0.1, 0.3, 0.6), 1e-6));
}

#[test]
fn smoothing_repeats_within_the_original_footprint() {
    let mut mesh = ball(128);
    let i = mesh.marks["pole"] as usize;
    mesh.p[i].z += 4.;
    let mut once = mesh.clone();
    let command = |iterations| {
        serde_json::from_value(
            json!({"brush":"smooth","at":"pole","radius":20,"iterations":iterations,"amount":0.5}),
        )
        .unwrap()
    };
    once.stroke(&command(1)).unwrap();
    mesh.stroke(&command(12)).unwrap();
    assert!(mesh.p[i].z < once.p[i].z);
    assert_eq!(mesh.p[0], once.p[0]);
    assert!(mesh.stroke(&command(0)).is_err());
}
