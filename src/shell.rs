use crate::{
    covering,
    mesh::{CLAY, Deformation, Mesh},
    scene::{self, Objects},
    settle::Settle,
    surface::Loft,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

const LIMIT: usize = 1_000_000;
fn weld() -> f64 {
    0.001
}
fn one() -> usize {
    1
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shell {
    name: String,
    #[schemars(with = "Option<[f32; 3]>")]
    color: Option<Vec3>,
    patches: Vec<Patch>,
    #[serde(default = "weld")]
    weld_mm: f64,
    #[serde(default)]
    offset_mm: f32,
    #[serde(default)]
    thickness_mm: f32,
    solver: Option<serde_json::Map<String, Value>>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    #[schemars(with = "Option<Vec<Vec<[f32; 3]>>>")]
    rows: Option<Vec<Vec<Vec3>>>,
    #[schemars(with = "Option<Vec<[f32; 3]>>")]
    points: Option<Vec<Vec3>>,
    triangles: Option<Vec<[u32; 3]>>,
    #[serde(default)]
    pins: Vec<usize>,
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    flip: bool,
    #[serde(default = "one")]
    steps: usize,
    #[serde(default = "one")]
    around: usize,
}

impl Patch {
    fn build(&self, remaining: usize, color: Vec3) -> Result<Mesh> {
        if let Some(rows) = &self.rows {
            ensure!(
                self.points.is_none() && self.triangles.is_none(),
                "choose either rows or indexed geometry"
            );
            let cols = rows.first().context("missing rows")?.len();
            ensure!(
                rows.len() >= 2
                    && rows.len() <= remaining
                    && cols >= 2
                    && cols <= remaining
                    && (1..=256).contains(&self.steps)
                    && (1..=256).contains(&self.around),
                "invalid shell grid dimensions"
            );
            let cols = (cols - usize::from(!self.closed)) * self.around + usize::from(!self.closed);
            ensure!(
                (rows.len() - 1) * self.steps < remaining / cols,
                "shell exceeds {LIMIT} samples"
            );
            return Loft {
                name: String::new(),
                rows: rows.clone(),
                color,
                steps: self.steps,
                around: self.around,
                closed: self.closed,
                caps: false,
                flip: self.flip,
            }
            .build();
        }
        ensure!(
            !self.closed && self.steps == 1 && self.around == 1,
            "closed and interpolation require rows"
        );
        let points = self.points.as_ref().context("expected rows or points")?;
        let faces = self.triangles.as_ref().context("expected triangles")?;
        ensure!(
            points.len() <= remaining && faces.len() <= 2 * LIMIT,
            "indexed shell exceeds size limit"
        );
        let mut mesh = Mesh {
            p: points.clone(),
            f: faces.clone(),
            colors: vec![color; points.len()],
            mask: vec![0.; points.len()],
            ..Mesh::default()
        };
        if self.flip {
            for f in &mut mesh.f {
                f.swap(1, 2);
            }
        }
        mesh.check()?;
        Ok(mesh)
    }
}

fn boundary(m: &Mesh) -> Result<Vec<bool>> {
    let mut next = HashMap::with_capacity(m.f.len() * 3);
    let mut start = vec![0; m.p.len()];
    let mut count = vec![0usize; m.p.len()];
    for &[a, b, c] in &m.f {
        ensure!(
            [a, b, c].iter().all(|&i| (i as usize) < m.p.len()),
            "shell index out of range"
        );
        let [x, y, z] = [a, b, c].map(|i| m.p[i as usize].as_dvec3());
        ensure!(
            (y - x).cross(z - x).length_squared() > 1e-16,
            "degenerate shell triangle {a},{b},{c}"
        );
        for (i, j, k) in [(a, b, c), (b, c, a), (c, a, b)] {
            ensure!(
                next.get(&(j, i)) != Some(&k) && next.insert((i, j), k).is_none(),
                "duplicate, nonmanifold or inconsistently wound shell edge {i}-{j}"
            );
            start[i as usize] = j;
            count[i as usize] += 1;
        }
    }
    let mut open = vec![false; m.p.len()];
    for &(i, j) in next.keys() {
        if !next.contains_key(&(j, i)) {
            ensure!(!open[i as usize], "branched boundary at shell vertex {i}");
            open[i as usize] = true;
            start[i as usize] = j;
        }
    }
    for (index, &first) in start.iter().enumerate() {
        let i = index as u32;
        ensure!(count[index] > 0, "unused shell vertex {i}");
        let mut j = first;
        for k in 0..count[index] {
            ensure!(k == 0 || j != first, "disconnected shell fan at {i}");
            j = *next
                .get(&(i, j))
                .with_context(|| format!("disconnected shell boundary at {i}"))?;
        }
        ensure!(
            if open[index] {
                !next.contains_key(&(i, j))
            } else {
                j == first
            },
            "invalid shell vertex {i}"
        );
    }
    Ok(open)
}

#[derive(Default)]
struct Assembly {
    cells: HashMap<[i64; 3], Vec<u32>>,
    mesh: Mesh,
    pins: BTreeSet<usize>,
}
impl Assembly {
    fn add(&mut self, m: Mesh, pins: &[usize], tolerance: f64) -> Result<()> {
        let open = boundary(&m)?;
        ensure!(
            self.mesh.f.len() + m.f.len() <= 2 * LIMIT,
            "too many shell triangles"
        );
        let mut ids = Vec::with_capacity(m.p.len());
        let mut pending = Vec::new();
        for (i, p) in m.p.iter().copied().enumerate() {
            let mut found = None;
            let v = p.as_dvec3();
            let cell = (v / tolerance.max(1e-9)).floor();
            ensure!(
                cell.abs().max_element() < 1e15,
                "shell position too large for welding"
            );
            let [x, y, z] = cell.as_i64vec3().to_array();
            if open[i] {
                for a in x - 1..=x + 1 {
                    for b in y - 1..=y + 1 {
                        for c in z - 1..=z + 1 {
                            if let Some(group) = self.cells.get(&[a, b, c]) {
                                for &k in group {
                                    if v.distance(self.mesh.p[k as usize].as_dvec3()) <= tolerance {
                                        ensure!(
                                            found.is_none(),
                                            "ambiguous shell weld at point {i}, decrease weld_mm"
                                        );
                                        found = Some(k);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let id = found.unwrap_or_else(|| {
                let k = self.mesh.p.len() as u32;
                self.mesh.p.push(p);
                if open[i] {
                    pending.push(([x, y, z], k));
                }
                k
            });
            ids.push(id);
        }
        for (cell, id) in pending {
            let group = self.cells.entry(cell).or_default();
            ensure!(group.len() < 64, "too many boundary vertices per weld cell");
            group.push(id);
        }
        for &i in pins {
            self.pins
                .insert(*ids.get(i).context("invalid shell pin")? as usize);
        }
        self.mesh
            .f
            .extend(m.f.iter().map(|tri| tri.map(|i| ids[i as usize])));
        Ok(())
    }
}

impl Shell {
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            !self.name.is_empty() && !parts.contains_key(&self.name),
            "invalid or duplicate shell name"
        );
        ensure!(
            (1..=4096).contains(&self.patches.len())
                && self.weld_mm.is_finite()
                && self.weld_mm >= 0.
                && self.offset_mm.is_finite()
                && self.thickness_mm.is_finite()
                && self.thickness_mm >= 0.,
            "invalid shell patch count, weld, offset or thickness"
        );
        let mut assembly = Assembly::default();
        let mut remaining = LIMIT;
        let color = self.color.unwrap_or(CLAY);
        for (i, patch) in self.patches.iter().enumerate() {
            let m = patch
                .build(remaining, color)
                .with_context(|| format!("shell patch {i}"))?;
            remaining -= m.p.len();
            assembly
                .add(m, &patch.pins, self.weld_mm)
                .with_context(|| format!("shell patch {i}"))?;
        }
        let Assembly { mut mesh, pins, .. } = assembly;
        mesh.colors = vec![color; mesh.p.len()];
        mesh.mask = vec![0.; mesh.p.len()];
        boundary(&mesh).context("welded shell")?;
        let report = if let Some(settings) = &self.solver {
            for key in settings.keys() {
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
                            | "obstacles"
                            | "density"
                            | "stretch"
                            | "bend"
                            | "memory"
                    ),
                    "unsupported shell solver setting {key}"
                );
            }
            let solver: Settle = serde_json::from_value(Value::Object(settings.clone()))?;
            let result = solver.drape(parts, &mut mesh, pins)?;
            boundary(&mesh).context("draped shell")?;
            result
        } else {
            ensure!(pins.is_empty(), "shell pins require solver");
            Deformation::default()
        };
        if self.offset_mm != 0. || self.thickness_mm > 0. {
            let normals = mesh.normals();
            ensure!(
                normals.iter().all(|n| n.is_normalized()),
                "undefined shell offset normal"
            );
            for (p, n) in mesh.p.iter_mut().zip(&normals) {
                *p += self.offset_mm * *n;
            }
            if self.thickness_mm > 0. {
                let back = mesh
                    .p
                    .iter()
                    .zip(normals)
                    .map(|(&p, n)| p - self.thickness_mm * n)
                    .collect();
                mesh = covering::thicken(mesh, back)?;
            } else {
                boundary(&mesh)?;
            }
        }
        mesh.check()?;
        if self.thickness_mm == 0. {
            crate::crossings::Guard::check_result(&mesh)?;
        }
        scene::insert(parts, &self.name, mesh)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(value: Value) -> Shell {
        serde_json::from_value(value).unwrap()
    }
    fn sheet() -> Value {
        json!({"flip":true,"rows":[[[0,0,0],[10,0,0]],[[0,10,0],[10,10,0]]]})
    }

    #[test]
    fn welds_grid_to_indexed_patch_before_rimming() {
        let op = spec(
            json!({"name":"plate","patches":[sheet(),{"points":[[10.0004,0,0],[20,0,0],[10,10,0]],"triangles":[[0,1,2]]}],"thickness_mm":1.5,"offset_mm":0.5}),
        );
        let mut objects = Objects::new();
        op.run(&mut objects).unwrap();
        let m = &objects["plate"];
        assert_eq!((m.p.len(), m.f.len()), (10, 16));
        assert!(boundary(m).unwrap().iter().all(|b| !b));
        assert_eq!(m.p[0].z, 0.5);
        assert_eq!(m.p[5].z, -1.);
    }

    #[test]
    fn closed_rows_leave_a_clear_bore() {
        let op = spec(
            json!({"name":"sleeve","thickness_mm":1.,"patches":[{"closed":true,"rows":[[[5,0,0],[0,5,0],[-5,0,0],[0,-5,0]],[[5,0,10],[0,5,10],[-5,0,10],[0,-5,10]]]}]}),
        );
        let mut objects = Objects::new();
        op.run(&mut objects).unwrap();
        let m = &objects["sleeve"];
        assert_eq!((m.p.len(), m.f.len()), (16, 32));
        assert!(boundary(m).unwrap().iter().all(|b| !b));
        assert!(m.p[8..].iter().all(|p| p.truncate().length() < 5.));
        for &f in &m.f {
            let [a, b, c] = f.map(|v| m.p[v as usize].truncate());
            assert!((a + b + c).length() > 5.);
        }
    }

    #[test]
    fn obstacle_contact_precedes_thickness() {
        let mut parts = Objects::new();
        spec(json!({"name":"base","patches":[sheet()]}))
            .run(&mut parts)
            .unwrap();
        let op = spec(
            json!({"name":"sheet","thickness_mm":1,"patches":[{"flip":true,"rows":[[[2,2,1],[8,2,1]],[[2,8,1],[8,8,1]]]}],"solver":{"steps":2,"relax":2,"iterations":2,"gravity":[0,0,-9810],"obstacles":[{"objects":["base"],"gap":2,"proxy_smoothing":null}]}}),
        );
        let result = op.run(&mut parts).unwrap();
        assert_eq!(result.simulations.len(), 1);
        assert_eq!(result.changed_vertices, 4);
        let m = &parts["sheet"];
        assert!((m.p[0].z - 2.).abs() < 1e-4 && (m.p[4].z - 1.).abs() < 1e-4);
    }

    #[test]
    fn rejects_unsafe_patches_without_inserting() {
        let mut parts = Objects::new();
        for value in [
            json!({"name":"bad","patches":[sheet(),sheet()]}),
            json!({"name":"bad","patches":[{"rows":[]}]}),
            json!({"name":"bad","patches":[{"points":[[0,0,0]],"triangles":[[0,1,2]]}]}),
            json!({"name":"bad","patches":[sheet()],"thickness_mm":-1}),
            json!({"name":"bad","patches":[sheet()],"solver":{"points":[]}}),
            json!({"name":"bad","patches":[sheet(),{"points":[[0,0,0],[-5,0,0],[0,-5,0]],"triangles":[[0,1,2]]}]}),
        ] {
            assert!(spec(value).run(&mut parts).is_err());
        }
        assert!(parts.is_empty());
    }
}
