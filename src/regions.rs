use crate::{appearance::Frame, mesh::Mesh, scene::Objects, studio::Camera};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(schemars::JsonSchema, Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(untagged, deny_unknown_fields)]
pub enum Anchor {
    Vertex {
        vertex: u32,
    },
    Triangle {
        triangle: usize,
        barycentric: [f32; 3],
    },
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub object: String,
    pub anchor: Anchor,
    pub topology: String,
    pub radius_mm: f32,
}

#[derive(Serialize, Debug)]
pub struct Resolved {
    pub center: Vec3,
    pub normal: Vec3,
    pub radius_mm: f32,
    pub object: String,
}

fn check(object: &str, radius: f32) -> Result<()> {
    ensure!(!object.trim().is_empty(), "missing region object");
    ensure!(
        radius.is_finite() && radius > 0.,
        "region radius_mm must be finite and positive"
    );
    Ok(())
}

pub(crate) fn topology(mesh: &Mesh) -> Result<String> {
    ensure!(
        mesh.f
            .iter()
            .flatten()
            .all(|&i| (i as usize) < mesh.p.len()),
        "region mesh contains an invalid vertex index"
    );
    let mut hash = blake3::Hasher::new();
    hash.update(b"quadsworth-region-v1")
        .update(&(mesh.p.len() as u64).to_le_bytes())
        .update(&(mesh.f.len() as u64).to_le_bytes());
    #[cfg(target_endian = "little")]
    hash.update(bytemuck::cast_slice(&mesh.f));
    #[cfg(target_endian = "big")]
    for index in mesh.f.iter().flatten() {
        hash.update(&index.to_le_bytes());
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub(crate) fn nearest(vertices: [DVec3; 3], point: DVec3) -> Option<(f64, [f64; 3])> {
    let [a, b, c] = vertices;
    let normal = (b - a).cross(c - a);
    let area2 = normal.length_squared();
    if area2 == 0. {
        return None;
    }
    let v = (point - a).cross(c - a).dot(normal) / area2;
    let w = (b - a).cross(point - a).dot(normal) / area2;
    let u = 1. - v - w;
    if u >= 0. && v >= 0. && w >= 0. {
        let distance = (point - a).dot(normal);
        return Some((distance * distance / area2, [u, v, w]));
    }
    let mut best = (f64::INFINITY, [0.; 3]);
    for (i, j) in [(0, 1), (1, 2), (2, 0)] {
        let origin = vertices[i];
        let edge = vertices[j] - origin;
        let t = ((point - origin).dot(edge) / edge.length_squared()).clamp(0., 1.);
        let distance = point.distance_squared(origin + edge * t);
        if distance < best.0 {
            let mut bary = [0.; 3];
            bary[i] = 1. - t;
            bary[j] = t;
            best = (distance, bary);
        }
    }
    Some(best)
}

pub fn finding(mesh: &Mesh, object: &str, anchor: Anchor, radius_mm: f32) -> Result<Region> {
    let face = match anchor {
        Anchor::Triangle { triangle, .. } => mesh.f.get(triangle),
        Anchor::Vertex { vertex } => mesh.f.iter().find(|f| f.contains(&vertex)),
    }
    .context("finding has no incident face")?;
    let [a, b, c] = face.map(|i| mesh.p[i as usize]);
    let span = a.distance(b).max(b.distance(c)).max(c.distance(a));
    let radius_mm = radius_mm.max(span * 1.1);
    check(object, radius_mm)?;
    Ok(Region {
        object: object.into(),
        topology: topology(mesh)?,
        anchor,
        radius_mm,
    })
}

pub fn pin(mesh: &Mesh, object: &str, point: Vec3, radius_mm: f32) -> Result<Region> {
    check(object, radius_mm)?;
    ensure!(
        point.is_finite() && mesh.p.iter().all(|p| p.is_finite()),
        "invalid region coordinates"
    );
    Ok(Region {
        object: object.to_owned(),
        topology: topology(mesh)?,
        anchor: closest(mesh, point)?,
        radius_mm,
    })
}

pub fn closest(mesh: &Mesh, point: Vec3) -> Result<Anchor> {
    let mut best = f64::INFINITY;
    let mut anchor = None;
    for (triangle, face) in mesh.f.iter().enumerate() {
        ensure!(
            face.iter().all(|&i| (i as usize) < mesh.p.len()),
            "invalid vertex index"
        );
        let vertices = face.map(|i| mesh.p[i as usize].as_dvec3());
        if let Some((distance, weights)) = nearest(vertices, point.as_dvec3())
            && distance < best
        {
            best = distance;
            anchor = Some(match weights.iter().position(|&v| v == 1.) {
                Some(i) => Anchor::Vertex { vertex: face[i] },
                None => Anchor::Triangle {
                    triangle,
                    barycentric: weights.map(|x| x as f32),
                },
            });
        }
    }
    anchor.context("region needs a nondegenerate surface triangle")
}

pub fn resolve(parts: &Objects, region: &Region) -> Result<Resolved> {
    let name = &region.object;
    check(name, region.radius_mm)?;
    let mesh = parts
        .get(name)
        .with_context(|| format!("missing region object {name}"))?;
    ensure!(
        topology(mesh)? == region.topology,
        "topology changed for region object {name}, pin the region again"
    );
    let (center, normal) = interpolate(mesh, &mesh.normals(), region.anchor)?;
    Ok(Resolved {
        center,
        normal,
        radius_mm: region.radius_mm,
        object: name.clone(),
    })
}

pub fn interpolate(mesh: &Mesh, normals: &[Vec3], anchor: Anchor) -> Result<(Vec3, Vec3)> {
    let (center, normal) = match anchor {
        Anchor::Vertex { vertex } => {
            let i = vertex as usize;
            let center = *mesh.p.get(i).context("region vertex out of bounds")?;
            (center, normals[i])
        }
        Anchor::Triangle {
            triangle,
            barycentric,
        } => {
            let tri = mesh
                .f
                .get(triangle)
                .context("region triangle out of bounds")?;
            let total = barycentric.iter().sum::<f32>();
            ensure!(
                barycentric.iter().all(|w| (0.0..=1.0).contains(w)) && (total - 1.).abs() <= 1e-5,
                "invalid region barycentric weights, expected nonnegative values summing to one"
            );
            let [a, b, c] = tri.map(|i| mesh.p[i as usize]);
            let face_normal = (b - a)
                .cross(c - a)
                .try_normalize()
                .context("region triangle has collapsed")?;
            let [u, v, w] = barycentric.map(|x| x / total);
            let [na, nb, nc] = tri.map(|i| normals[i as usize]);
            (
                a * u + b * v + c * w,
                (na * u + nb * v + nc * w).normalize_or(face_normal),
            )
        }
    };
    ensure!(center.is_finite(), "invalid region center");
    Ok((
        center,
        normal
            .try_normalize()
            .context("region has no surface normal")?,
    ))
}

pub fn mask(
    frame: &mut Frame,
    depth: &[[u8; 4]],
    names: &[String],
    cam: &Camera,
    shift: Vec2,
    region: &Resolved,
) -> Result<usize> {
    let n = frame.size;
    ensure!(
        n > 0 && n.checked_mul(n) == Some(frame.ids.len()) && depth.len() == frame.ids.len(),
        "region mask needs matching ID and depth buffers"
    );
    check(&region.object, region.radius_mm)?;
    ensure!(
        region.center.is_finite()
            && shift.is_finite()
            && cam.span.is_finite()
            && cam.span > 0.
            && [cam.center, cam.right, cam.up, cam.forward]
                .iter()
                .all(|v| v.is_finite()),
        "invalid region projection"
    );
    let mut selected = Vec::with_capacity(names.len() + 1);
    selected.push(false);
    selected.extend(names.iter().map(|s| s == &region.object));
    ensure!(
        frame.ids.iter().all(|&v| (v as usize) < selected.len()),
        "unmapped region object ID"
    );
    let offset = |p: usize, delta: f32| ((p as f32 + 0.5 - delta) / n as f32 - 0.5) * cam.span;
    let z = cam.center.dot(cam.forward);
    let mut kept = 0;
    for (i, id) in frame.ids.iter_mut().enumerate() {
        if selected[*id as usize] {
            let world = cam.center + cam.right * offset(i % n, shift.x)
                - cam.up * offset(i / n, shift.y)
                + cam.forward * (f32::from_le_bytes(depth[i]) - z);
            if world.distance_squared(region.center) <= region.radius_mm * region.radius_mm {
                kept += 1;
                continue;
            }
        }
        *id = 0;
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface() -> Mesh {
        Mesh {
            p: vec![Vec3::ZERO, Vec3::X * 2., Vec3::Y * 2., Vec3::Z * 3.],
            f: vec![[0, 1, 2]],
            ..Default::default()
        }
    }

    #[test]
    fn triangle_anchor_follows_deformation_after_serialization() -> Result<()> {
        let mut mesh = surface();
        let r = pin(&mesh, "panel", Vec3::new(0.5, 1., 2.), 1.2)?;
        let r: Region = serde_json::from_slice(&serde_json::to_vec(&r)?)?;
        assert!(matches!(
            r.anchor,
            Anchor::Triangle {
                triangle: 0,
                barycentric: [0.25, 0.25, 0.5]
            }
        ));
        mesh.p[2].z = 1.;
        let mut parts = Objects::from([(r.object.clone(), mesh)]);
        let q = resolve(&parts, &r)?;
        assert_eq!(q.center, Vec3::new(0.5, 1., 0.5));
        assert!(
            q.normal
                .abs_diff_eq(Vec3::new(0., -1., 2.).normalize(), 1e-6)
        );
        parts.get_mut("panel").unwrap().f[0] = [0, 1, 3];
        assert!(resolve(&parts, &r).is_err());
        Ok(())
    }

    #[test]
    fn closest_triangle_and_topology_identity() -> Result<()> {
        let mut mesh = surface();
        mesh.f.push([0, 1, 3]);
        let r = pin(&mesh, "sample", Vec3::new(0.5, 0.1, 1.5), 0.3)?;
        assert!(matches!(r.anchor, Anchor::Triangle { triangle: 1, .. }));
        let mut parts = Objects::from([(r.object.clone(), mesh)]);
        assert!(
            resolve(&parts, &r)?
                .center
                .abs_diff_eq(Vec3::new(0.5, 0., 1.5), 1e-6)
        );
        parts.get_mut("sample").unwrap().f.swap(0, 1);
        assert!(resolve(&parts, &r).is_err());
        let mesh = parts.get_mut("sample").unwrap();
        mesh.f.swap(0, 1);
        mesh.p.push(Vec3::ONE);
        assert!(resolve(&parts, &r).is_err());
        let mut value = serde_json::to_value(&r)?;
        value["anchor"]["vertex"] = serde_json::json!(1);
        assert!(serde_json::from_value::<Region>(value).is_err());
        Ok(())
    }

    #[test]
    fn closest_edges_vertices_and_malformed_anchors() -> Result<()> {
        let mesh = surface();
        let mut r = pin(&mesh, "panel", Vec3::new(2., 2., 0.5), 1.)?;
        let parts = Objects::from([(r.object.clone(), mesh.clone())]);
        assert_eq!(resolve(&parts, &r)?.center, Vec3::new(1., 1., 0.));
        r = pin(&mesh, "panel", -Vec3::ONE, 1.)?;
        assert!(matches!(r.anchor, Anchor::Vertex { vertex: 0 }));
        assert_eq!(resolve(&parts, &r)?.normal, Vec3::Z);
        r.anchor = Anchor::Vertex { vertex: 4 };
        assert!(resolve(&parts, &r).is_err());
        r.anchor = Anchor::Triangle {
            triangle: 0,
            barycentric: [1., 0.5, -0.5],
        };
        assert!(resolve(&parts, &r).is_err());
        r.anchor = Anchor::Triangle {
            triangle: 0,
            barycentric: [0.5; 3],
        };
        assert!(resolve(&parts, &r).is_err());
        assert!(pin(&mesh, "panel", Vec3::ZERO, 0.).is_err());
        let mut bad = mesh;
        bad.f[0] = [0, 0, 0];
        assert!(pin(&bad, "panel", Vec3::ZERO, 1.).is_err());
        bad.f[0] = [0, 1, 4];
        assert!(pin(&bad, "panel", Vec3::ZERO, 1.).is_err());
        Ok(())
    }

    #[test]
    fn masking_uses_visible_id_world_depth_and_pixel_shift() -> Result<()> {
        let cam = Camera {
            name: "test".into(),
            center: Vec3::new(11., -5., 3.),
            span: 8.,
            right: -Vec3::Z,
            up: Vec3::Y,
            forward: Vec3::X,
        };
        let mut f = Frame {
            size: 4,
            ids: vec![1; 16],
            color: vec![],
            clay: vec![],
            normal: vec![],
            unshadowed: vec![],
            albedo: vec![],
            signals: vec![],
        };
        let names = ["panel".to_owned(), "front".to_owned()];
        let mut z = vec![13f32.to_le_bytes(); 16];
        let region = Resolved {
            object: names[0].clone(),
            center: Vec3::new(13., -5.5, 2.75),
            normal: Vec3::X,
            radius_mm: 0.1,
        };
        let shift = Vec2::new(0.375, 0.25);
        assert_eq!(mask(&mut f, &z, &names, &cam, shift, &region)?, 1);
        assert_eq!(f.ids[10], 1);
        assert_eq!(mask(&mut f, &z, &names, &cam, Vec2::ZERO, &region)?, 0);
        f.ids[10] = 2;
        assert_eq!(mask(&mut f, &z, &names, &cam, shift, &region)?, 0);
        f.ids[10] = 1;
        z[10] = 15f32.to_le_bytes();
        assert_eq!(mask(&mut f, &z, &names, &cam, shift, &region)?, 0);
        Ok(())
    }
}
