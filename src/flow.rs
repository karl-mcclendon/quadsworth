use crate::mesh::Mesh;
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec2};
use serde_json::{Value, json};

pub(crate) struct Flow {
    uv: Vec<[Vec2; 3]>,
    side_faces: usize,
    pub(super) report: Value,
}

pub(crate) struct Grid {
    pub(crate) rows: usize,
    pub(crate) sides: usize,
    pub(crate) wrapped: bool,
    pub(crate) looped: bool,
    pub(crate) caps: bool,
}

impl Grid {
    pub(crate) fn infer(mesh: &Mesh) -> Result<Self> {
        let sides = (*mesh.f[0].iter().max().unwrap() as usize).saturating_sub(1);
        ensure!(
            sides >= 2 && sides <= mesh.p.len() / 2,
            "flow requires row-major sweep or loft topology"
        );
        for (wrapped, looped, caps) in [
            (false, false, false),
            (true, false, false),
            (true, false, true),
            (true, true, false),
        ] {
            let count = mesh.p.len() - 2 * usize::from(caps);
            let rows = count / sides;
            if !count.is_multiple_of(sides)
                || rows < 2
                || (wrapped && sides < 3)
                || (looped && rows < 3)
            {
                continue;
            }
            let bands = rows - usize::from(!looped);
            let cells = sides - usize::from(!wrapped);
            if 2 * (bands * cells + usize::from(caps) * sides) == mesh.f.len() {
                return Ok(Self {
                    rows,
                    sides,
                    wrapped,
                    looped,
                    caps,
                });
            }
        }
        anyhow::bail!("flow could not identify sweep or loft grid with {sides} sides")
    }
}

fn repeated(length: f64, tile: f32) -> f64 {
    let size = f64::from(tile);
    (length / size).round().max(1.) * size
}

fn cap(mesh: &Mesh, start: usize, n: usize, pole: usize, sign: f64) -> Result<Vec<Vec2>> {
    let origin = mesh.p[pole].as_dvec3();
    let offsets: Vec<_> = mesh.p[start..start + n]
        .iter()
        .map(|p| p.as_dvec3() - origin)
        .collect();
    let normal = (0..n)
        .map(|i| offsets[i].cross(offsets[(i + 1) % n]))
        .sum::<DVec3>()
        .try_normalize()
        .context("flow cap has zero area")?;
    let v = normal
        .cross(offsets[0])
        .try_normalize()
        .context("flow cap has a collapsed edge")?;
    let u = v.cross(normal);
    Ok(offsets
        .into_iter()
        .map(|p| Vec2::new(p.dot(u) as f32, (sign * p.dot(v)) as f32))
        .collect())
}

impl Flow {
    pub(crate) fn new(mesh: &Mesh, tile: Option<Vec2>) -> Result<Self> {
        let Grid {
            rows,
            sides,
            wrapped,
            looped,
            caps,
        } = Grid::infer(mesh)?;
        let bands = rows - usize::from(!looped);
        let cells = sides - usize::from(!wrapped);
        let p = |i: usize, j: usize| mesh.p[(i % rows) * sides + j % sides].as_dvec3();
        let mut sections = Vec::with_capacity(rows);
        let mut length = vec![0.];
        let mut widths = Vec::with_capacity(rows);
        for i in 0..rows {
            let mut ring = Vec::with_capacity(cells + 1);
            let mut width = 0.;
            ring.push(width);
            for j in 0..cells {
                width += p(i, j).distance(p(i, j + 1));
                ring.push(width);
            }
            ensure!(width > 0., "flow section {i} has zero width");
            widths.push(width);
            sections.push(ring);
            if i < bands {
                let segment = (0..sides)
                    .map(|j| p(i, j).distance(p(i + 1, j)))
                    .sum::<f64>()
                    / sides as f64;
                ensure!(segment > 0., "flow band {i} has zero length");
                length.push(length[i] + segment);
            }
        }
        let width_target = tile
            .filter(|_| wrapped)
            .map(|t| repeated(widths.iter().sum::<f64>() / rows as f64, t.x));
        let length_target = tile
            .filter(|_| looped)
            .map(|t| repeated(length[bands], t.y));
        let at = |i: usize, j: usize| {
            let k = i % rows;
            let u = sections[k][j];
            let v = length[i];
            Vec2::new(
                width_target.map_or(u, |w| u / widths[k] * w) as f32,
                length_target.map_or(v, |l| v / length[bands] * l) as f32,
            )
        };
        let mut uv = Vec::with_capacity(mesh.f.len());
        let mut reverse = None;
        let mut emit = |ids: [usize; 3], coords: [Vec2; 3]| -> Result<()> {
            let id = uv.len();
            let face = mesh.f[id].map(|n| n as usize);
            let valid = |step: usize| {
                (0..3).any(|first| (0..3).all(|j| face[j] == ids[(first + step * j) % 3]))
            };
            let flip = !valid(1);
            ensure!(
                (!flip || valid(2)) && *reverse.get_or_insert(flip) == flip,
                "flow requires consistent sweep or loft topology at face {id}"
            );
            uv.push(face.map(|n| coords[ids.iter().position(|&i| i == n).unwrap()]));
            Ok(())
        };
        for i in 0..bands {
            for j in 0..cells {
                let quad = [(i, j), (i, j + 1), (i + 1, j + 1), (i + 1, j)];
                let [a, b, c, d] = quad.map(|(r, k)| r % rows * sides + k % sides);
                let [u, v, w, z] = quad.map(|(r, k)| at(r, k));
                emit([a, b, c], [u, v, w])?;
                emit([a, c, d], [u, w, z])?;
            }
        }
        if caps {
            for (end, first) in [0, (rows - 1) * sides].into_iter().enumerate() {
                let center = rows * sides + end;
                let coords = cap(mesh, first, sides, center, if end == 0 { -1. } else { 1. })?;
                for j in 0..sides {
                    let k = (j + 1) % sides;
                    let (a, b) = if end == 0 { (k, j) } else { (j, k) };
                    emit(
                        [center, first + a, first + b],
                        [Vec2::ZERO, coords[a], coords[b]],
                    )?;
                }
            }
        }
        let report = json!({
            "sides":sides, "rows":rows,"wrapped":wrapped,"looped":looped,"caps":caps,
            "length_mm":length[bands],
            "min_width_mm":widths.iter().copied().fold(f64::INFINITY,f64::min),
            "max_width_mm":widths.iter().copied().fold(0.,f64::max),
            "seamless":tile.is_some(),"wrapped_width_mm":width_target,"wrapped_length_mm":length_target,
        });
        Ok(Self {
            uv,
            side_faces: bands * cells * 2,
            report,
        })
    }
    pub(super) fn project(&self, index: usize) -> ([Vec2; 3], u8) {
        (self.uv[index], u8::from(index >= self.side_faces))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Mapping, Mode, map};
    use crate::surface::{Loft, Sweep};
    use glam::{Vec2, Vec3};

    fn sweep(closed: bool) -> Sweep {
        Sweep {
            name: "coil".into(),
            color: Vec3::ONE,
            segments: 8,
            steps: 3,
            up: Vec3::Z,
            closed,
            path: vec![
                [0., 0., 0., 0.8, 0.6],
                [10., 0., 0., 0.7, 0.5],
                [13., 14., 0., 0.6, 0.4],
                [0., 15., 0., 0.3, 0.15],
            ],
        }
    }

    fn spec() -> Mapping {
        serde_json::from_str(r#"{"mode":"flow"}"#).unwrap()
    }

    #[test]
    fn bent_taper_has_physical_distances_and_two_cap_charts() {
        let mut m = sweep(false).build().unwrap();
        for p in &mut m.p {
            p.y *= 2.;
        }
        let out = map(&m, &spec(), None, Vec2::ONE).unwrap();
        assert_eq!(out.report["flow"]["rows"], 10);
        assert_eq!(out.report["flow"]["sides"], 8);
        assert_eq!(out.report["seam_edges"], 9 + 16);
        assert_eq!(out.report["unexpected_seams"], 0);
        assert_eq!(out.report["singular_triangles"], 0);
        assert_eq!(out.report["negative_uv_triangles"], 0);
        assert_eq!(out.report["fallback_tangents"], 0);
        let mut length = 0.;
        for row in 0..9 {
            let mut width = 0.;
            for j in 0..8 {
                let i = row * 8 + j;
                let [a, b, c] = out.mesh.f[2 * i].map(|k| out.uv[k as usize]);
                assert!((a.x - width).abs() < 1e-5);
                assert!((a.y - length).abs() < 1e-4 && c.y > a.y);
                width += m.p[i].distance(m.p[row * 8 + (j + 1) % 8]);
                assert!((b.x - width).abs() < 1e-5);
            }
            length += (0..8)
                .map(|j| m.p[row * 8 + j].distance(m.p[row * 8 + j + 8]))
                .sum::<f32>()
                / 8.;
        }
        assert!((length as f64 - out.report["flow"]["length_mm"].as_f64().unwrap()).abs() < 1e-4);
        for p in &mut m.p {
            p.x = -p.x;
        }
        for f in &mut m.f {
            f.swap(0, 1);
        }
        let reflected = map(&m, &spec(), None, Vec2::ONE).unwrap();
        assert_eq!(reflected.report["negative_uv_triangles"], m.f.len());
        assert_eq!(reflected.report["singular_triangles"], 0);
        for (&face, &mirror) in out.mesh.f.iter().zip(&reflected.mesh.f) {
            let mut expected = face.map(|id| out.uv[id as usize]);
            expected.swap(0, 1);
            assert_eq!(expected, mirror.map(|id| reflected.uv[id as usize]));
        }
    }

    #[test]
    fn closed_loop_keeps_repeat_phase_on_both_cuts() {
        let m = sweep(true).build().unwrap();
        let mut mapping = Mapping {
            seamless: true,
            rotation_deg: -90.,
            offset_mm: Vec2::new(1., 2.),
            ..spec()
        };
        let tile = Vec2::new(3., 2.);
        let out = map(&m, &mapping, None, tile).unwrap();
        assert_eq!(out.report["seam_edges"], 12 + 8);
        assert_eq!(out.report["unexpected_seams"], 0);
        assert_eq!(out.report["singular_triangles"], 0);
        for (f, g) in m.f.iter().zip(&out.mesh.f) {
            for (&i, &j) in f.iter().zip(g) {
                let d = out.uv[i as usize] - out.uv[j as usize];
                assert!(d.distance(d.round()) < 1e-5);
                assert_eq!(out.tangents[i as usize], out.tangents[j as usize]);
            }
        }
        mapping.rotation_deg = 25.;
        assert!(map(&m, &mapping, None, tile).is_err());
        mapping.mode = Mode::Box;
        assert!(map(&m, &mapping, None, tile).is_err());
    }

    #[test]
    fn open_loft_has_no_cuts_and_rejects_stale_topology() {
        let mut m = Loft {
            name: "ribbon".into(),
            rows: vec![
                vec![Vec3::ZERO, Vec3::X, Vec3::X * 3.],
                vec![Vec3::Y, Vec3::Y + Vec3::X, Vec3::Y + Vec3::X * 3.],
            ],
            steps: 1,
            around: 1,
            closed: false,
            flip: true,
            caps: false,
            color: Vec3::ONE,
        }
        .build()
        .unwrap();
        let out = map(&m, &spec(), None, Vec2::ONE).unwrap();
        assert_eq!(out.report["seam_edges"], 0);
        assert_eq!(out.uv[5], Vec2::new(3., 1.));
        m.f[2][0] = 0;
        assert!(map(&m, &spec(), None, Vec2::ONE).is_err());
    }
}
