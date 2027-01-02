mod curves;
mod topology;

use crate::{
    mesh::{Deformation, Mesh},
    scene::{self, Objects},
};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stitch {
    pub name: String,
    color: [f32; 3],
    weld_mm: f64,
    closed: bool,
    #[serde(default)]
    curves: BTreeMap<String, Vec<[f64; 3]>>,
    edge_mm: Option<f64>,
    patches: Vec<Panel>,
    #[serde(default)]
    iterations: usize,
    #[serde(default = "strength")]
    strength: f64,
    #[serde(default = "budget")]
    vertex_budget: usize,
}
fn strength() -> f64 {
    0.5
}
fn budget() -> usize {
    500_000
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Panel {
    name: String,
    rows: Option<Vec<Vec<Node>>>,
    sides: Option<[String; 4]>,
    start: Option<Node>,
    end: Option<Node>,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy)]
#[serde(untagged, deny_unknown_fields)]
enum Node {
    Point([f64; 3]),
    Sample {
        point: [f64; 3],
        color: Option<[f32; 3]>,
        weight: Option<f64>,
    },
}

#[derive(Default)]
struct Builder {
    positions: Vec<DVec3>,
    colors: Vec<Vec3>,
    weights: Vec<f64>,
    faces: Vec<[u32; 3]>,
    panels: Vec<[usize; 3]>,
    cells: HashMap<[i64; 3], Vec<u32>>,
    welded: usize,
    gap: f64,
    samples: usize,
}

impl Builder {
    fn node(&mut self, node: Node, boundary: bool, op: &Stitch) -> Result<u32> {
        let (p, color, weight) = match node {
            Node::Point(p) => (p, op.color, 1.),
            Node::Sample {
                point,
                color,
                weight,
            } => (point, color.unwrap_or(op.color), weight.unwrap_or(1.)),
        };
        let p = DVec3::from(p);
        ensure!(
            p.as_vec3().is_finite()
                && color.iter().all(|c| (0.0..=1.).contains(c))
                && (0.0..=1.).contains(&weight),
            "invalid point, color or fairing weight"
        );
        let next = self.positions.len() as u32;
        if boundary {
            let key = (p / op.weld_mm).floor();
            ensure!(
                key.abs().max_element() < 4.5e15,
                "weld tolerance below coordinate precision"
            );
            let [x, y, z] = key.to_array().map(|v| v as i64);
            let mut found = None;
            for i in x - 1..=x + 1 {
                for j in y - 1..=y + 1 {
                    for k in z - 1..=z + 1 {
                        if let Some(ids) = self.cells.get(&[i, j, k]) {
                            for &id in ids {
                                let gap = p.distance(self.positions[id as usize]);
                                if gap <= op.weld_mm {
                                    ensure!(found.is_none(), "ambiguous boundary match at {p}");
                                    found = Some(id);
                                    self.gap = self.gap.max(gap);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(id) = found {
                self.welded += 1;
                return Ok(id);
            }
            self.cells.entry([x, y, z]).or_default().push(next);
        }
        self.positions.push(p);
        self.colors.push(color.into());
        self.weights.push(weight);
        Ok(next)
    }
    fn grid(
        &mut self,
        op: &Stitch,
        patch: &Panel,
        [w, h]: [usize; 2],
        mut sample: impl FnMut(usize, usize) -> Node,
    ) -> Result<()> {
        let count = w
            .saturating_mul(h)
            .saturating_add(usize::from(patch.start.is_some()) + usize::from(patch.end.is_some()));
        self.samples = self.samples.saturating_add(count);
        ensure!(
            w >= 2 && h >= 2 && self.samples <= op.vertex_budget,
            "invalid patch dimensions or vertex budget exceeded: {w}x{h}"
        );
        let first_face = self.faces.len();
        let mut rows = Vec::with_capacity(w * h);
        for j in 0..h {
            for i in 0..w {
                let boundary = i == 0 || j == 0 || i + 1 == w || j + 1 == h;
                let id = self
                    .node(sample(i, j), boundary, op)
                    .with_context(|| format!("station [{i},{j}]"))?;
                rows.push(id);
                if i != 0 && j != 0 {
                    let c = j * w + i;
                    let [a, b, c, d] = [c - w - 1, c - w, c, c - 1].map(|k| rows[k]);
                    self.faces.extend([[a, b, c], [a, c, d]]);
                }
            }
        }
        let caps = self.faces.len();
        for (cap, row, first) in [
            (patch.start, &rows[..w], true),
            (patch.end, &rows[rows.len() - w..], false),
        ] {
            if let Some(cap) = cap {
                let id = self.node(cap, true, op)?;
                self.faces.extend(row.windows(2).map(|pair| {
                    if first {
                        [pair[1], pair[0], id]
                    } else {
                        [id, pair[0], pair[1]]
                    }
                }));
            }
        }
        self.panels.push([first_face, caps, self.faces.len()]);
        Ok(())
    }
}

impl Stitch {
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            (1..=1024).contains(&self.patches.len())
                && (4..=1_000_000).contains(&self.vertex_budget)
                && self.weld_mm.is_finite()
                && self.weld_mm > 0.
                && self.iterations <= 100
                && (0.0..=1.).contains(&self.strength)
                && self.color.iter().all(|c| (0.0..=1.).contains(c)),
            "invalid stitch limits or color"
        );
        let mut b = Builder::default();
        let mut names = BTreeSet::new();
        let curves = curves::network(self)?;
        for panel in &self.patches {
            ensure!(
                !panel.name.is_empty() && names.insert(&panel.name),
                "empty or duplicate patch name {}",
                panel.name
            );
            let first = b.faces.len();
            match (&panel.rows, &panel.sides) {
                (Some(rows), None) => {
                    let width = rows.first().map_or(0, Vec::len);
                    ensure!(
                        rows.iter().all(|row| row.len() == width),
                        "patch {} requires a rectangular grid",
                        panel.name
                    );
                    b.grid(self, panel, [width, rows.len()], |i, j| rows[j][i])
                }
                (None, Some(sides)) => curves::fill(&mut b, self, panel, &curves, sides),
                _ => anyhow::bail!("expected either rows or sides"),
            }
            .with_context(|| format!("patch {}", panel.name))?;
            for &[a, b, c] in &b.faces[first..] {
                ensure!(
                    a != b && b != c && c != a,
                    "patch {} collapsed at weld tolerance",
                    panel.name
                );
            }
        }
        let (boundary, shift) = b.finish(self)?;
        let mesh = Mesh {
            p: b.positions.iter().map(|p| p.as_vec3()).collect(),
            f: b.faces,
            mask: vec![0.; b.positions.len()],
            colors: b.colors,
            ..Mesh::default()
        };
        mesh.check()?;
        let report = json!({"operation":"stitch","object":self.name,"limits_met":true,
            "patches":names,"vertices":mesh.p.len(),"triangles":mesh.f.len(),
            "boundary_edges":boundary,"welded_samples":b.welded,"max_gap_mm":b.gap,
            "max_fairing_mm":shift});
        scene::insert(parts, &self.name, mesh)?;
        Ok(Deformation {
            shape_reports: vec![report],
            ..Deformation::default()
        })
    }
}
