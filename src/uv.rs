use crate::{mesh::Mesh, settle::pattern::PanelUv};
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    f32::consts::{PI, TAU},
};

#[path = "flow.rs"]
pub(crate) mod flow;
#[path = "relax.rs"]
mod relax;

pub(crate) const MAX_DENSITY_RATIO: f64 = 2.;

#[derive(
    schemars::JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Box,
    Planar,
    Cylindrical,
    Flow,
    Panel,
}

#[derive(
    schemars::JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Axis {
    X,
    #[default]
    Y,
    Z,
}

#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Mapping {
    pub mode: Mode,
    pub axis: Axis,
    pub rotation_deg: f32,
    #[schemars(with = "[f32; 2]")]
    pub offset_mm: Vec2,
    #[schemars(with = "Option<[f32; 3]>")]
    pub center_mm: Option<Vec3>,
    pub radius_mm: Option<f32>,
    pub seamless: bool,
    pub density_limit: Option<f64>,
    pub relax_boundary: Option<bool>,
}

pub(crate) struct Mapped {
    pub mesh: Mesh,
    pub uv: Vec<Vec2>,
    pub tangents: Vec<Vec4>,
    pub normals: Vec<Vec3>,
    pub report: Value,
}

impl Axis {
    fn frame(self) -> [Vec3; 3] {
        match self {
            Self::X => [-Vec3::Z, Vec3::Y, Vec3::X],
            Self::Y => [Vec3::X, -Vec3::Z, Vec3::Y],
            Self::Z => [Vec3::X, Vec3::Y, Vec3::Z],
        }
    }
}

struct Projector<'a> {
    mapping: &'a Mapping,
    flat: &'a [[Vec2; 3]],
    flow: Option<flow::Flow>,
    origin: Vec3,
    radius: f32,
    rotation: Vec2,
}

impl<'a> Projector<'a> {
    fn new(
        mesh: &Mesh,
        mapping: &'a Mapping,
        panels: Option<&'a PanelUv>,
        tile: Vec2,
    ) -> Result<Self> {
        ensure!(
            mapping.rotation_deg.is_finite()
                && mapping.offset_mm.is_finite()
                && mapping.center_mm.is_none_or(Vec3::is_finite)
                && mapping.radius_mm.is_none_or(|r| r.is_finite() && r > 0.),
            "mapping requires finite coordinates and a positive radius_mm"
        );
        ensure!(
            !mapping.seamless || mapping.mode == Mode::Flow,
            "seamless requires flow mapping"
        );
        let mut rotation = Vec2::from_angle(mapping.rotation_deg.to_radians());
        let flow = if mapping.mode == Mode::Flow {
            if mapping.seamless {
                ensure!(
                    mapping.rotation_deg % 90. == 0.,
                    "seamless flow requires rotation_deg in quarter turns"
                );
                rotation = [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y]
                    [((mapping.rotation_deg / 90.).rem_euclid(4.)) as usize % 4];
            }
            Some(flow::Flow::new(
                mesh,
                mapping.seamless.then_some(if rotation.x == 0. {
                    Vec2::new(tile.y, tile.x)
                } else {
                    tile
                }),
            )?)
        } else {
            None
        };
        let flat = if mapping.mode == Mode::Panel {
            let panels = panels.context("panel mapping requires flat pattern coordinates")?;
            ensure!(
                panels.coords.len() == mesh.f.len(),
                "panel coordinates do not match mesh topology"
            );
            &panels.coords[..]
        } else {
            &[]
        };
        let cylinder = mapping.mode == Mode::Cylindrical;
        let origin = mapping.center_mm.unwrap_or_else(|| {
            if cylinder {
                let [a, b] = mesh.bounds();
                a.midpoint(b)
            } else {
                Vec3::ZERO
            }
        });
        let radius = if cylinder {
            let [u, v, _] = mapping.axis.frame();
            let r = mapping.radius_mm.unwrap_or_else(|| {
                mesh.p
                    .iter()
                    .map(|&point| {
                        let p = point - origin;
                        p.dot(u).hypot(p.dot(v))
                    })
                    .fold(0., f32::max)
            });
            ensure!(
                r.is_finite() && r > 0.,
                "zero or invalid cylindrical radius"
            );
            r
        } else {
            0.
        };
        Ok(Self {
            mapping,
            flat,
            origin,
            radius,
            rotation,
            flow,
        })
    }

    fn project(&self, index: usize, positions: [Vec3; 3], normal: Vec3) -> ([Vec2; 3], u8) {
        let points = positions.map(|p| p - self.origin);
        let [u, v, axis] = self.mapping.axis.frame();
        match self.mapping.mode {
            Mode::Panel => (self.flat[index], 0),
            Mode::Flow => self.flow.as_ref().unwrap().project(index),
            Mode::Planar => (points.map(|p| Vec2::new(p.dot(u), -p.dot(v))), 0),
            Mode::Box => {
                let n = normal.abs();
                let (face, a, b) = if n.x >= n.y && n.x >= n.z {
                    if normal.x < 0. {
                        (1, Vec3::Z, -Vec3::Y)
                    } else {
                        (2, -Vec3::Z, -Vec3::Y)
                    }
                } else if n.y >= n.z {
                    if normal.y < 0. {
                        (3, Vec3::X, -Vec3::Z)
                    } else {
                        (4, Vec3::X, Vec3::Z)
                    }
                } else if normal.z < 0. {
                    (5, -Vec3::X, -Vec3::Y)
                } else {
                    (6, Vec3::X, -Vec3::Y)
                };
                (points.map(|p| Vec2::new(p.dot(a), p.dot(b))), face)
            }
            Mode::Cylindrical => {
                let mut angles = points.map(|p| p.dot(u).atan2(-p.dot(v)));
                let poles = points.map(|p| p.dot(u).hypot(p.dot(v)) <= self.radius * 1e-6);
                let mut low = PI;
                let mut high = -PI;
                for i in 0..3 {
                    if !poles[i] {
                        low = low.min(angles[i]);
                        high = high.max(angles[i]);
                    }
                }
                if high - low > PI {
                    for angle in &mut angles {
                        if *angle < 0. {
                            *angle += TAU;
                        }
                    }
                }
                for i in 0..3 {
                    if poles[i] {
                        angles[i] = (angles[(i + 1) % 3] + angles[(i + 2) % 3]) * 0.5;
                    }
                }
                (
                    std::array::from_fn(|i| {
                        Vec2::new(angles[i] * self.radius, -points[i].dot(axis))
                    }),
                    0,
                )
            }
        }
    }
}

#[derive(Default)]
struct Metrics {
    area: f64,
    flat_area: f64,
    measured: usize,
    min_stretch: f64,
    max_stretch: f64,
    max_anisotropy: f64,
    worst_face: usize,
    mirrored: usize,
    singular: usize,
    degenerate: usize,
}

impl Metrics {
    fn measure(&mut self, id: usize, edges: [Vec3; 2], uv: [Vec2; 3]) {
        let [a, b] = edges.map(|v| v.as_dvec3());
        let area = a.cross(b).length();
        if area == 0. {
            self.degenerate += 1;
            return;
        }
        let [p, q, r] = uv.map(|v| v.as_dvec2());
        let (du, dv) = (q - p, r - p);
        let flat_area = du.perp_dot(dv);
        self.area += area;
        self.flat_area += flat_area.abs();
        if flat_area.abs() <= 1e-10 * du.length() * dv.length() {
            self.singular += 1;
            return;
        }
        if flat_area < 0. {
            self.mirrored += 1;
        }
        let l = a.length();
        let x = du / l;
        let y = (dv * l - x * a.dot(b)) / area;
        let trace = x.length_squared() + y.length_squared();
        let det = flat_area.abs() / area;
        let max = ((trace + (trace * trace - 4. * det * det).max(0.).sqrt()) * 0.5).sqrt();
        let min = det / max;
        if self.measured == 0 || min < self.min_stretch {
            self.min_stretch = min;
        }
        self.measured += 1;
        self.max_stretch = self.max_stretch.max(max);
        if max / min > self.max_anisotropy {
            self.max_anisotropy = max / min;
            self.worst_face = id;
        }
    }
}

#[derive(Copy, Clone, Default)]
struct Corner {
    chart: u8,
    sign: i8,
    next: Option<u32>,
}

struct Output {
    mesh: Mesh,
    normals: Vec<Vec3>,
    uv: Vec<Vec2>,
    corners: Vec<Corner>,
    tangent: Vec<Vec3>,
    bitangent: Vec<Vec3>,
}

impl Output {
    fn new(mesh: &Mesh) -> Self {
        let n = mesh.p.len();
        Self {
            mesh: mesh.clone(),
            normals: mesh.shading_normals(),
            uv: vec![Vec2::NAN; n],
            corners: vec![Corner::default(); n],
            tangent: vec![Vec3::ZERO; n],
            bitangent: vec![Vec3::ZERO; n],
        }
    }

    fn vertex(&mut self, src: u32, uv: Vec2, chart: u8, sign: i8) -> Result<u32> {
        let mut i = src as usize;
        loop {
            let c = &mut self.corners[i];
            if self.uv[i].is_nan() {
                self.uv[i] = uv;
                c.chart = chart;
                c.sign = sign;
                return Ok(src);
            }
            if self.uv[i] == uv && c.chart == chart && (c.sign == sign || c.sign == 0 || sign == 0)
            {
                if c.sign == 0 {
                    c.sign = sign;
                }
                return Ok(i as u32);
            }
            if let Some(j) = c.next {
                i = j as usize;
            } else {
                break;
            }
        }
        let id = u32::try_from(self.uv.len()).context("UV seams exceed the index range")?;
        self.corners[i].next = Some(id);
        self.corners.push(Corner {
            chart,
            sign,
            next: None,
        });
        let old = src as usize;
        self.mesh.p.push(self.mesh.p[old]);
        self.mesh.colors.push(self.mesh.colors[old]);
        if !self.mesh.mask.is_empty() {
            self.mesh.mask.push(self.mesh.mask[old]);
        }
        self.normals.push(self.normals[old]);
        self.uv.push(uv);
        self.tangent.push(Vec3::ZERO);
        self.bitangent.push(Vec3::ZERO);
        Ok(id)
    }

    fn share_flow_frames(&mut self, source_count: usize) {
        for source in 0..source_count {
            if self.corners[source].next.is_none() {
                continue;
            }
            let side =
                std::iter::successors(Some(source), |&i| self.corners[i].next.map(|j| j as usize))
                    .filter(|&i| self.corners[i].chart == 0);
            let t = side.clone().map(|i| self.tangent[i]).sum::<Vec3>();
            let b = side.clone().map(|i| self.bitangent[i]).sum::<Vec3>();
            for i in side {
                self.tangent[i] = t;
                self.bitangent[i] = b;
            }
        }
    }

    fn seam_counts(
        &self,
        mesh: &Mesh,
        mode: Mode,
        panels: Option<&PanelUv>,
    ) -> (usize, usize, usize) {
        if self.mesh.p.len() == mesh.p.len() {
            return (0, 0, 0);
        }
        let mut seen = HashMap::new();
        let mut count = 0;
        let mut tangent_only = 0;
        let mut unexpected = 0;
        for (&source, &mapped) in mesh.f.iter().zip(&self.mesh.f) {
            for (mut i, mut j) in [(0, 1), (1, 2), (2, 0)] {
                if source[i] > source[j] {
                    std::mem::swap(&mut i, &mut j);
                }
                if self.corners[source[i] as usize].next.is_none()
                    && self.corners[source[j] as usize].next.is_none()
                {
                    continue;
                }
                let edge = [source[i], source[j]];
                let new = [mapped[i], mapped[j]];
                if let Some(old) = seen.insert(edge, new)
                    && old != new
                {
                    count += 1;
                    let mirrored = (0..2).any(|k| {
                        let a = old[k] as usize;
                        let b = new[k] as usize;
                        old[k] != new[k]
                            && self.uv[a] == self.uv[b]
                            && self.corners[a].chart == self.corners[b].chart
                    });
                    if mirrored
                        && (0..2).all(|k| self.uv[old[k] as usize] == self.uv[new[k] as usize])
                    {
                        tangent_only += 1;
                    }
                    let unexpected_split = match mode {
                        Mode::Panel => !panels.is_some_and(|p| {
                            edge.into_iter()
                                .all(|i| p.seam_mm.get(i as usize) == Some(&0.))
                        }),
                        Mode::Planar => true,
                        Mode::Box | Mode::Cylindrical | Mode::Flow => mirrored,
                    };
                    if unexpected_split {
                        unexpected += 1;
                    }
                }
            }
        }
        (count, tangent_only, unexpected)
    }
}

pub(crate) fn map(
    mesh: &Mesh,
    mapping: &Mapping,
    panels: Option<&PanelUv>,
    tile_mm: Vec2,
) -> Result<Mapped> {
    mesh.check()?;
    ensure!(
        mesh.mask.is_empty() || mesh.mask.len() == mesh.p.len(),
        "invalid vertex mask"
    );
    ensure!(
        mesh.f
            .iter()
            .flatten()
            .all(|&i| (i as usize) < mesh.p.len()),
        "invalid mesh index"
    );
    ensure!(
        tile_mm.is_finite() && tile_mm.min_element() > 0.,
        "tile_mm must be finite and positive"
    );
    let mut projector = Projector::new(mesh, mapping, panels, tile_mm)?;
    let adjusted;
    let mut relaxation = None;
    ensure!(
        mapping.mode == Mode::Panel
            || (mapping.relax_boundary.is_none() && mapping.density_limit.is_none()),
        "density_limit and relax_boundary require panel mapping"
    );
    if mapping.mode == Mode::Panel {
        let limit = mapping.density_limit.unwrap_or(MAX_DENSITY_RATIO * 0.99);
        ensure!(
            limit.is_finite() && limit > 1.,
            "density_limit must be a finite ratio greater than one"
        );
        let (coords, stats) = relax::apply(
            mesh,
            panels.unwrap(),
            limit,
            mapping.relax_boundary.unwrap_or(true),
        )?;
        adjusted = coords;
        projector.flat = &adjusted;
        relaxation = Some(stats);
    }
    let mut stats = Metrics::default();
    let rendered = mesh.render_split();
    let mut out = Output::new(&rendered);
    for (id, &face) in mesh.f.iter().enumerate() {
        let pos = face.map(|i| mesh.p[i as usize]);
        let [a, b, c] = pos;
        let edges = [b - a, c - a];
        let normal = edges[0].cross(edges[1]);
        let (flat, chart) = projector.project(id, pos, normal);
        let uv = flat.map(|p| (projector.rotation.rotate(p) + mapping.offset_mm) / tile_mm);
        ensure!(
            uv.iter().all(|p| p.is_finite()),
            "non-finite UV at triangle {id}"
        );
        stats.measure(id, edges, flat);
        let du = uv[1] - uv[0];
        let dv = uv[2] - uv[0];
        let det = du.perp_dot(dv);
        let sign = if det > 0. {
            1
        } else if det < 0. {
            -1
        } else {
            0
        };
        let mut indices = [0; 3];
        for i in 0..3 {
            indices[i] = out.vertex(rendered.f[id][i], uv[i], chart, sign)?;
        }
        out.mesh.f[id] = indices;
        if sign != 0 {
            let weight = normal.length() * sign as f32;
            let t = (edges[0] * dv.y - edges[1] * du.y).normalize_or_zero() * weight;
            let b = (edges[1] * du.x - edges[0] * dv.x).normalize_or_zero() * weight;
            for i in indices {
                out.tangent[i as usize] += t;
                out.bitangent[i as usize] += b;
            }
        }
    }
    let (seam_edges, tangent_only_seams, unexpected_seams) =
        out.seam_counts(mesh, mapping.mode, panels);
    if mapping.seamless {
        out.share_flow_frames(mesh.p.len());
    }
    let mut fallback = 0;
    let mut unused = 0;
    let mut tangents = Vec::with_capacity(out.uv.len());
    for (i, uv) in out.uv.iter_mut().enumerate() {
        if uv.is_nan() {
            *uv = Vec2::ZERO;
            unused += 1;
        }
        let n = if out.normals[i].is_finite() && out.normals[i] != Vec3::ZERO {
            out.normals[i]
        } else {
            Vec3::Z
        };
        out.normals[i] = n;
        let raw = out.tangent[i];
        let tangent = n.cross(raw).cross(n).try_normalize().unwrap_or_else(|| {
            fallback += 1;
            n.any_orthonormal_vector()
        });
        let sign = if n.cross(tangent).dot(out.bitangent[i]) < 0. {
            -1.
        } else {
            1.
        };
        tangents.push(tangent.extend(sign));
    }
    let mut report = json!({
        "mode":mapping.mode, "tile_mm":tile_mm,
        "panels":panels.filter(|_| mapping.mode==Mode::Panel).map(|p| p.panels),
        "radius_mm":(mapping.mode==Mode::Cylindrical).then_some(projector.radius),
        "vertices":out.uv.len(),"triangles":mesh.f.len(),
        "seam_splits":out.uv.len()-mesh.p.len(),"seam_edges":seam_edges,
        "tangent_only_seams":tangent_only_seams,
        "unexpected_seams":unexpected_seams,"unused_vertices":unused,
        "singular_triangles":stats.singular,"degenerate_triangles":stats.degenerate,
        "negative_uv_triangles":stats.mirrored,"fallback_tangents":fallback,
        "min_stretch":stats.min_stretch,"max_stretch":stats.max_stretch,
        "max_anisotropy":stats.max_anisotropy,
        "worst_triangle":(stats.measured>0).then_some(stats.worst_face),
        "area_ratio":if stats.area>0. {stats.flat_area/stats.area} else {0.}
    });
    if let Some(stats) = relaxation {
        report["relaxation"] = stats;
    }
    if let Some(flow) = projector.flow {
        report["flow"] = flow.report;
    }
    Ok(Mapped {
        mesh: out.mesh,
        uv: out.uv,
        tangents,
        normals: out.normals,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(p: Vec<Vec3>, f: Vec<[u32; 3]>) -> Mesh {
        Mesh {
            colors: vec![Vec3::splat(0.35); p.len()],
            mask: vec![0.3; p.len()],
            p,
            f,
            ..Default::default()
        }
    }

    fn quad() -> Mesh {
        mesh(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X + Vec3::Y],
            vec![[0, 1, 2], [1, 3, 2]],
        )
    }

    fn assert_frames(m: &Mapped) {
        for (&n, &t) in m.normals.iter().zip(&m.tangents) {
            assert!((n.length() - 1.).abs() < 2e-5);
            assert!(t.w.abs() == 1.);
            assert!(n.dot(t.truncate()).abs() < 2e-5);
            assert!((t.truncate().length() - 1.).abs() < 2e-5);
        }
    }

    #[test]
    fn flat_scale_offset_rotation_and_handedness() {
        let spec: Mapping = serde_json::from_str(
            r#"{"mode":"planar","axis":"z","offset_mm":[4,8],"rotation_deg":90}"#,
        )
        .unwrap();
        let out = map(&quad(), &spec, None, Vec2::new(2., 4.)).unwrap();
        assert_eq!(out.uv.len(), 4);
        assert!(out.uv[1].distance(Vec2::new(2., 2.25)) < 1e-6);
        assert!(out.uv[2].distance(Vec2::new(2.5, 2.)) < 1e-6);
        assert!(out.tangents[0].distance(Vec3::Y.extend(-1.)) < 1e-5);
        assert_eq!(out.report["seam_edges"], 0);
        assert_eq!(out.report["area_ratio"], 1.);
        assert_frames(&out);
    }

    #[test]
    fn box_splits_faces_but_preserves_smooth_normals() {
        let m = mesh(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            vec![[0, 1, 2], [0, 3, 1]],
        );
        let out = map(&m, &Mapping::default(), None, Vec2::ONE).unwrap();
        assert_eq!(out.uv.len(), 6);
        assert_eq!(out.report["seam_edges"], 1);
        assert_eq!(out.report["unexpected_seams"], 0);
        let n = m.normals();
        for (f, g) in m.f.iter().zip(&out.mesh.f) {
            for (&source, &v) in f.iter().zip(g) {
                assert!(n[source as usize].distance(out.normals[v as usize]) < 1e-6);
                assert_eq!(m.colors[source as usize], out.mesh.colors[v as usize]);
                assert_eq!(m.mask[source as usize], out.mesh.mask[v as usize]);
            }
        }
        assert_frames(&out);
    }

    #[test]
    fn cylindrical_seam_unwraps_locally_in_physical_units() {
        let ring = [Vec3::Z, Vec3::X, -Vec3::Z, -Vec3::X];
        let p = ring
            .iter()
            .copied()
            .chain(ring.iter().map(|v| *v + Vec3::Y))
            .collect();
        let f = (0..4)
            .flat_map(|i| {
                let j = (i + 1) % 4;
                [[i, j, i + 4], [j, j + 4, i + 4]]
            })
            .collect();
        let m = mesh(p, f);
        let spec = Mapping {
            mode: Mode::Cylindrical,
            radius_mm: Some(2.),
            ..Default::default()
        };
        let out = map(&m, &spec, None, Vec2::new(2. * TAU, 1.)).unwrap();
        assert_eq!(out.report["seam_edges"], 1);
        assert_eq!(out.report["seam_splits"], 2);
        for tri in &out.mesh.f {
            let u = tri.map(|k| out.uv[k as usize].x);
            let span = u.into_iter().fold(f32::NEG_INFINITY, f32::max)
                - u.into_iter().fold(f32::INFINITY, f32::min);
            assert!((span - 0.25).abs() < 1e-5);
        }
        assert_frames(&out);
    }

    #[test]
    fn panel_reports_unmarked_uv_breaks_and_stretch() {
        let spec = Mapping {
            mode: Mode::Panel,
            ..Default::default()
        };
        let x = Vec2::X * 2.;
        let y = Vec2::Y;
        let mut panels = PanelUv {
            coords: vec![[Vec2::ZERO, x, y], [x, x + y, y]],
            seam_mm: vec![f32::INFINITY; 4],
            panels: 2,
        };
        let continuous = map(&quad(), &spec, Some(&panels), Vec2::ONE).unwrap();
        assert_eq!(continuous.uv.len(), 4);
        assert_eq!(continuous.tangents[0].w, 1.);
        assert!((continuous.report["max_stretch"].as_f64().unwrap() - 2.).abs() < 1e-6);
        assert!((continuous.report["max_anisotropy"].as_f64().unwrap() - 2.).abs() < 1e-6);
        panels.coords[1] = panels.coords[1].map(|p| p + Vec2::splat(5.));
        let split = map(&quad(), &spec, Some(&panels), Vec2::ONE).unwrap();
        assert_eq!(split.report["seam_splits"], 2);
        assert_eq!(split.report["unexpected_seams"], 1);
        panels.seam_mm[1] = 0.;
        panels.seam_mm[2] = 0.;
        let sewn = map(&quad(), &spec, Some(&panels), Vec2::ONE).unwrap();
        assert_eq!(sewn.report["unexpected_seams"], 0);
        assert_frames(&sewn);
    }

    #[test]
    fn mirrored_panel_boundary_separates_handedness() {
        let m = quad();
        let spec = Mapping {
            mode: Mode::Panel,
            ..Default::default()
        };
        let mut panels = PanelUv {
            coords: vec![
                [Vec2::ZERO, Vec2::X, Vec2::Y],
                [Vec2::X, Vec2::ZERO, Vec2::Y],
            ],
            seam_mm: vec![1., 0., 0., 1.],
            panels: 2,
        };
        let out = map(&m, &spec, Some(&panels), Vec2::ONE).unwrap();
        assert_eq!(out.report["seam_splits"], 2);
        assert_eq!(out.report["tangent_only_seams"], 1);
        assert_eq!(out.report["unexpected_seams"], 0);
        panels.seam_mm[1] = 1.;
        let unsewn = map(&m, &spec, Some(&panels), Vec2::ONE).unwrap();
        assert_eq!(unsewn.report["unexpected_seams"], 1);
        assert_eq!(out.uv, unsewn.uv);
        assert_eq!(out.tangents, unsewn.tangents);
        for (face, sign) in out.mesh.f.iter().zip([1., -1.]) {
            assert!(face.iter().all(|&id| out.tangents[id as usize].w == sign));
        }
        assert_frames(&out);
    }

    #[test]
    fn collapsed_projection_keeps_finite_fallback_frames() {
        let m = quad();
        let spec = Mapping {
            mode: Mode::Planar,
            ..Default::default()
        };
        let out = map(&m, &spec, None, Vec2::ONE).unwrap();
        assert_eq!(out.report["singular_triangles"], 2);
        assert_eq!(out.report["fallback_tangents"], 4);
        assert_frames(&out);
        assert!(map(&m, &spec, None, Vec2::ZERO).is_err());
        assert!(
            map(
                &m,
                &Mapping {
                    mode: Mode::Panel,
                    ..spec
                },
                None,
                Vec2::ONE
            )
            .is_err()
        );
        assert!(
            map(
                &m,
                &Mapping {
                    radius_mm: Some(-1.),
                    ..spec
                },
                None,
                Vec2::ONE
            )
            .is_err()
        );
    }
}
