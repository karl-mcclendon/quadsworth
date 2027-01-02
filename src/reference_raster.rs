use crate::{reference_camera::Camera, scene::Objects};
use anyhow::{Context, Result, ensure};
use glam::{DVec2, DVec3, Vec3};

fn srgb(x: f32) -> u8 {
    let x = x.clamp(0., 1.);
    let value = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (255. * value).round() as u8
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub color: [u8; 3],
    pub normal: Vec3,
    pub face: u32,
    pub object: u32,
    pub vertex: u32,
    pub barycentric: Vec3,
    pub depth: f32,
}

pub fn raster(
    parts: &Objects,
    camera: &Camera,
    rect: [usize; 4],
    shade: bool,
) -> Result<Vec<Option<Sample>>> {
    selected(parts, camera, rect, shade, false, |_| true)
}

pub fn selected(
    parts: &Objects,
    camera: &Camera,
    [x, y, width, height]: [usize; 4],
    shade: bool,
    far: bool,
    filter: impl Fn(&str) -> bool,
) -> Result<Vec<Option<Sample>>> {
    let len = width
        .checked_mul(height)
        .context("reference rectangle overflow")?;
    ensure!(
        len > 0 && x.checked_add(width).is_some() && y.checked_add(height).is_some(),
        "invalid reference rectangle"
    );
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len)?;
    pixels.resize(len, None);
    let mut depth = Vec::new();
    depth.try_reserve_exact(len)?;
    depth.resize(len, f64::NEG_INFINITY);
    let offset = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
    let [right, up, front] = camera.axes;
    let light = (front + 0.55 * up - 0.35 * right).normalize();
    for (index, (name, mesh)) in parts.iter().enumerate() {
        if !filter(name) {
            continue;
        }
        ensure!(
            mesh.p.len() == mesh.colors.len()
                && mesh
                    .f
                    .iter()
                    .flatten()
                    .all(|&i| (i as usize) < mesh.p.len()),
            "invalid mesh {name}"
        );
        let mut points = Vec::with_capacity(mesh.p.len());
        for &p in &mesh.p {
            let q = camera
                .project(p)
                .with_context(|| format!("cannot project {name}, check camera distance"))?;
            let inv = camera.distance.map_or(1., |d| 1. / (d as f64 - q.z as f64));
            points.push((q.truncate().as_dvec2() - offset, q.z as f64, inv));
        }
        let normals = shade.then(|| mesh.shading_normals());
        for (face_id, face) in mesh.f.iter().enumerate() {
            let [i, j, k] = face.map(|n| n as usize);
            let [(a, za, wa), (b, zb, wb), (c, zc, wc)] = [points[i], points[j], points[k]];
            let low = a.min(b).min(c).ceil().max(DVec2::ZERO);
            let high = a
                .max(b)
                .max(c)
                .floor()
                .min(DVec2::new((width - 1) as f64, (height - 1) as f64));
            if low.cmpgt(high).any() {
                continue;
            }
            let ab = b - a;
            let ac = c - a;
            let area = ab.perp_dot(ac);
            if area == 0. {
                continue;
            }
            for row in low.y as usize..=high.y as usize {
                for col in low.x as usize..=high.x as usize {
                    let p = DVec2::new(col as f64, row as f64) - a;
                    let v = p.perp_dot(ac) / area;
                    let w = ab.perp_dot(p) / area;
                    let u = 1. - v - w;
                    if u.min(v).min(w) < -1e-10 {
                        continue;
                    }
                    let weights = DVec3::new(u * wa, v * wb, w * wc).max(DVec3::ZERO);
                    let weights = weights / weights.element_sum();
                    let z = za + (zb - za) * weights.y + (zc - za) * weights.z;
                    let slot = row * width + col;
                    let order = if far { -z } else { z };
                    if order <= depth[slot] {
                        continue;
                    }
                    depth[slot] = order;
                    let t = weights.as_vec3();
                    let sample =
                        |values: &[Vec3]| values[i] * t.x + values[j] * t.y + values[k] * t.z;
                    let normal = normals
                        .as_ref()
                        .map_or(Vec3::ZERO, |n| sample(n).normalize_or_zero());
                    let color = normals.as_ref().map_or([0; 3], |_| {
                        let shading = 0.65 + 0.35 * normal.dot(light).abs();
                        (sample(&mesh.colors) * shading).to_array().map(srgb)
                    });
                    let vertex = if t.x >= t.y && t.x >= t.z {
                        i
                    } else if t.y >= t.z {
                        j
                    } else {
                        k
                    };
                    pixels[slot] = Some(Sample {
                        normal,
                        face: face_id as u32,
                        color,
                        object: index as u32,
                        vertex: vertex as u32,
                        barycentric: t,
                        depth: z as f32,
                    });
                }
            }
        }
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use glam::Vec2;

    fn camera(distance: Option<f32>) -> Camera {
        Camera {
            origin: Vec2::ZERO,
            scale: 1.,
            axes: [Vec3::X, Vec3::Y, Vec3::Z],
            center: Vec3::ZERO,
            distance,
        }
    }

    fn triangle(p: [Vec3; 3], color: Vec3) -> Mesh {
        Mesh {
            p: p.into(),
            f: vec![[0, 1, 2]],
            colors: vec![color; 3],
            ..Mesh::default()
        }
    }

    #[test]
    fn crop_uses_pixel_centers_and_stable_depth_ties() {
        let p = [Vec3::ZERO, 4. * Vec3::X, -4. * Vec3::Y];
        let parts = Objects::from([
            ("a".into(), triangle(p, Vec3::X)),
            ("b".into(), triangle(p, Vec3::Y)),
        ]);
        let crop = raster(&parts, &camera(None), [1, 1, 3, 2], true).unwrap();
        assert!(matches!(crop[0].map(|s| s.color), Some([200..=255, 0, 0])));
        assert!(crop[1].is_some());
        assert!(crop[2].is_none());
        assert_eq!(crop[3].unwrap().color, crop[0].unwrap().color);
        assert_eq!(crop[3].unwrap().object, 0);
        assert!(crop[4].is_none());
        assert!(raster(&parts, &camera(None), [0, 0, usize::MAX, 2], true).is_err());
        assert_eq!(srgb(0.5), 188);
    }

    #[test]
    fn perspective_correct_depth_and_invalid_projection() {
        let tilted = triangle([Vec3::ZERO, Vec3::new(2., 0., 5.), -4. * Vec3::Y], Vec3::Y);
        let flat = triangle(
            [
                Vec3::new(0., 0., 2.2),
                Vec3::new(4., 0., 2.2),
                Vec3::new(0., -4., 2.2),
            ],
            Vec3::X,
        );
        let parts = Objects::from([("a".into(), flat), ("b".into(), tilted)]);
        let image = raster(&parts, &camera(Some(10.)), [0, 0, 2, 1], true).unwrap();
        assert!(matches!(image[0].map(|s| s.color), Some([1..=255, 0, 0])));
        assert!(matches!(image[1].map(|s| s.color), Some([0, 1..=255, 0])));
        assert!(raster(&parts, &camera(Some(4.)), [0, 0, 2, 1], true).is_err());
    }
}
