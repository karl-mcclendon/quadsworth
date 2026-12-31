use super::*;

type Segment = [DVec2; 2];

struct Segments {
    low: DVec2,
    high: DVec2,
    children: Option<Box<[Segments; 2]>>,
}

impl Segments {
    fn index(edges: &mut [Segment]) -> Self {
        let mut low = DVec2::INFINITY;
        let mut high = DVec2::NEG_INFINITY;
        for &p in edges.iter().flatten() {
            low = low.min(p);
            high = high.max(p);
        }
        let children = (edges.len() > 8).then(|| {
            let size = high - low;
            let axis = usize::from(size.y > size.x);
            let center = |s: &Segment| s[0][axis] + s[1][axis];
            let half = edges.len() / 2;
            edges.select_nth_unstable_by(half, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = edges.split_at_mut(half);
            Box::new([Self::index(left), Self::index(right)])
        });
        Self {
            low,
            high,
            children,
        }
    }

    fn nearest_squared(&self, edges: &[Segment], q: DVec2, mut best: f64) -> f64 {
        if let Some(children) = &self.children {
            let (a, b) = edges.split_at(edges.len() / 2);
            let spans = [a, b];
            let bound = |c: &Self| q.distance_squared(q.clamp(c.low, c.high));
            let limits = [bound(&children[0]), bound(&children[1])];
            let first = usize::from(limits[1] < limits[0]);
            for i in [first, 1 - first] {
                if limits[i] < best {
                    best = children[i].nearest_squared(spans[i], q, best);
                }
            }
        } else {
            for &[a, b] in edges {
                let d = b - a;
                let t = ((q - a).dot(d) / d.length_squared()).clamp(0., 1.);
                best = best.min(q.distance_squared(a + d * t));
            }
        }
        best
    }
}

fn split([a, b, c]: [DVec2; 3], out: &mut [[DVec2; 3]]) {
    if out.len() == 1 {
        out[0] = [a, b, c];
        return;
    }
    let [x, y, z] = [(a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5];
    let children = [[a, x, z], [x, b, y], [z, y, c], [x, y, z]];
    for (tri, dest) in children
        .into_iter()
        .zip(out.chunks_exact_mut(out.len() / 4))
    {
        split(tri, dest);
    }
}

impl Pattern {
    pub(crate) fn panel_uv(&self, mesh: &Mesh) -> Result<PanelUv> {
        let Layout {
            ids,
            solver,
            colors,
            ..
        } = self.layout()?;
        let stride = 4usize.pow(self.subdivide as u32);
        ensure!(
            solver.triangles.len().checked_mul(stride) == Some(mesh.f.len()),
            "panel topology mismatch for {} (face count)",
            self.name
        );
        let mut topology = Mesh {
            p: solver.points.iter().map(|p| p.as_vec3()).collect(),
            f: solver
                .triangles
                .iter()
                .map(|t| t.map(|i| i as u32))
                .collect(),
            colors,
            ..Default::default()
        };
        let splits = crate::subdivision::smooth(&mut topology, self.subdivide)?;
        ensure!(
            mesh.p.len() == topology.p.len() && mesh.f == topology.f,
            "panel topology mismatch for {} (welded vertices or face order)",
            self.name
        );
        drop(topology);

        let mut chains = BTreeMap::<_, Vec<_>>::new();
        let mut sewn = BTreeSet::new();
        let mut seam_mm = vec![f32::INFINITY; mesh.p.len()];
        for seam in &self.seams {
            for (key, chain) in [(&seam.a, &seam.left), (&seam.b, &seam.right)] {
                chains.entry(key).or_default().push(chain);
            }
            let nodes = &ids[&seam.a];
            for pair in seam.left.windows(2) {
                let (a, b) = (nodes[pair[0]], nodes[pair[1]]);
                seam_mm[a] = 0.;
                seam_mm[b] = 0.;
                sewn.insert(edge(a, b));
            }
        }
        for [i, j, k] in splits {
            let (a, b, c) = (i as usize, j as usize, k as usize);
            if sewn.remove(&edge(a, b)) {
                seam_mm[c] = 0.;
                sewn.extend([edge(a, c), edge(c, b)]);
            }
        }

        let mut coords = Vec::with_capacity(mesh.f.len());
        let mut children = vec![[DVec2::ZERO; 3]; stride];
        for panel in &self.panels {
            let mut lines = chains
                .get(&panel.name)
                .into_iter()
                .flatten()
                .flat_map(|chain| chain.windows(2))
                .map(|s| [panel.flat[s[0]], panel.flat[s[1]]])
                .collect::<Vec<_>>();
            let segments = Segments::index(&mut lines);
            for &tri in &panel.triangles {
                split(tri.map(|i| panel.flat[i]), &mut children);
                for &uv in &children {
                    let indices = mesh.f[coords.len()];
                    for (i, q) in indices.into_iter().zip(uv) {
                        let dist = &mut seam_mm[i as usize];
                        if !lines.is_empty() && dist.is_infinite() {
                            *dist =
                                segments.nearest_squared(&lines, q, f64::INFINITY).sqrt() as f32;
                            ensure!(
                                dist.is_finite(),
                                "unrepresentable seam distance on {}",
                                panel.name
                            );
                        }
                    }
                    let flat = uv.map(|q| q.as_vec2());
                    ensure!(
                        flat.iter().all(|q| q.is_finite()),
                        "unrepresentable flat coordinates on {}",
                        panel.name
                    );
                    coords.push(flat);
                }
            }
        }
        Ok(PanelUv {
            coords,
            seam_mm,
            panels: self.panels.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strips() -> Pattern {
        let mut p: Pattern = serde_json::from_str(include_str!("../examples/canopy.json")).unwrap();
        p.obstacles.clear();
        for v in &mut p.panels[1].flat {
            *v += DVec2::new(101., 51.);
        }
        p
    }

    #[test]
    fn welded_seams_keep_both_flat_charts_and_exact_distances() {
        for levels in 0..=3 {
            let mut p = strips();
            p.subdivide = levels;
            let (m, _) = p.build(&Objects::new(), false).unwrap();
            let uv = p.panel_uv(&m).unwrap();
            assert_eq!(uv.panels, 2);
            assert_eq!(uv.coords.len(), m.f.len());
            assert_eq!(uv.seam_mm.len(), m.p.len());
            assert_eq!(
                uv.seam_mm.iter().filter(|&&d| d == 0.).count(),
                (2 << levels) + 1
            );
            let mut charts = vec![0; m.p.len()];
            for (f, tri) in m.f.iter().enumerate() {
                let west = f < m.f.len() / 2;
                for (&index, q) in tri.iter().zip(uv.coords[f]) {
                    let i = index as usize;
                    let dist = if west { 32. - q.x } else { q.x - 101. };
                    assert_eq!(uv.seam_mm[i], dist);
                    charts[i] |= if west { 1 } else { 2 };
                }
            }
            assert_eq!(
                charts.iter().filter(|&&x| x == 3).count(),
                (2 << levels) + 1
            );
        }
    }

    #[test]
    fn unmapped_boundaries_remain_infinite_and_wrong_topology_is_rejected() {
        let mut p = strips();
        p.seams.clear();
        let (mut m, _) = p.build(&Objects::new(), false).unwrap();
        let uv = p.panel_uv(&m).unwrap();
        assert!(uv.seam_mm.iter().all(|x| *x == f32::INFINITY));
        m.f.swap(0, 1);
        assert!(p.panel_uv(&m).is_err());
        m.f.swap(0, 1);
        m.p.pop();
        assert!(p.panel_uv(&m).is_err());
        m.f.pop();
        assert!(p.panel_uv(&m).is_err());
    }

    #[test]
    fn replay_ignores_world_motion_and_interpolates_subdivision_in_flat_mm() {
        let p = strips();
        let (mut m, _) = p.build(&Objects::new(), false).unwrap();
        let uv = p.panel_uv(&m).unwrap();
        assert_eq!(
            uv.coords[0],
            [glam::Vec2::ZERO, glam::Vec2::X * 8., glam::Vec2::Y * 8.]
        );
        let recipe: Pattern = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        let (other, _) = recipe.build(&Objects::new(), false).unwrap();
        assert_eq!(recipe.panel_uv(&other).unwrap().coords, uv.coords);
        for point in &mut m.p {
            *point *= 1.5;
        }
        let replay = recipe.panel_uv(&m).unwrap();
        assert_eq!(replay.coords, uv.coords);
        assert_eq!(replay.seam_mm, uv.seam_mm);
    }

    #[test]
    fn indexed_distance_projects_onto_segments_and_clamps_endpoints() {
        let mut edges: Vec<_> = (0..33)
            .rev()
            .map(|x| {
                let a = DVec2::new(10. * x as f64, 0.);
                [a, a + DVec2::splat(8.)]
            })
            .collect();
        let index = Segments::index(&mut edges);
        for x in 0..33 {
            let origin = DVec2::new(10. * x as f64, 0.);
            for (delta, d) in [(DVec2::new(3., 5.), 2.), (DVec2::new(0., -3.), 9.)] {
                assert_eq!(
                    index.nearest_squared(&edges, origin + delta, f64::INFINITY),
                    d
                );
            }
        }
    }
}
