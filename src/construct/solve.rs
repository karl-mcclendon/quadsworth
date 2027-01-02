use super::*;
use crate::collider::Projector;
use glam::{DVec3, Vec3};

#[derive(Serialize, Deserialize, JsonSchema, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    name: String,
    pub(super) surface: String,
    path: Vec<[f32; 3]>,
    against: Option<String>,
    reference_path: Option<Vec<[f32; 3]>>,
    direction: [f64; 3],
    samples: usize,
    #[serde(default)]
    order: usize,
    across_mm: Option<[f32; 3]>,
    reference_across_mm: Option<[f32; 3]>,
    target: f64,
    tolerance: f64,
    support_mm: f64,
    capture_mm: f64,
    max_shift_mm: f64,
}
struct Anchor {
    name: String,
    vertices: [u32; 3],
    weights: [f64; 3],
}
impl Anchor {
    fn at(&self, parts: &Objects, fixed: &Objects) -> DVec3 {
        let m = parts.get(&self.name).unwrap_or_else(|| &fixed[&self.name]);
        (0..3)
            .map(|k| self.weights[k] * m.p[self.vertices[k] as usize].as_dvec3())
            .sum()
    }
}
struct Kernel {
    name: String,
    center: DVec3,
    radius: f64,
}
impl Kernel {
    fn weight(&self, p: DVec3) -> f64 {
        let d = p.distance(self.center) / self.radius;
        (1. - d).max(0.).powi(4) * (1. + 4. * d)
    }
}
struct Row {
    terms: Vec<(usize, f64)>,
    direction: DVec3,
    rule: usize,
    station: usize,
}
impl Row {
    fn read(&self, parts: &Objects, fixed: &Objects, anchors: &[Anchor]) -> f64 {
        self.terms
            .iter()
            .map(|&(k, w)| w * anchors[k].at(parts, fixed).dot(self.direction))
            .sum()
    }
}
#[derive(Default)]
struct System {
    anchors: Vec<Anchor>,
    kernels: Vec<Kernel>,
    rows: Vec<Row>,
    limits: BTreeMap<String, f64>,
}
impl System {
    fn bind(
        &mut self,
        parts: &Objects,
        fixed: &Objects,
        active: &BTreeSet<String>,
        r: &Rule,
        index: usize,
    ) -> Result<()> {
        ensure!(
            !r.name.is_empty()
                && r.samples > 0
                && (r.across_mm.is_some() || r.samples > r.order)
                && (r.across_mm.is_none() || r.order > 0)
                && (r.reference_across_mm.is_none()
                    || (r.against.is_some() && r.across_mm.is_some()))
                && r.order <= 2
                && r.samples <= 256
                && r.support_mm > 0.
                && r.capture_mm > 0.
                && r.max_shift_mm > 0.
                && r.tolerance > 0.,
            "invalid rule {}",
            r.name
        );
        let direction = DVec3::from(r.direction)
            .try_normalize()
            .context("zero constraint direction")?;
        let count = if r.across_mm.is_some() {
            r.samples
        } else {
            r.samples - r.order
        };
        let mut terms = vec![vec![]; count];
        let mut attach = |name: &str, path: &[[f32; 3]], sign: f64| -> Result<()> {
            let mesh = parts
                .get(name)
                .or_else(|| fixed.get(name))
                .with_context(|| format!("reference {name} missing or downstream"))?;
            let projector = Projector::new(mesh, name)?;
            let (samples, step) = if path.len() == 1 && r.samples == 1 {
                (vec![Vec3::from(path[0])], 1.)
            } else {
                crate::curves::Path {
                    points_mm: path.to_vec(),
                    samples: r.samples,
                    closed: false,
                }
                .stations()?
            };
            let across = if sign > 0. {
                r.across_mm
            } else {
                r.reference_across_mm.or(r.across_mm)
            };
            let (samples, step, stride) = if let Some(d) = across {
                let d = Vec3::from(d);
                ensure!(d.length() > 0. && d.is_finite(), "invalid transverse step");
                let samples = samples
                    .into_iter()
                    .flat_map(|p| (0..=r.order).map(move |i| p + d * i as f32))
                    .collect();
                (samples, d.length(), r.order + 1)
            } else {
                (samples, step, 1)
            };
            let start = self.anchors.len();
            for (i, p) in samples.into_iter().enumerate() {
                let hit = projector.anchor(p.as_dvec3())?;
                ensure!(
                    hit.point.distance(p.as_dvec3()) <= r.capture_mm,
                    "{} misses {name} at station {i}",
                    r.name
                );
                self.anchors.push(Anchor {
                    name: name.into(),
                    vertices: mesh.f[hit.face],
                    weights: hit.barycentric,
                });
                if active.contains(name) {
                    self.kernels.push(Kernel {
                        name: name.into(),
                        center: hit.point,
                        radius: r.support_mm,
                    });
                    let limit = self.limits.entry(name.into()).or_insert(r.max_shift_mm);
                    *limit = limit.min(r.max_shift_mm);
                }
            }
            let weights: &[f64] = match r.order {
                0 => &[1.],
                1 => &[-1., 1.],
                _ => &[1., -2., 1.],
            };
            for (j, row) in terms.iter_mut().enumerate() {
                for (i, &w) in weights.iter().enumerate() {
                    row.push((
                        start + j * stride + i,
                        sign * w / (step as f64).powi(r.order as i32),
                    ));
                }
            }
            Ok(())
        };
        attach(&r.surface, &r.path, 1.)?;
        if let Some(other) = &r.against {
            attach(other, r.reference_path.as_ref().unwrap_or(&r.path), -1.)?;
        } else {
            ensure!(
                r.reference_path.is_none(),
                "reference_path requires against"
            )
        }
        for (station, terms) in terms.into_iter().enumerate() {
            self.rows.push(Row {
                terms,
                direction,
                rule: index,
                station,
            })
        }
        Ok(())
    }
    fn matrix(&self, parts: &Objects) -> Vec<Vec<(usize, f64)>> {
        self.rows
            .iter()
            .map(|row| {
                self.kernels
                    .iter()
                    .enumerate()
                    .filter_map(|(i, k)| {
                        let mut g = 0.;
                        for &(j, w) in &row.terms {
                            let a = &self.anchors[j];
                            if k.name == a.name {
                                let m = &parts[&a.name];
                                for v in 0..3 {
                                    g += w
                                        * a.weights[v]
                                        * k.weight(m.p[a.vertices[v] as usize].as_dvec3())
                                }
                            }
                        }
                        (g.abs() > 1e-14).then_some((i, g))
                    })
                    .collect()
            })
            .collect()
    }
}
pub(super) fn run(
    parts: &mut Objects,
    fixed: &Objects,
    active: &BTreeSet<String>,
    rules: &[&Rule],
    report: &mut Deformation,
) -> Result<()> {
    let mut sys = System::default();
    let mut names = BTreeSet::new();
    for (index, r) in rules.iter().enumerate() {
        ensure!(names.insert(&r.name), "duplicate rule {}", r.name);
        sys.bind(parts, fixed, active, r, index)?;
        ensure!(sys.anchors.len() <= 1024, "too many coupled stations");
    }
    let mat = sys.matrix(parts);
    let before = sys
        .rows
        .iter()
        .map(|r| r.read(parts, fixed, &sys.anchors))
        .collect::<Vec<_>>();
    let mut delta = vec![DVec3::ZERO; sys.kernels.len()];
    let mut passes = 0;
    for pass in 0..512 {
        passes = pass + 1;
        let mut done = true;
        for (i, row) in sys.rows.iter().enumerate() {
            let r = rules[row.rule];
            let mut value = before[i];
            let mut norm = 0.;
            for &(j, a) in &mat[i] {
                value += a * delta[j].dot(row.direction);
                norm += a * a
            }
            let e = r.target - value;
            if e.abs() <= r.tolerance * 0.95 {
                continue;
            }
            ensure!(
                norm > 1e-20,
                "singular constraint {} station {}",
                r.name,
                row.station
            );
            done = false;
            let step = (e - e.signum() * r.tolerance * 0.5) / norm;
            for &(j, a) in &mat[i] {
                delta[j] += row.direction * (step * a)
            }
        }
        if done {
            break;
        }
    }
    for (name, limit) in &sys.limits {
        let m = parts.get_mut(name).unwrap();
        let local = sys
            .kernels
            .iter()
            .zip(&delta)
            .filter(|(k, _)| &k.name == name)
            .collect::<Vec<_>>();
        let points =
            m.p.iter()
                .map(|p| {
                    let x = p.as_dvec3();
                    let d = local.iter().map(|(k, v)| k.weight(x) * **v).sum::<DVec3>();
                    (x + d).as_vec3()
                })
                .collect();
        let stats = m.deform(points)?;
        ensure!(
            stats.max_move_mm as f64 <= *limit,
            "{name} exceeds displacement budget: {} > {limit}",
            stats.max_move_mm
        );
        report.changed_vertices += stats.changed_vertices;
        report.max_move_mm = report.max_move_mm.max(stats.max_move_mm);
    }
    for (i, row) in sys.rows.iter().enumerate() {
        let r = rules[row.rule];
        let actual = row.read(parts, fixed, &sys.anchors);
        let error = (actual - r.target).abs();
        ensure!(
            error <= r.tolerance,
            "{} station {} residual {error} exceeds {}",
            r.name,
            row.station,
            r.tolerance
        );
        let p = sys.anchors[row.terms[0].0].at(parts, fixed);
        report.shape_reports.push(json!({"operation":"coupled","object":r.surface,"against":r.against,"name":r.name,"station":row.station,"order":r.order,"passes":passes,"before":before[i],"after":actual,"target":r.target,"error":error,"limits_met":true,"selection":{"object":r.surface,"center_mm":p,"radius_mm":r.support_mm}}));
    }
    Ok(())
}
