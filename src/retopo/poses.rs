use crate::{
    mesh::Mesh,
    scene::{self, Objects},
    session::Session,
};
use anyhow::{Context, Result, ensure};
use glam::{DQuat, DVec3, Vec3};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Options {
    file: PathBuf,
    #[arg(long)]
    suite: PathBuf,
    #[arg(long)]
    strict: bool,
    #[arg(long,requires_all=["angle_deg","output"])]
    snapshot: Option<String>,
    #[arg(long, allow_hyphen_values = true, requires = "snapshot")]
    angle_deg: Option<f64>,
    #[arg(
        long,
        requires = "snapshot",
        help = "Write the selected objects in one test pose as an independent inspection project"
    )]
    output: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    name: String,
    objects: Vec<String>,
    pivot_mm: DVec3,
    direction: DVec3,
    axis: DVec3,
    half_width_mm: f64,
    lateral_falloff_mm: Option<[f64; 2]>,
    radius_mm: f64,
    angles_deg: Vec<f64>,
    weight: Option<f64>,
    max_rms_mm: Option<f64>,
    max_p95_mm: Option<f64>,
    max_peak_mm: Option<f64>,
    max_compressed_fraction: Option<f64>,
    max_stretched_fraction: Option<f64>,
    max_flips: Option<usize>,
    max_self_pairs: Option<usize>,
    max_self_length_mm: Option<f64>,
}
struct Test {
    goal: Goal,
    names: BTreeSet<String>,
    rotations: Vec<DQuat>,
}
impl Test {
    fn inside(&self, p: DVec3) -> bool {
        let g = &self.goal;
        (p - g.pivot_mm).dot(g.direction).abs() <= g.half_width_mm
            && p.distance(g.pivot_mm) <= g.radius_mm
    }
    fn blend(&self, p: DVec3) -> (f64, DVec3) {
        let g = &self.goal;
        let offset = p - g.pivot_mm;
        let distance = offset.dot(g.direction);
        let u = (0.5 + 0.5 * distance / g.half_width_mm).clamp(0., 1.);
        let w = u * u * (3. - 2. * u);
        let gradient = g.direction * (3. * u * (1. - u) / g.half_width_mm);
        if let Some([inner, outer]) = g.lateral_falloff_mm {
            let lateral = offset - g.direction * distance;
            let v = ((outer - lateral.length()) / (outer - inner)).clamp(0., 1.);
            let fade = v * v * (3. - 2. * v);
            let derivative = lateral.normalize_or_zero() * (-6. * v * (1. - v) / (outer - inner));
            (w * fade, gradient * fade + w * derivative)
        } else {
            (w, gradient)
        }
    }
    fn bend(&self, p: DVec3, q: DQuat) -> DVec3 {
        let v = p - self.goal.pivot_mm;
        p + (q * v - v) * self.blend(p).0
    }
    fn tangent(&self, p: DVec3, v: DVec3, q: DQuat) -> DVec3 {
        let (w, s) = self.blend(p);
        let r = p - self.goal.pivot_mm;
        v + (q * v - v) * w + (q * r - r) * s.dot(v)
    }
    fn posed(&self, m: &Mesh, q: DQuat) -> Mesh {
        Mesh {
            p: m.p
                .iter()
                .map(|p| self.bend(p.as_dvec3(), q).as_vec3())
                .collect(),
            f: m.f.clone(),
            ..Mesh::default()
        }
    }
    fn measure(&self, tri: [DVec3; 3], q: DQuat) -> Sample {
        let [a, b, c] = tri;
        let p = (a + b + c) / 3.;
        let [x, y, z] = tri.map(|v| self.bend(v, q));
        let area = (b - a).cross(c - a).length() * 0.5;
        let normal = (y - x).cross(z - x);
        let reference = self.tangent(p, b - a, q).cross(self.tangent(p, c - a, q));
        Sample {
            area,
            error: self.bend(p, q).distance((x + y + z) / 3.),
            ratio: normal.length() / (2. * area),
            flip: normal.dot(reference) <= 0.,
        }
    }
}
struct Sample {
    area: f64,
    error: f64,
    ratio: f64,
    flip: bool,
}

#[derive(Default)]
pub(crate) struct Suite(Vec<Test>);
impl Suite {
    pub fn read(path: &Path, parts: &Objects) -> Result<Self> {
        let goals: Vec<Goal> = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(!goals.is_empty(), "empty pose suite");
        let mut seen = BTreeSet::new();
        let mut tests = vec![];
        for mut g in goals {
            ensure!(
                !g.name.trim().is_empty() && seen.insert(g.name.clone()),
                "empty or duplicate bend name"
            );
            ensure!(
                g.pivot_mm.is_finite()
                    && [g.radius_mm, g.half_width_mm, g.weight.unwrap_or(1.)]
                        .iter()
                        .all(|v| v.is_finite() && *v > 0.)
                    && g.weight.unwrap_or(1.) <= 1e6
                    && g.lateral_falloff_mm.is_none_or(|[inner, outer]| inner >= 0.
                        && outer.is_finite()
                        && outer > inner),
                "invalid region or priority for {}",
                g.name
            );
            g.direction = g
                .direction
                .try_normalize()
                .context("invalid bend direction")?;
            g.axis = g.axis.try_normalize().context("invalid axis")?;
            ensure!(
                [
                    g.max_rms_mm,
                    g.max_p95_mm,
                    g.max_peak_mm,
                    g.max_self_length_mm
                ]
                .into_iter()
                .flatten()
                .all(|v| v.is_finite() && v >= 0.)
                    && [g.max_compressed_fraction, g.max_stretched_fraction]
                        .into_iter()
                        .flatten()
                        .all(|v| (0.0..=1.0).contains(&v)),
                "invalid limits for {}",
                g.name
            );
            ensure!(!g.angles_deg.is_empty(), "missing angles for {}", g.name);
            let mut rotations = vec![];
            for (i, &angle) in g.angles_deg.iter().enumerate() {
                ensure!(
                    angle.abs() <= 180. && angle != 0. && !g.angles_deg[..i].contains(&angle),
                    "invalid or duplicate angle for {}",
                    g.name
                );
                rotations.push(DQuat::from_axis_angle(g.axis, angle.to_radians()));
            }
            let names = scene::selection(parts, &g.objects)?
                .into_iter()
                .map(str::to_owned)
                .collect();
            tests.push(Test {
                goal: g,
                names,
                rotations,
            });
        }
        Ok(Self(tests))
    }
    pub fn objects(&self) -> Vec<String> {
        self.0
            .iter()
            .flat_map(|t| t.names.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn eligible(&self, name: &str, p: Vec3) -> bool {
        self.0.iter().any(|t| {
            t.names.contains(name) && p.as_dvec3().distance(t.goal.pivot_mm) <= t.goal.radius_mm
        })
    }
    pub fn gain(&self, name: &str, edge: [Vec3; 2], opposite: [Vec3; 2]) -> f64 {
        let [a, b] = edge.map(|v| v.as_dvec3());
        let mid = a.midpoint(b);
        let mut score = 0.;
        for t in &self.0 {
            if !t.names.contains(name)
                || [a, b]
                    .iter()
                    .any(|v| v.distance(t.goal.pivot_mm) > t.goal.radius_mm)
            {
                continue;
            }
            for &q in &t.rotations {
                let mut gain = 0.;
                for c in opposite.map(|v| v.as_dvec3()) {
                    if !t.inside((a + b + c) / 3.) {
                        continue;
                    }
                    let old = t.measure([a, b, c], q);
                    let x = t.measure([a, mid, c], q);
                    let y = t.measure([mid, b, c], q);
                    if (!old.flip && (x.flip || y.flip)) || x.ratio < 1e-6 || y.ratio < 1e-6 {
                        return 0.;
                    }
                    gain +=
                        old.area * (old.error.powi(2) - (x.error.powi(2) + y.error.powi(2)) * 0.5);
                }
                if gain < -1e-10 {
                    return 0.;
                }
                score += gain * t.goal.weight.unwrap_or(1.) / t.rotations.len() as f64;
            }
        }
        score
    }
    pub fn regressions(&self, before: &Value, after: &Value) -> Vec<Value> {
        let mut regressions = vec![];
        for (a, b) in before["checks"]
            .as_array()
            .unwrap()
            .iter()
            .zip(after["checks"].as_array().unwrap())
        {
            if b["rms_mm"].as_f64().unwrap() > a["rms_mm"].as_f64().unwrap() + 1e-7
                || b["flips"].as_u64() > a["flips"].as_u64()
            {
                regressions.push(json!({"name":a["name"],"angle_deg":a["angle_deg"],"before_rms_mm":a["rms_mm"],"after_rms_mm":b["rms_mm"],"before_flips":a["flips"],"after_flips":b["flips"]}));
            }
        }
        regressions
    }
    pub fn evaluate(&self, parts: &Objects) -> Result<Value> {
        let mut checks = vec![];
        for t in &self.0 {
            let g = &t.goal;
            for (&deg, &q) in g.angles_deg.iter().zip(&t.rotations) {
                let (mut area, mut squared, mut compressed, mut stretched, mut flips) =
                    (0., 0., 0., 0., 0usize);
                let mut self_pairs = 0;
                let mut self_length = 0.;
                let mut crossings = vec![];
                let mut errors = vec![];
                let mut worst = vec![];
                let mut missing = vec![];
                for name in &t.names {
                    let m = &parts[name];
                    let posed = t.posed(m, q);
                    ensure!(
                        posed.p.iter().all(|p| p.is_finite()),
                        "pose exceeds coordinate range"
                    );
                    let (count, hit, length) = crate::crossings::Guard::new(&posed, 0.).self_hits();
                    self_pairs += count;
                    self_length += length;
                    if count > 0 {
                        crossings.push(json!({"object":name,"pairs":count,"length_mm":length,"posed_point_mm":hit}));
                    }
                    let mut max_error = -1.;
                    let mut point = DVec3::ZERO;
                    for f in &m.f {
                        let tri = f.map(|v| m.p[v as usize].as_dvec3());
                        let p = tri.iter().sum::<DVec3>() / 3.;
                        if !t.inside(p) {
                            continue;
                        }
                        let s = t.measure(tri, q);
                        ensure!(
                            s.area > 0. && s.error.is_finite() && s.ratio.is_finite(),
                            "invalid pose sample on {name}"
                        );
                        area += s.area;
                        squared += s.area * s.error.powi(2);
                        if s.ratio < 0.5 {
                            compressed += s.area;
                        }
                        if s.ratio > 2. {
                            stretched += s.area;
                        }
                        flips += usize::from(s.flip);
                        errors.push((s.error, s.area));
                        if s.error > max_error {
                            max_error = s.error;
                            point = p;
                        }
                    }
                    if max_error < 0. {
                        missing.push(name);
                    } else {
                        worst.push((max_error,json!({"objects":[name],"center_mm":point,"radius_mm":g.radius_mm.min(g.half_width_mm),"error_mm":max_error})));
                    }
                }
                ensure!(!errors.is_empty(), "no triangles inside bend {}", g.name);
                errors.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                worst.sort_by(|a, b| b.0.total_cmp(&a.0));
                let peak = errors.last().unwrap().0;
                let rms = (squared / area).sqrt();
                let mut sum = 0.;
                let p95 = errors
                    .iter()
                    .find(|(_, a)| {
                        sum += a;
                        sum >= 0.95 * area
                    })
                    .unwrap()
                    .0;
                let passed = missing.is_empty()
                    && [
                        (rms, g.max_rms_mm),
                        (p95, g.max_p95_mm),
                        (peak, g.max_peak_mm),
                        (compressed / area, g.max_compressed_fraction),
                        (stretched / area, g.max_stretched_fraction),
                    ]
                    .iter()
                    .all(|(v, limit)| limit.is_none_or(|x| *v <= x))
                    && g.max_flips.is_none_or(|n| flips <= n)
                    && g.max_self_pairs.is_none_or(|n| self_pairs <= n)
                    && g.max_self_length_mm.is_none_or(|n| self_length <= n);
                checks.push(json!({"name":g.name,"angle_deg":deg,"samples":errors.len(),"area_mm2":area,"rms_mm":rms,"p95_mm":p95,"peak_mm":peak,"compressed_fraction":compressed/area,"stretched_fraction":stretched/area,"flips":flips,"self_pairs":self_pairs,"self_length_mm":self_length,"self_intersections":crossings,"unsampled":missing,"passed":passed,"findings":worst.into_iter().take(12).map(|v|v.1).collect::<Vec<_>>()}));
            }
        }
        Ok(
            json!({"passed":checks.iter().all(|c|c["passed"]==true),"poses_tested":checks.len(),"checks":checks,"method":"independent smoothstep linear blends, area-weighted rest centroids","not_measured":["rig_weights","inter_object_collisions","coplanar_overlaps","combinations"]}),
        )
    }
}
impl Options {
    pub fn run(&self, no_cache: bool) -> Result<()> {
        let (model, _) = Session::default().model(&self.file, &[], no_cache)?;
        let suite = Suite::read(&self.suite, &model.parts)?;
        let mut report = suite.evaluate(&model.parts)?;
        report["revision"] = json!(model.key.to_hex().to_string());
        let ok = !self.strict || report["passed"] == true;
        if ok
            && let (Some(name), Some(deg), Some(path)) =
                (&self.snapshot, self.angle_deg, &self.output)
        {
            crate::extension(path, "qw")?;
            let t = suite
                .0
                .iter()
                .find(|t| &t.goal.name == name)
                .context("unknown bend")?;
            let i = t
                .goal
                .angles_deg
                .iter()
                .position(|&a| a == deg)
                .context("angle absent from suite")?;
            let mut edits = vec![];
            for key in &t.names {
                let m = &model.parts[key];
                let posed = t.posed(m, t.rotations[i]);
                let data = super::Indexed {
                    name: key.clone(),
                    shading_normals: posed.normals(),
                    finish: m.finish.clone(),
                    cleanup_plan: None,
                    positions: posed.p,
                    triangles: posed.f,
                    mask: m.mask.clone(),
                    marks: m.marks.clone(),
                    colors: m.colors.clone(),
                    surface: None,
                };
                data.build()?;
                edits.push(scene::Edit::Indexed(Box::new(data)));
            }
            let project = scene::Project {
                version: scene::Project::VERSION,
                source: None,
                primitive: None,
                cursor: 1,
                history: vec![scene::Edit::Group {
                    name: format!("pose {name} {deg}"),
                    edits,
                }],
            };
            crate::project::create(&project, path)?;
            report["snapshot"] = json!(path);
        }
        println!("{report}");
        ensure!(ok, "pose limits unmet");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lateral_isolation_preserves_stationary_points_and_tangents() {
        let goal:Goal=serde_json::from_value(json!({"name":"test","objects":["part"],"pivot_mm":[0,0,0],"direction":[1,0,0],"axis":[0,0,1],"angles_deg":[60],"half_width_mm":5,"radius_mm":25,"lateral_falloff_mm":[4,8]})).unwrap();
        let t = Test {
            goal,
            names: BTreeSet::new(),
            rotations: vec![],
        };
        let q = DQuat::from_rotation_z(1.);
        let fixed = DVec3::new(10., 9., 0.);
        assert_eq!(t.bend(fixed, q), fixed);
        let moving = DVec3::new(10., 2., 0.);
        assert!(t.bend(moving, q).distance(q * moving) < 1e-10);
        let p = DVec3::new(2., 6., 1.);
        let v = DVec3::new(1., -2., 3.);
        let finite = (t.bend(p + v * 1e-5, q) - t.bend(p - v * 1e-5, q)) / 2e-5;
        assert!(t.tangent(p, v, q).distance(finite) < 1e-7);
    }
}
