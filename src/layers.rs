use crate::{
    reference_camera::Camera,
    reference_raster::{Sample, selected},
    scene,
    scene::Objects,
};
use anyhow::{Result, ensure};
use glam::DVec2;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn summary(depths: &mut [f64]) -> Value {
    if depths.is_empty() {
        return Value::Null;
    }
    depths.sort_unstable_by(f64::total_cmp);
    let percentile = |q: f64| {
        let i = (depths.len() - 1) as f64 * q;
        let low = depths[i.floor() as usize];
        low + (depths[i.ceil() as usize] - low) * i.fract()
    };
    json!({"min":depths[0],"p05":percentile(0.05),"median":percentile(0.5),"max":depths.last()})
}

struct Pair {
    source: Sample,
    target: Sample,
    pixel: [usize; 2],
    signed: f64,
    violations: usize,
}

impl Pair {
    fn report(&self, camera: &Camera, labels: &[&str], gap: f64) -> Value {
        let pixel = DVec2::new(self.pixel[0] as f64 + 0.5, self.pixel[1] as f64 + 0.5);
        let uv = (pixel - camera.origin.as_dvec2()) * camera.scale as f64;
        let [right, up, front] = camera.axes.map(|v| v.as_dvec3());
        let base = right * uv.x - up * uv.y;
        let ray = camera.distance.map_or(front, |d| front - base / d as f64);
        let at = camera.center.as_dvec3() + base + ray * self.source.depth as f64;
        let valid = camera
            .distance
            .is_none_or(|d| self.target.depth as f64 + gap < d as f64);
        json!({
            "object":labels[self.source.object as usize],
            "against":labels[self.target.object as usize],
            "violations":self.violations,
            "pixel":pixel,
            "vertex":self.source.vertex,
            "against_vertex":self.target.vertex,
            "at_mm":at,
            "signed_mm":self.signed,
            "delta_mm":valid.then_some(ray*(gap-self.signed))
        })
    }
}

pub fn layers(
    parts: &Objects,
    camera: &Camera,
    rect: [usize; 4],
    selection: (&[String], &[String]),
    far: bool,
    gap: f32,
    limit: usize,
) -> Result<Value> {
    camera.validate()?;
    ensure!(
        gap.is_finite() && gap >= 0.,
        "gap must be nonnegative and finite"
    );
    let sources = scene::selection(parts, selection.0)?;
    let targets = scene::selection(parts, selection.1)?;
    ensure!(
        sources.is_disjoint(&targets),
        "layers cannot include the same object"
    );
    let source = selected(parts, camera, rect, false, far, |n| sources.contains(n))?;
    let target = selected(parts, camera, rect, false, false, |n| targets.contains(n))?;
    let labels: Vec<_> = parts.keys().map(String::as_str).collect();
    let [x, y, w, _] = rect;
    let gap = gap as f64;
    let mut coverage = vec![[0usize; 2]; parts.len()];
    let mut against_px = 0;
    let mut depths = Vec::new();
    let mut violations = 0;
    let mut grouped = BTreeMap::new();
    for (slot, (a, b)) in source.into_iter().zip(target).enumerate() {
        against_px += usize::from(b.is_some());
        let Some(a) = a else { continue };
        let count = &mut coverage[a.object as usize];
        count[0] += 1;
        let Some(b) = b else { continue };
        let signed = a.depth as f64 - b.depth as f64;
        depths.push(signed);
        count[1] += usize::from(signed < 0.);
        if signed >= gap {
            continue;
        }
        violations += 1;
        let item = grouped.entry((a.object, b.object)).or_insert_with(|| Pair {
            source: a,
            target: b,
            pixel: [x + slot % w, y + slot / w],
            signed,
            violations: 0,
        });
        item.violations += 1;
        if signed < item.signed {
            item.source = a;
            item.target = b;
            item.signed = signed;
            item.pixel = [x + slot % w, y + slot / w];
        }
    }
    let source_px: usize = coverage.iter().map(|p| p[0]).sum();
    let occluded_px: usize = coverage.iter().map(|p| p[1]).sum();
    let hidden: Vec<_> = coverage
        .iter()
        .enumerate()
        .filter_map(|(i, &[seen, lost])| (seen > 0 && seen == lost).then_some(labels[i]))
        .collect();
    let mut pairs: Vec<_> = grouped.into_values().collect();
    pairs.sort_by(|a, b| a.signed.total_cmp(&b.signed));
    let worst: Vec<_> = pairs
        .iter()
        .take(limit)
        .map(|p| p.report(camera, &labels, gap))
        .collect();
    Ok(json!({
        "region":rect,"source_surface":if far{"far"}else{"near"},
        "source_px":source_px,
        "against_px":against_px,
        "overlap_px":depths.len(),
        "occluded_px":occluded_px,
        "fully_occluded":source_px>0 && source_px==occluded_px,
        "hidden_count":hidden.len(),
        "hidden_objects":&hidden[..limit.min(hidden.len())],
        "violations":violations,
        "violating_pairs":pairs.len(),
        "gap_mm":gap,
        "signed_mm":summary(&mut depths),
        "worst":worst
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use glam::{Vec2, Vec3};

    fn camera() -> Camera {
        Camera {
            origin: Vec2::ZERO,
            center: Vec3::ZERO,
            axes: [Vec3::X, Vec3::Y, Vec3::Z],
            scale: 1.,
            distance: None,
        }
    }
    fn triangle(z: f32) -> Mesh {
        Mesh {
            p: vec![
                Vec3::new(0., 0., z),
                Vec3::new(10., 0., z),
                Vec3::new(0., -10., z),
            ],
            f: vec![[0, 1, 2]],
            colors: vec![Vec3::ONE; 3],
            ..Mesh::default()
        }
    }
    fn compare(parts: &Objects, camera: &Camera, rect: [usize; 4], gap: f32) -> Value {
        layers(
            parts,
            camera,
            rect,
            (&["moving*".into()], &["static".into()]),
            false,
            gap,
            5,
        )
        .unwrap()
    }
    #[test]
    fn hidden_source_reports_named_pair_and_correction() {
        let parts = Objects::from([
            ("ignored".into(), triangle(5.)),
            ("moving".into(), triangle(-2.)),
            ("static".into(), triangle(3.)),
        ]);
        let report = compare(&parts, &camera(), [1, 2, 2, 2], 1.);
        assert_eq!(report["violations"], 4);
        assert_eq!(report["fully_occluded"], true);
        assert_eq!(report["hidden_objects"], json!(["moving"]));
        assert_eq!(report["signed_mm"]["median"], -5.);
        let worst = &report["worst"][0];
        assert_eq!(worst["object"], "moving");
        assert_eq!(worst["against"], "static");
        assert_eq!(worst["at_mm"], json!([1.5, -2.5, -2.]));
        assert_eq!(worst["delta_mm"], json!([0., 0., 6.]));
    }

    #[test]
    fn offscreen_and_nonoverlapping_are_not_hidden() {
        let mut moving = triangle(1.);
        for p in &mut moving.p {
            p.x += 12.;
        }
        let parts = Objects::from([("moving".into(), moving), ("static".into(), triangle(2.))]);
        for rect in [[0, 0, 20, 1], [20, 20, 2, 2], [1, 1, 1, 1]] {
            let report = compare(&parts, &camera(), rect, 0.);
            assert_eq!(report["overlap_px"], 0);
            assert!(report["signed_mm"].is_null());
            assert_eq!(report["fully_occluded"], false);
            assert_eq!(report["violations"], 0);
            assert_eq!(report["worst"], json!([]));
        }
        assert!(
            layers(
                &parts,
                &camera(),
                [0, 0, 1, 1],
                (&["*".into()], &["static".into()]),
                false,
                0.,
                1
            )
            .is_err()
        );
        assert!(
            layers(
                &parts,
                &camera(),
                [0, 0, 1, 1],
                (&["missing".into()], &["static".into()]),
                false,
                0.,
                1
            )
            .is_err()
        );
    }

    #[test]
    fn inner_surface_is_checked_even_when_outer_clears() {
        let mut slab = triangle(4.);
        slab.append(&triangle(-2.));
        let parts = Objects::from([("moving".into(), slab), ("static".into(), triangle(1.))]);
        let rect = [1, 1, 2, 2];
        assert_eq!(compare(&parts, &camera(), rect, 0.)["violations"], 0);
        let r = layers(
            &parts,
            &camera(),
            rect,
            (&["moving".into()], &["static".into()]),
            true,
            0.,
            2,
        )
        .unwrap();
        assert_eq!(r["signed_mm"]["min"], -3.);
        assert_eq!(r["violations"], 4);
    }

    #[test]
    fn partial_penetration_is_distinct_from_insufficient_gap() {
        let mut moving = triangle(-2.);
        moving.p[1].z = 8.;
        let parts = Objects::from([("moving".into(), moving), ("static".into(), triangle(0.))]);
        let report = compare(&parts, &camera(), [0, 0, 4, 1], 1.);
        assert_eq!(report["violations"], 3);
        assert_eq!(report["occluded_px"], 2);
        assert_eq!(report["signed_mm"]["min"], -1.5);
        assert_eq!(report["signed_mm"]["p05"], -1.35);
        assert_eq!(report["signed_mm"]["max"], 1.5);
        assert_eq!(report["signed_mm"]["median"], 0.);
    }

    #[test]
    fn perspective_correction_keeps_the_image_point() {
        let parts = Objects::from([
            ("moving".into(), triangle(0.)),
            ("static".into(), triangle(2.)),
        ]);
        let mut cam = camera();
        cam.distance = Some(10.);
        let report = compare(&parts, &cam, [1, 2, 1, 1], 1.);
        let worst = &report["worst"][0];
        let at: Vec3 = serde_json::from_value(worst["at_mm"].clone()).unwrap();
        let delta: Vec3 = serde_json::from_value(worst["delta_mm"].clone()).unwrap();
        let after = cam.project(at + delta).unwrap();
        assert!(after.abs_diff_eq(Vec3::new(1.5, 2.5, 3.), 1e-5));
    }
}
