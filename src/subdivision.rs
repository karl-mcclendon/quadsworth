use crate::mesh::Mesh;
use anyhow::{Result, ensure};
use glam::DVec3;
use std::{collections::HashMap, f64::consts::TAU};

const MAX_VERTICES: usize = 1_000_000;
const MAX_TRIANGLES: usize = 2_000_000;

#[derive(Default, Clone, Copy)]
struct Ring {
    start: u32,
    count: usize,
    boundary: bool,
}

#[derive(Default)]
struct Sample {
    position: DVec3,
    color: DVec3,
    mask: f64,
}

impl Sample {
    fn add(&mut self, mesh: &Mesh, index: u32, weight: f64) {
        let i = index as usize;
        self.position += weight * mesh.p[i].as_dvec3();
        self.color += weight * mesh.colors[i].as_dvec3();
        if !mesh.mask.is_empty() {
            self.mask += weight * f64::from(mesh.mask[i]);
        }
    }
}

fn step(mesh: &Mesh, splits: &mut Vec<[u32; 3]>) -> Result<Mesh> {
    let n = mesh.p.len();
    let mut rings = vec![Ring::default(); n];
    let mut directed = HashMap::<(u32, u32), (u32, u32)>::with_capacity(mesh.f.len() * 3);
    let mut edges = Vec::new();
    let mut faces = Vec::with_capacity(mesh.f.len() * 4);
    for &[a, b, c] in &mesh.f {
        ensure!(
            [a, b, c].iter().all(|&v| (v as usize) < n) && a != b && b != c && c != a,
            "invalid subdivision triangle [{a},{b},{c}]"
        );
        let mut mid = [0; 3];
        for (slot, (i, j, k)) in [(a, b, c), (b, c, a), (c, a, b)].into_iter().enumerate() {
            let id = if let Some(&(other, id)) = directed.get(&(j, i)) {
                ensure!(other != k, "duplicate subdivision triangle at edge {i}-{j}");
                id
            } else {
                ensure!(
                    n + edges.len() < MAX_VERTICES,
                    "subdivision exceeds {MAX_VERTICES} vertices"
                );
                let node = (n + edges.len()) as u32;
                edges.push((i, j));
                splits.push([i, j, node]);
                node
            };
            ensure!(
                directed.insert((i, j), (k, id)).is_none(),
                "nonmanifold or inconsistently wound subdivision edge {i}-{j}"
            );
            let ring = &mut rings[i as usize];
            ring.start = j;
            ring.count += 1;
            mid[slot] = id;
        }
        let [x, y, z] = mid;
        faces.extend([[a, x, z], [x, b, y], [z, y, c], [x, y, z]]);
    }
    for &(i, j) in &edges {
        if !directed.contains_key(&(j, i)) {
            let ring = &mut rings[i as usize];
            ensure!(
                !ring.boundary,
                "nonmanifold subdivision boundary vertex {i}"
            );
            ring.start = j;
            ring.boundary = true;
        }
    }
    let total = n + edges.len();
    let mut result = Mesh {
        p: Vec::with_capacity(total),
        colors: Vec::with_capacity(total),
        mask: if mesh.mask.is_empty() {
            Vec::new()
        } else {
            Vec::with_capacity(total)
        },
        f: faces,
        marks: mesh.marks.clone(),
        frame: mesh.frame,
        sphere: None,
        shading: None,
        finish: mesh.finish.clone(),
    };
    let mut push = |s: Sample| {
        result.p.push(s.position.as_vec3());
        result.colors.push(s.color.as_vec3());
        if !mesh.mask.is_empty() {
            result.mask.push(s.mask as f32);
        }
    };
    for (index, ring) in rings.into_iter().enumerate() {
        let i = index as u32;
        let mut sample = Sample::default();
        let mut j = ring.start;
        let degree = ring.count as f64;
        let beta = if ring.boundary || ring.count == 0 {
            0.
        } else {
            (0.625 - (0.375 + 0.25 * (TAU / degree).cos()).powi(2)) / degree
        };
        for k in 0..ring.count {
            ensure!(
                k == 0 || j != ring.start,
                "disconnected subdivision fan at vertex {i}"
            );
            if !ring.boundary {
                sample.add(mesh, j, beta);
            }
            j = directed
                .get(&(i, j))
                .ok_or_else(|| {
                    anyhow::anyhow!("disconnected subdivision boundary fan at vertex {i}")
                })?
                .0;
        }
        if ring.boundary {
            ensure!(
                !directed.contains_key(&(i, j)),
                "invalid subdivision boundary fan at vertex {i}"
            );
            sample.add(mesh, i, 0.75);
            sample.add(mesh, ring.start, 0.125);
            sample.add(mesh, j, 0.125);
        } else {
            ensure!(j == ring.start, "invalid subdivision fan at vertex {i}");
            sample.add(mesh, i, 1. - degree * beta);
        }
        push(sample);
    }
    for (i, j) in edges {
        let mut sample = Sample::default();
        if let Some(&(l, _)) = directed.get(&(j, i)) {
            sample.add(mesh, i, 0.375);
            sample.add(mesh, j, 0.375);
            sample.add(mesh, directed[&(i, j)].0, 0.125);
            sample.add(mesh, l, 0.125);
        } else {
            sample.add(mesh, i, 0.5);
            sample.add(mesh, j, 0.5);
        }
        push(sample);
    }
    result.check()?;
    Ok(result)
}

pub fn smooth(mesh: &mut Mesh, levels: usize) -> Result<Vec<[u32; 3]>> {
    ensure!(levels <= 3, "subdivision levels must be 0 through 3");
    let mut splits = Vec::new();
    if levels == 0 {
        return Ok(splits);
    }
    ensure!(
        mesh.p.len() <= MAX_VERTICES && mesh.f.len() <= MAX_TRIANGLES / 4usize.pow(levels as u32),
        "subdivision exceeds {MAX_VERTICES} vertices or {MAX_TRIANGLES} triangles"
    );
    mesh.check()?;
    ensure!(
        mesh.mask.is_empty() || mesh.mask.len() == mesh.p.len(),
        "invalid subdivision mask length"
    );
    let mut refined = step(mesh, &mut splits)?;
    for _ in 1..levels {
        refined = step(&refined, &mut splits)?;
    }
    *mesh = refined;
    Ok(splits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn sheet() -> Mesh {
        Mesh {
            p: vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y],
            f: vec![[0, 1, 2], [0, 2, 3]],
            colors: vec![Vec3::X, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO],
            mask: vec![1., 0., 0., 0.],
            ..Mesh::default()
        }
    }

    #[test]
    fn boundary_and_shared_edge_interpolate_attributes() {
        let mut m = sheet();
        smooth(&mut m, 1).unwrap();
        assert_eq!((m.p.len(), m.f.len()), (9, 8));
        assert_eq!(m.p[0], Vec3::new(0.125, 0.125, 0.));
        assert_eq!(m.p[4], Vec3::X * 0.5);
        assert_eq!(m.p[6], Vec3::new(0.5, 0.5, 0.));
        assert_eq!(m.colors[6], Vec3::X * 0.375);
        assert_eq!(m.mask[0], 0.75);
        assert_eq!(m.mask[6], 0.375);
        smooth(&mut m, 2).unwrap();
        assert_eq!((m.p.len(), m.f.len()), (81, 128));
        for tri in &m.f {
            let [a, b, c] = tri.map(|i| m.p[i as usize]);
            assert!((b - a).cross(c - a).z > 0.);
        }
    }

    #[test]
    fn interior_vertex_uses_loop_weights() {
        let mut m = sheet();
        m.f = vec![[0, 1, 2], [0, 2, 3], [0, 3, 1]];
        m.p[0] = Vec3::new(0.75, 0.75, 1.);
        smooth(&mut m, 1).unwrap();
        assert_eq!(m.p[0].z, 7. / 16.);
    }

    #[test]
    fn rejects_bad_edges_and_disconnected_boundaries_without_mutation() {
        let mut m = sheet();
        assert!(smooth(&mut m, 4).is_err());
        m.f[1].swap(0, 1);
        assert!(smooth(&mut m, 1).is_err());
        m.f[1] = [0, 3, 4];
        m.p.push(-Vec3::X);
        m.colors.push(Vec3::ZERO);
        m.mask.push(0.);
        assert!(smooth(&mut m, 1).is_err());
        assert_eq!(m.p.len(), 5);
        assert_eq!(m.f.len(), 2);
    }
}
