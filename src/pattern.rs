use super::*;
use glam::DVec2;

#[path = "attachment.rs"]
mod attachment;
#[path = "panel_uv.rs"]
mod panel_uv;

pub(crate) struct PanelUv {
    pub coords: Vec<[glam::Vec2; 3]>,
    pub seam_mm: Vec<f32>,
    pub panels: usize,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    pub(crate) name: String,
    panels: Vec<Panel>,
    #[serde(default)]
    seams: Vec<Seam>,
    #[serde(default)]
    obstacles: Vec<Obstacle>,
    #[serde(default)]
    solver: serde_json::Map<String, Value>,
    #[serde(default)]
    pub(crate) subdivide: usize,
    #[serde(default = "crate::collider::Smoothing::default_relaxation")]
    contact_relaxation: Option<crate::collider::Smoothing>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Panel {
    name: String,
    #[schemars(with = "Vec<[f64; 2]>")]
    flat: Vec<DVec2>,
    #[schemars(with = "Vec<[f64; 3]>")]
    placed: Vec<DVec3>,
    triangles: Vec<[usize; 3]>,
    #[serde(default)]
    pins: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    elastic: Vec<Elastic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bending: Vec<Bending>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<attachment::Attachment>,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
    #[serde(default)]
    #[schemars(with = "Vec<[f32; 3]>")]
    colors: Vec<Vec3>,
    warp: Option<f64>,
    weft: Option<f64>,
    bias: Option<f64>,
    bend: Option<f64>,
    density: Option<f64>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bending {
    nodes: Vec<usize>,
    compliance: f64,
}
#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Elastic {
    nodes: Vec<usize>,
    #[schemars(with = "Option<[f64; 2]>")]
    axis: Option<DVec2>,
    scale: f64,
    compliance: f64,
}

#[derive(Clone, Copy)]
struct Stretch {
    axis: DVec2,
    scale: f64,
    compliance: f64,
}
impl Stretch {
    fn edge(self, d: DVec2, base: f64) -> (f64, f64) {
        let along = self.axis.dot(d);
        let ratio = along.powi(2) / d.length_squared();
        let rest = d + self.axis * (along * (self.scale - 1.));
        (
            rest.length(),
            base + (self.compliance - base) * ratio.clamp(0., 1.),
        )
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seam {
    a: String,
    b: String,
    left: Vec<usize>,
    right: Vec<usize>,
}

struct Layout {
    ids: BTreeMap<String, Vec<usize>>,
    colors: Vec<Vec3>,
    solver: Settle,
    mismatch: f64,
    attachments: BTreeMap<String, Value>,
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}
impl Panel {
    fn stitch_edges(
        &self,
        offset: usize,
        edges: &mut BTreeMap<(usize, usize), usize>,
    ) -> Result<()> {
        let n = self.flat.len();
        ensure!(
            !self.name.is_empty()
                && n >= 3
                && self.placed.len() == n
                && (self.colors.is_empty() || self.colors.len() == n)
                && !self.triangles.is_empty(),
            "invalid panel data"
        );
        ensure!(
            self.flat.iter().all(|p| p.is_finite()) && self.placed.iter().all(|p| p.is_finite()),
            "nonfinite coordinates"
        );
        ensure!(
            self.pins.iter().all(|&i| i < n)
                && self.pins.iter().collect::<BTreeSet<_>>().len() == self.pins.len(),
            "invalid or duplicate pin"
        );
        ensure!(
            [self.warp, self.weft, self.bias, self.bend, self.density]
                .into_iter()
                .flatten()
                .all(|x| x.is_finite() && x >= 0.)
                && self.density != Some(0.),
            "invalid material"
        );
        let mut used = vec![false; n];
        for &tri in &self.triangles {
            ensure!(tri.iter().all(|&i| i < n), "invalid indices {tri:?}");
            let [a, b, c] = tri.map(|i| self.flat[i]);
            ensure!(
                (b - a).perp_dot(c - a).abs() > 1e-10,
                "collapsed flat triangle {tri:?}"
            );
            for j in 0..3 {
                used[tri[j]] = true;
                *edges
                    .entry(edge(offset + tri[j], offset + tri[(j + 1) % 3]))
                    .or_default() += 1;
            }
        }
        ensure!(used.into_iter().all(|x| x), "unreferenced panel node");
        Ok(())
    }
    fn material(&self, s: &mut Settle, ids: &[usize]) -> Result<()> {
        let mut regions = vec![None; ids.len()];
        for band in &self.elastic {
            ensure!(
                band.nodes.len() >= 2
                    && band.scale > 0.
                    && band.scale <= 1.
                    && band.compliance.is_finite()
                    && band.compliance >= 0.,
                "invalid elastic region"
            );
            let axis = band
                .axis
                .unwrap_or(DVec2::X)
                .try_normalize()
                .context("invalid elastic axis")?;
            for &i in &band.nodes {
                ensure!(
                    i < ids.len() && regions[i].is_none(),
                    "invalid or repeated elastic node {i}"
                );
                regions[i] = Some(Stretch {
                    axis,
                    scale: band.scale,
                    compliance: band.compliance,
                });
            }
        }
        let default_bend = self.bend.unwrap_or(s.bend);
        let mut bends = vec![None; ids.len()];
        for zone in &self.bending {
            ensure!(
                !zone.nodes.is_empty() && zone.compliance.is_finite() && zone.compliance >= 0.,
                "invalid bending region"
            );
            for &i in &zone.nodes {
                ensure!(
                    i < ids.len() && bends[i].is_none(),
                    "invalid or repeated bending node {i}"
                );
                bends[i] = Some(zone.compliance);
            }
        }
        let warp = self.warp.unwrap_or(s.stretch);
        let weft = self.weft.unwrap_or(s.stretch);
        let bias = self.bias.unwrap_or((warp + weft) * 0.5);
        for &t in &self.triangles {
            let uv = t.map(|i| self.flat[i]);
            let [a, b, c] = uv;
            let mass = (b - a).perp_dot(c - a).abs() * self.density.unwrap_or(s.density) / 6e6;
            let tri = t.map(|i| ids[i]);
            for i in tri {
                s.masses[i] += mass;
            }
            let delta = [b - a, c - b, a - c];
            let cut = delta.map(|d| d.length());
            let metrics = [0, 1, 2].map(|j| {
                let d = delta[j];
                let u = d.x * d.x / d.length_squared();
                let v = 1. - u;
                let base = weft * u * u + warp * v * v + 2. * bias * u * v;
                let at = |i: usize| regions[t[i]].map_or((cut[j], base), |band| band.edge(d, base));
                let (l0, c0) = at(j);
                let (l1, c1) = at((j + 1) % 3);
                ((l0 + l1) * 0.5, (c0 + c1) * 0.5)
            });
            ensure!(
                metrics
                    .iter()
                    .all(|(length, c)| length.is_finite() && *length > 0. && c.is_finite()),
                "invalid panel metric"
            );
            s.facets.push(Facet {
                cut,
                lengths: metrics.map(|m| m.0),
                compliance: metrics.map(|m| m.1),
                bend: if self.bending.is_empty() {
                    default_bend
                } else {
                    let [a, b, c] = t.map(|i| bends[i].unwrap_or(default_bend));
                    if a == b && b == c {
                        a
                    } else {
                        a / 3. + b / 3. + c / 3.
                    }
                },
            });
            s.triangles.push(tri);
        }
        Ok(())
    }
}
pub(crate) type DiagnosticFace<'a> = (&'a str, [usize; 3], [f64; 3]);

impl Pattern {
    pub(crate) fn diagnostic_faces(&self) -> Result<Vec<DiagnosticFace<'_>>> {
        let solver = self.layout()?.solver;
        let names = self
            .panels
            .iter()
            .flat_map(|p| std::iter::repeat_n(p.name.as_str(), p.triangles.len()));
        Ok(names
            .zip(solver.triangles)
            .zip(solver.facets)
            .map(|((panel, tri), facet)| (panel, tri, facet.lengths))
            .collect())
    }

    fn layout(&self) -> Result<Layout> {
        ensure!(
            !self.name.is_empty() && !self.panels.is_empty() && self.subdivide <= 3,
            "invalid name, panel count or subdivision level"
        );
        if let Some(settings) = &self.contact_relaxation {
            settings.validate()?;
        }
        for key in self.solver.keys() {
            ensure!(
                matches!(
                    key.as_str(),
                    "gravity"
                        | "dt"
                        | "steps"
                        | "iterations"
                        | "ramp"
                        | "relax"
                        | "damping"
                        | "max_error"
                        | "max_penetration"
                        | "max_speed"
                        | "contacts"
                        | "density"
                        | "stretch"
                        | "bend"
                ),
                "unsupported pattern solver setting {key}"
            );
        }
        let mut solver: Settle = serde_json::from_value(Value::Object(self.solver.clone()))?;
        let mut offsets = BTreeMap::new();
        let mut edges = BTreeMap::new();
        let mut n = 0;
        for p in &self.panels {
            ensure!(
                offsets.insert(&p.name, (n, p)).is_none(),
                "duplicate panel {}",
                p.name
            );
            p.stitch_edges(n, &mut edges)
                .with_context(|| format!("panel {}", p.name))?;
            n += p.flat.len();
        }
        let mut parent = (0..n).collect::<Vec<_>>();
        let mut mismatch = 0_f64;
        for seam in &self.seams {
            ensure!(
                seam.left.len() == seam.right.len() && seam.left.len() >= 2,
                "seam requires matching chains of at least two vertices"
            );
            let mut chain = |name: &String, indices: &[usize]| -> Result<(usize, Vec<f64>)> {
                let &(offset, p) = offsets
                    .get(name)
                    .with_context(|| format!("unknown panel {name}"))?;
                ensure!(
                    indices.iter().all(|&i| i < p.flat.len())
                        && indices.iter().collect::<BTreeSet<_>>().len() == indices.len(),
                    "invalid chain on {name}"
                );
                let mut lengths = vec![];
                for pair in indices.windows(2) {
                    ensure!(
                        edges.remove(&edge(offset + pair[0], offset + pair[1])) == Some(1),
                        "seam {name} {pair:?} needs an unused boundary edge"
                    );
                    lengths.push(p.flat[pair[0]].distance(p.flat[pair[1]]));
                }
                Ok((offset, lengths))
            };
            let (a, l) = chain(&seam.a, &seam.left)?;
            let (b, r) = chain(&seam.b, &seam.right)?;
            for (x, y) in l.iter().zip(r) {
                mismatch = mismatch.max((x - y).abs());
            }
            for (&i, &j) in seam.left.iter().zip(&seam.right) {
                let x = root(&mut parent, a + i);
                let y = root(&mut parent, b + j);
                parent[y] = x;
            }
        }
        let mut ids = BTreeMap::new();
        let mut compact = BTreeMap::new();
        let mut colors = vec![];
        let mut counts = vec![];
        let mut anchors = BTreeMap::new();
        for p in &self.panels {
            let offset = offsets[&p.name].0;
            let mut nodes = vec![];
            for (j, &pos) in p.placed.iter().enumerate() {
                let index = *compact
                    .entry(root(&mut parent, offset + j))
                    .or_insert_with(|| {
                        counts.push(0.);
                        colors.push(Vec3::ZERO);
                        solver.points.push(DVec3::ZERO);
                        solver.points.len() - 1
                    });
                nodes.push(index);
                solver.points[index] += pos;
                colors[index] += p.colors.get(j).copied().or(p.color).unwrap_or(CLAY);
                counts[index] += 1.;
            }
            for &i in &p.pins {
                let pos = p.placed[i];
                if let Some(old) = anchors.insert(nodes[i], pos) {
                    ensure!(
                        pos.distance(old) < 1e-4,
                        "conflicting pinned positions at {} node {i}",
                        p.name
                    );
                }
            }
            ids.insert(p.name.clone(), nodes);
        }
        for (i, &count) in counts.iter().enumerate() {
            solver.points[i] /= count;
            colors[i] /= count as f32;
        }
        for (i, pos) in anchors {
            solver.pins.push(i);
            solver.points[i] = pos;
        }
        solver.masses.resize(counts.len(), 0.);
        for p in &self.panels {
            p.material(&mut solver, &ids[&p.name])
                .with_context(|| format!("panel {}", p.name))?;
        }
        let attachments = attachment::apply(&self.panels, &ids, &mut solver)?;
        Ok(Layout {
            attachments,
            ids,
            colors,
            solver,
            mismatch,
        })
    }
    fn build(&self, parts: &Objects, positions: bool) -> Result<(Mesh, Value)> {
        let Layout {
            attachments,
            ids,
            solver,
            colors,
            mismatch,
        } = self.layout()?;
        let env = Environment::build(parts, &self.obstacles)?;
        let Outcome { x, mut report, .. } = solver.solve_in(&env)?;
        let mut mesh = Mesh {
            p: x.iter().map(|p| p.as_vec3()).collect(),
            f: solver
                .triangles
                .iter()
                .map(|t| t.map(|i| i as u32))
                .collect(),
            colors,
            mask: vec![0.; x.len()],
            ..Default::default()
        };
        let edge_splits = crate::subdivision::smooth(&mut mesh, self.subdivide)?;
        for &i in &solver.pins {
            mesh.p[i] = x[i].as_vec3();
        }
        if !self.obstacles.is_empty() {
            let mut y: Vec<_> = mesh.p.iter().map(|p| p.as_dvec3()).collect();
            let radii = vec![0.; y.len()];
            if self.subdivide > 0 {
                let mut w = vec![1.; y.len()];
                for &i in &solver.pins {
                    w[i] = 0.;
                }
                let initial = y.clone();
                for _ in 0..3 {
                    env.project(&mut y, &initial, &w, &radii, 0.);
                }
                if let Some(settings) = &self.contact_relaxation {
                    report["contact_relaxation"] =
                        settings.relax(&mesh, &mut y, &w, &env, &radii)?;
                }
                for (p, q) in mesh.p.iter_mut().zip(&y) {
                    *p = q.as_vec3();
                }
            }
            for (q, p) in y.iter_mut().zip(&mesh.p) {
                *q = p.as_dvec3();
            }
            let final_contacts = env.measure(&y, &radii);
            ensure!(
                solver
                    .max_penetration
                    .is_none_or(|tol| final_contacts["max_penetration_mm"]
                        .as_f64()
                        .unwrap_or_default()
                        <= tol),
                "smoothed surface penetration exceeds tolerance {final_contacts}"
            );
            report["surface_contacts"] = final_contacts;
        }
        mesh.check()?;
        crate::crossings::Guard::check_result(&mesh)?;
        for &t in &mesh.f {
            let [a, b, c] = t.map(|i| mesh.p[i as usize]);
            ensure!(
                (b - a).cross(c - a).length_squared() > 1e-16,
                "collapsed fabric triangle {t:?}"
            );
        }
        if !attachments.is_empty() {
            report["attachments"] = json!(attachments);
        }
        report["seams"] = json!(self.seams.len());
        report["max_seam_mismatch_mm"] = json!(mismatch);
        report["surface_vertices"] = json!(mesh.p.len());
        report["surface_triangles"] = json!(mesh.f.len());
        report["pinned_nodes"] = json!(solver.pins.len());
        let mut facets = solver.facets.iter();
        for p in &self.panels {
            let nodes = &ids[&p.name];
            let mut peak = 0_f64;
            let mut worst = [0; 2];
            for (t, facet) in p.triangles.iter().zip(facets.by_ref()) {
                for j in 0..3 {
                    let (a, b) = (t[j], t[(j + 1) % 3]);
                    let e = (x[nodes[a]].distance(x[nodes[b]]) / facet.lengths[j] - 1.).abs();
                    if e > peak {
                        peak = e;
                        worst = [a, b];
                    }
                }
            }
            report["panels"][&p.name] = json!({"max_strain":peak,"worst_edge":worst});
        }
        if positions {
            if !self.obstacles.is_empty() {
                report["clearance_mm"] = json!(
                    mesh.p[..x.len()]
                        .iter()
                        .map(|p| env.nearest_mm(p.as_dvec3()))
                        .collect::<Vec<_>>()
                );
            }
            report["edge_splits"] = json!(edge_splits);
            report["node_ids"] = json!(ids);
            report["positions_mm"] = json!(x);
            report["smooth_mm"] = json!(mesh.p);
            report["colors"] = json!(mesh.colors);
            report["triangles"] = json!(mesh.f);
        }
        Ok((mesh, report))
    }
    pub fn preview(&self, parts: &Objects, positions: bool) -> Result<Value> {
        Ok(self.build(parts, positions)?.1)
    }
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            !parts.contains_key(&self.name),
            "duplicate surface name {}",
            self.name
        );
        let (mesh, report) = self.build(parts, false)?;
        let summary = Deformation {
            max_error_mm: report["max_error_mm"].as_f64().unwrap_or_default(),
            max_move_mm: report["max_move_mm"].as_f64().unwrap_or_default() as f32,
            changed_vertices: mesh.p.len(),
            simulations: vec![report],
            ..Deformation::default()
        };
        parts.insert(self.name.clone(), mesh);
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canopy() -> Pattern {
        serde_json::from_str(include_str!("../examples/canopy.json")).unwrap()
    }

    #[test]
    fn independent_rest_and_grain_across_welds() {
        let mut pattern = canopy();
        pattern.panels[0].placed[0].x -= 13.;
        let layout = pattern.layout().unwrap();
        let s = layout.solver;
        assert_eq!(s.points.len(), 9);
        assert_eq!(layout.ids["west"][3], layout.ids["east"][2]);
        assert!((s.masses.iter().sum::<f64>() - 4096. * 0.32 / 1e6).abs() < 1e-12);
        let state = s.prepare().unwrap();
        assert_eq!(state.hinges.len(), 8);
        assert_eq!(state.distances[0].length, 32.);
        assert_eq!(state.distances[0].alpha, 4. * state.distances[2].alpha);
        assert!(state.hinges.iter().all(|h| h.angle == 0.));
    }

    #[test]
    fn bending_zones_change_only_local_hinges() {
        let mut p = canopy();
        let plain = p.layout().unwrap().solver;
        p.panels[0].bending = vec![Bending {
            nodes: vec![0, 1, 2],
            compliance: 0.1,
        }];
        let s = p.layout().unwrap().solver;
        assert_eq!(s.facets[0].bend, 0.1);
        assert!((s.facets[1].bend - (0.2 + s.bend) / 3.).abs() < 1e-12);
        assert_eq!(s.facets[3].bend, s.bend);
        assert_eq!(s.facets[4].bend, s.bend);
        assert_eq!(s.masses, plain.masses);
        for (a, b) in s.facets.iter().zip(&plain.facets) {
            assert_eq!(a.lengths, b.lengths);
            assert_eq!(a.compliance, b.compliance);
        }
        let state = s.prepare().unwrap();
        let hinge = &state.hinges[0];
        assert!(
            (hinge.alpha * s.dt * s.dt - (s.facets[0].bend + s.facets[1].bend) / 2.).abs() < 1e-12
        );
        for zone in [
            Bending {
                nodes: vec![],
                compliance: 1.,
            },
            Bending {
                nodes: vec![3],
                compliance: -1.,
            },
            Bending {
                nodes: vec![0],
                compliance: 1.,
            },
            Bending {
                nodes: vec![7],
                compliance: 1.,
            },
        ] {
            p.panels[0].bending.push(zone);
            assert!(p.layout().is_err());
            p.panels[0].bending.pop();
        }
    }

    #[test]
    fn elastic_contracts_in_material_space_without_world_anchors() {
        let mut pattern = canopy();
        pattern.obstacles.clear();
        pattern.solver.insert("gravity".into(), json!([0, 0, 0]));
        pattern.solver.insert("ramp".into(), json!(20));
        for p in &mut pattern.panels {
            p.elastic.push(Elastic {
                nodes: (0..6).collect(),
                axis: Some(DVec2::new(-4., 0.)),
                scale: 0.75,
                compliance: 0.0001,
            });
        }
        let layout = pattern.layout().unwrap();
        let s = layout.solver;
        let f = &s.facets[0];
        assert_eq!(f.cut[0], 32.);
        assert_eq!(f.lengths, [24., 40., 32.]);
        assert_eq!(f.compliance[2], 1e-5);
        assert!((f.compliance[0] - 0.0001).abs() < 1e-12);
        let result = s.solve().unwrap();
        assert!(s.pins.is_empty());
        assert!((result.x[0].distance(result.x[1]) - 24.).abs() < 0.1);
        for p in &mut pattern.panels {
            for v in &mut p.placed {
                *v += DVec3::new(10., -30., 2.);
            }
        }
        let shifted = pattern.layout().unwrap().solver.solve().unwrap();
        for (x, y) in result.x.into_iter().zip(&shifted.x) {
            assert!((*y - x).distance(DVec3::new(10., -30., 2.)) < 1e-6);
        }
    }

    #[test]
    fn elastic_blends_boundary_and_validates_indices() {
        let mut p = canopy();
        let band = || Elastic {
            nodes: vec![0, 2],
            axis: None,
            scale: 0.5,
            compliance: 0.1,
        };
        p.panels[0].elastic.push(band());
        assert_eq!(p.layout().unwrap().solver.facets[0].lengths[0], 24.);
        for extra in [
            band(),
            Elastic {
                nodes: vec![1, 8],
                ..band()
            },
            Elastic {
                nodes: vec![1, 3],
                scale: 0.,
                ..band()
            },
            Elastic {
                nodes: vec![1, 3],
                axis: Some(DVec2::ZERO),
                ..band()
            },
            Elastic {
                nodes: vec![1, 3],
                compliance: -1.,
                ..band()
            },
        ] {
            p.panels[0].elastic.push(extra);
            assert!(p.layout().is_err());
            p.panels[0].elastic.pop();
        }
    }

    #[test]
    fn invalid_patterns_fail_before_integration() {
        for case in 0..8 {
            let mut p = canopy();
            match case {
                0 => p.seams[0].left[1] = 800,
                1 => p.seams[0].left[1] = 2,
                2 => p.seams[0].left[0] = 3,
                3 => p.panels[0].density = Some(0.),
                4 => p.panels[0].flat[0] = DVec2::new(32., 0.),
                5 => p.panels[0].triangles[0][1] = 99,
                6 => {
                    p.panels[0].pins = vec![1];
                    p.panels[1].pins = vec![0];
                    p.panels[1].placed[0].x += 1.;
                }
                _ => {
                    p.solver.insert("points".into(), json!([]));
                }
            }
            assert!(p.layout().is_err(), "{case}");
        }
    }

    #[test]
    fn relaxation_is_automatic_only_where_applicable() {
        let mut p = canopy();
        assert!(p.contact_relaxation.is_some());
        assert!(p.layout().is_ok());
        p.subdivide = 0;
        assert!(p.layout().is_ok());
        p.subdivide = 1;
        p.obstacles.clear();
        assert!(p.layout().is_ok());
        p.contact_relaxation = None;
        let encoded = serde_json::to_value(&p).unwrap();
        assert_eq!(encoded.get("contact_relaxation"), Some(&Value::Null));
        assert!(
            serde_json::from_value::<Pattern>(encoded)
                .unwrap()
                .contact_relaxation
                .is_none()
        );
    }

    #[test]
    fn fixed_edges_survive_smoothing_without_obstacles() {
        let mut p = canopy();
        p.obstacles.clear();
        p.panels[0].pins = vec![0, 1];
        let r = p.preview(&Objects::new(), true).unwrap();
        assert_eq!(r["smooth_mm"][0], json!([-32., 55., 32.]));
        assert_eq!(r["triangles"].as_array().unwrap().len(), 128);
        let mut count = 9;
        for split in r["edge_splits"].as_array().unwrap() {
            assert_eq!(split[2], count);
            assert!(split[0].as_u64().unwrap() < count && split[1].as_u64().unwrap() < count);
            count += 1;
        }
        assert_eq!(count as usize, r["smooth_mm"].as_array().unwrap().len());
    }
}
