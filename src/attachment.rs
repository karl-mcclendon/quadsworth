use super::*;

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attachment {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    node: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    patch: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mass_kg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kg_per_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kg_per_m2: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stretch: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bend: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rest_scale: Option<f64>,
}

type Edge = (usize, usize);
type Incident = BTreeMap<Edge, Vec<(usize, usize)>>;

fn parallel(a: f64, b: f64) -> f64 {
    a.min(b) / (1. + a.min(b) / a.max(b))
}

impl Attachment {
    fn install(
        &self,
        p: &Panel,
        nodes: &[usize],
        offset: usize,
        incident: &Incident,
        local: &BTreeSet<Edge>,
        solver: &mut Settle,
    ) -> Result<Value> {
        let values = [
            self.mass_kg,
            self.kg_per_m,
            self.kg_per_m2,
            self.stretch,
            self.bend,
            self.rest_scale,
        ];
        ensure!(
            values.iter().flatten().all(|x| x.is_finite() && *x > 0.),
            "parameters must be finite and positive"
        );
        let reinforced = self.stretch.is_some() || self.bend.is_some() || self.rest_scale.is_some();
        let mut edges = BTreeSet::new();
        let mut faces = BTreeSet::new();
        let mut mass = 0.;
        let mut length = 0.;
        let mut area = 0.;
        let kind = match (self.node, &self.path, &self.patch) {
            (Some(i), None, None) => {
                ensure!(
                    i < nodes.len()
                        && self.kg_per_m.is_none()
                        && self.kg_per_m2.is_none()
                        && !reinforced,
                    "node requires only mass_kg at a valid local index"
                );
                mass = self.mass_kg.context("node requires mass_kg")?;
                solver.masses[nodes[i]] += mass;
                "node"
            }
            (None, Some(path), None) => {
                ensure!(
                    path.len() >= 2
                        && self.mass_kg.is_none()
                        && self.kg_per_m2.is_none()
                        && (reinforced || self.kg_per_m.is_some()),
                    "path requires line density or material"
                );
                let mut seen = BTreeSet::new();
                for (j, &i) in path.iter().enumerate() {
                    ensure!(i < nodes.len(), "unknown path node {i}");
                    ensure!(
                        seen.insert(nodes[i])
                            || (j + 1 == path.len() && nodes[i] == nodes[path[0]]),
                        "repeated welded path node {i}"
                    );
                }
                for ab in path.windows(2) {
                    let (a, b) = (ab[0], ab[1]);
                    ensure!(
                        local.contains(&edge(a, b)),
                        "path must follow panel edges, missing {a}–{b}"
                    );
                    let key = edge(nodes[a], nodes[b]);
                    ensure!(
                        key.0 != key.1 && edges.insert(key),
                        "collapsed or duplicate welded path segment {a}–{b}"
                    );
                    let d = p.flat[a].distance(p.flat[b]);
                    length += d;
                    let m = d * self.kg_per_m.unwrap_or_default() / 1000.;
                    mass += m;
                    solver.masses[key.0] += 0.5 * m;
                    solver.masses[key.1] += 0.5 * m;
                    for &(face, _) in &incident[&key] {
                        faces.insert(face);
                    }
                }
                "path"
            }
            (None, None, Some(patch)) => {
                ensure!(
                    !patch.is_empty()
                        && self.mass_kg.is_none()
                        && self.kg_per_m.is_none()
                        && (reinforced || self.kg_per_m2.is_some()),
                    "patch requires area density or material"
                );
                for &i in patch {
                    let t = p
                        .triangles
                        .get(i)
                        .with_context(|| format!("unknown patch triangle {i}"))?;
                    ensure!(faces.insert(offset + i), "duplicate patch triangle {i}");
                    let [a, b, c] = t.map(|j| p.flat[j]);
                    let da = (b - a).perp_dot(c - a).abs() * 0.5;
                    area += da;
                    let m = da * self.kg_per_m2.unwrap_or_default() / 1e6;
                    mass += m;
                    for j in 0..3 {
                        let key = edge(nodes[t[j]], nodes[t[(j + 1) % 3]]);
                        ensure!(key.0 != key.1, "collapsed welded triangle {i}");
                        edges.insert(key);
                        solver.masses[nodes[t[j]]] += m / 3.;
                    }
                }
                "patch"
            }
            _ => anyhow::bail!("select exactly one node, path or patch"),
        };
        ensure!(
            length.is_finite() && area.is_finite() && mass.is_finite(),
            "invalid attachment measure"
        );
        if let Some(k) = self.bend {
            for &i in &faces {
                let f = &mut solver.facets[i];
                f.bend = parallel(f.bend, k);
            }
        }
        let scale = self.rest_scale.unwrap_or(1.);
        let mut rest_delta = 0.;
        for key in &edges {
            let sides = &incident[key];
            for &(i, j) in sides {
                let f = &mut solver.facets[i];
                let old = f.lengths[j];
                if let Some(k) = self.stretch {
                    let base = f.compliance[j];
                    let added = parallel(base, k);
                    let w = added / k;
                    f.compliance[j] = added;
                    f.lengths[j] = old + (scale * f.cut[j] - old) * w;
                } else {
                    f.lengths[j] *= scale;
                }
                ensure!(
                    f.lengths[j].is_finite() && f.lengths[j] > 0.,
                    "invalid reinforced rest length"
                );
                rest_delta += (f.lengths[j] - old) / sides.len() as f64;
            }
        }
        ensure!(rest_delta.is_finite(), "invalid aggregate rest change");
        Ok(
            json!({"panel":p.name,"kind":kind,"mass_kg":mass,"length_mm":length,"area_mm2":area,
            "edges":edges.len(),"faces":faces.len(),"rest_delta_mm":rest_delta,
            "stretch":self.stretch,"bend":self.bend,"rest_scale":scale}),
        )
    }
}

pub(super) fn apply(
    panels: &[Panel],
    ids: &BTreeMap<String, Vec<usize>>,
    solver: &mut Settle,
) -> Result<BTreeMap<String, Value>> {
    let mut reports = BTreeMap::new();
    if panels.iter().all(|p| p.attachments.is_empty()) {
        return Ok(reports);
    }
    let mut incident = Incident::new();
    for (i, t) in solver.triangles.iter().enumerate() {
        for j in 0..3 {
            incident
                .entry(edge(t[j], t[(j + 1) % 3]))
                .or_default()
                .push((i, j));
        }
    }
    let mut offset = 0;
    for p in panels {
        if !p.attachments.is_empty() {
            let local = p
                .triangles
                .iter()
                .flat_map(|&[a, b, c]| [edge(a, b), edge(b, c), edge(c, a)])
                .collect();
            for a in &p.attachments {
                ensure!(
                    !a.name.trim().is_empty() && !reports.contains_key(&a.name),
                    "empty or duplicate attachment name {:?}",
                    a.name
                );
                let r = a
                    .install(p, &ids[&p.name], offset, &incident, &local, solver)
                    .with_context(|| format!("panel {} attachment {}", p.name, a.name))?;
                reports.insert(a.name.clone(), r);
            }
        }
        offset += p.triangles.len();
    }
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(items: Value) -> Pattern {
        let mut source: Value =
            serde_json::from_str(include_str!("../examples/canopy.json")).unwrap();
        source["obstacles"] = json!([]);
        source["panels"][0]["attachments"] = items;
        serde_json::from_value(source).unwrap()
    }

    #[test]
    fn mass_is_distributed_once_on_welded_nodes() {
        let plain = sample(json!([])).layout().unwrap();
        let p = sample(json!([
            {"name":"border","path":[1,3,5],"kg_per_m":0.04},
            {"name":"label","patch":[0,1],"kg_per_m2":1.0},
            {"name":"clip","node":3,"mass_kg":0.01}
        ]));
        let layout = p.layout().unwrap();
        assert_eq!(layout.solver.pins, plain.solver.pins);
        let gain: Vec<_> = layout
            .solver
            .masses
            .iter()
            .zip(&plain.solver.masses)
            .map(|(a, b)| a - b)
            .collect();
        let centre = layout.ids["east"][2];
        assert!((gain[centre] - (0.01 + 0.00128 + 0.000512 / 3.)).abs() < 1e-12);
        assert!((gain.iter().sum::<f64>() - 0.013584).abs() < 1e-12);
        assert_eq!(gain[layout.ids["east"][3]], 0.);
        let (_, report) = p.build(&Objects::new(), false).unwrap();
        assert_eq!(report["attachments"]["border"]["length_mm"], 64.);
        assert_eq!(report["attachments"]["label"]["area_mm2"], 1024.);
        assert_eq!(report["attachments"]["clip"]["mass_kg"], 0.01);
    }

    #[test]
    fn reinforcements_change_measured_rest_and_solved_shape() {
        let mut p =
            sample(json!([{"name":"tape","path":[1,3,5],"stretch":0.00001,"rest_scale":0.75}]));
        p.solver.insert("gravity".into(), json!([0, 0, 0]));
        let faces = p.diagnostic_faces().unwrap();
        assert_eq!(faces[1].0, "west");
        assert!((faces[1].2[1] - 28.).abs() < 1e-9);
        assert!((faces[4].2[2] - 28.).abs() < 1e-9);
        let l = p.layout().unwrap();
        let x = l.solver.solve().unwrap().x;
        let ids = &l.ids["west"];
        assert!(x[ids[1]].distance(x[ids[3]]) < 31.);
        assert!(l.solver.pins.is_empty());
    }

    #[test]
    fn independent_load_bend_and_stretch_change_equilibrium() {
        let tip = |items: Value| {
            let mut p = sample(items);
            p.panels[1].pins = (0..6).collect();
            p.solver.insert("bend".into(), json!(0.0005));
            p.solver.insert("steps".into(), json!(220));
            p.solver.insert("damping".into(), json!(30.));
            let l = p.layout().unwrap();
            l.solver.solve().unwrap().x[l.ids["west"][2]]
        };
        let base = tip(json!([]));
        let weighted = tip(json!([{"name":"ring","node":2,"mass_kg":0.003}]));
        let stiff = tip(json!([{"name":"pad","patch":[0,1,2,3],"bend":0.000001}]));
        assert!(weighted.y < base.y - 0.001, "{weighted:?} {base:?}");
        assert!(stiff.y > base.y + 0.001, "{stiff:?} {base:?}");
        let relaxed =
            tip(json!([{"name":"hem","path":[0,2,4],"stretch":0.000001,"rest_scale":1.08}]));
        assert!(relaxed.distance(base) > 0.001);
    }

    #[test]
    fn reject_invalid_attachments() {
        for items in [
            json!([{"name":"a","node":7,"mass_kg":1}]),
            json!([{"name":"a","node":1,"mass_kg":-1}]),
            json!([{"name":"a","node":1,"mass_kg":1,"path":[1,3]}]),
            json!([{"name":"a","node":2,"mass_kg":1},{"name":"a","node":3,"mass_kg":1}]),
            json!([{"name":"a","path":[1,5],"stretch":0.1}]),
            json!([{"name":"a","path":[1,3,1],"bend":0.1}]),
            json!([{"name":"a","path":[1,3],"rest_scale":0}]),
            json!([{"name":"a","patch":[4],"bend":1}]),
            json!([{"name":"a","patch":[0,0],"kg_per_m2":1}]),
            json!([{"name":"a","patch":[1],"kg_per_m":1}]),
            json!([{"name":"a","patch":[]}]),
        ] {
            assert!(sample(items).layout().is_err());
        }
    }

    #[test]
    fn no_attachments_matches_existing_recipe() {
        let mut original: Pattern =
            serde_json::from_str(include_str!("../examples/canopy.json")).unwrap();
        original.obstacles.clear();
        let empty = sample(json!([]));
        assert_eq!(
            serde_json::to_value(&original).unwrap(),
            serde_json::to_value(&empty).unwrap()
        );
        let (_, a) = original.build(&Objects::new(), true).unwrap();
        let (_, b) = empty.build(&Objects::new(), true).unwrap();
        assert_eq!(a, b);
        assert!(a.get("attachments").is_none());
    }
}
