use super::*;
use crate::mesh::Mesh;
use std::collections::BTreeSet;
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Curve {
    Linear,
    Smooth,
    EaseOutDelta,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Driver {
    joint: String,
    axis: usize,
    range_deg: [f32; 2],
    curve: Curve,
    #[serde(default)]
    rotate_deg: Pose,
    #[serde(default)]
    fields: Vec<Field>,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Field {
    selection: Selection,
    #[serde(default)]
    protect: Vec<Selection>,
    #[serde(default)]
    delta_mm: [f32; 3],
    #[serde(default)]
    relax_iterations: u16,
    skinning: Option<Method>,
    strength: f32,
}
pub(super) fn uses_centers(recipe: &Recipe) -> bool {
    recipe
        .drivers
        .iter()
        .flat_map(|d| &d.fields)
        .any(|f| f.skinning == Some(Method::Centers))
}
impl Driver {
    pub(super) fn corrective(
        joint: String,
        axis: usize,
        range_deg: [f32; 2],
        curve: Curve,
    ) -> Self {
        Self {
            joint,
            axis,
            range_deg,
            curve,
            rotate_deg: Pose::new(),
            fields: vec![],
        }
    }
    pub(super) fn append(
        &mut self,
        selection: Selection,
        protect: Vec<Selection>,
        delta_mm: [f32; 3],
    ) {
        self.fields.push(Field {
            selection,
            protect,
            delta_mm,
            relax_iterations: 0,
            skinning: None,
            strength: 1.,
        });
    }
    pub(super) fn check(&self, ids: &BTreeMap<String, usize>) -> Result<()> {
        let [a, b] = self.range_deg;
        ensure!(
            ids.contains_key(&self.joint)
                && self.axis < 3
                && (b - a).is_finite()
                && a != b
                && self.signal(&Pose::new()) == 0.,
            "invalid driver or nonzero activation at rest: {}",
            self.joint
        );
        Ok(())
    }
    pub(super) fn signal(&self, pose: &Pose) -> f32 {
        let x = pose.get(&self.joint).map_or(0., |v| v[self.axis]);
        let [a, b] = self.range_deg;
        let t = ((x - a) / (b - a)).clamp(0., 1.);
        match self.curve {
            Curve::Linear => t,
            Curve::Smooth => t * t * (3. - 2. * t),
            Curve::EaseOutDelta => t * (1. - t) * (2. - t),
        }
    }
}
pub(super) fn validate(
    recipe: &Recipe,
    parts: &Objects,
    ids: &BTreeMap<String, usize>,
) -> Result<()> {
    for d in &recipe.drivers {
        d.check(ids)?;
        ensure!(
            !d.fields.is_empty() || !d.rotate_deg.is_empty(),
            "empty driver"
        );
        for (key, deltas) in &d.rotate_deg {
            ensure!(
                ids.contains_key(key) && Vec3::from(*deltas).is_finite(),
                "invalid driven joint {key}"
            )
        }
        for f in &d.fields {
            let area = f.selection.area(parts)?;
            area.weights(parts, &f.protect)?;
            for binding in &recipe.bindings {
                if let Binding::Rigid { objects, .. } = binding {
                    ensure!(
                        !scene::selection(parts, objects)?.contains(area.object.as_str()),
                        "cannot deform rigid part {}",
                        area.object
                    )
                }
            }
            ensure!(
                f.relax_iterations <= 256
                    && Vec3::from(f.delta_mm).is_finite()
                    && (0.0..=1.).contains(&f.strength)
                    && (f.delta_mm != [0.; 3] || f.relax_iterations > 0 || f.skinning.is_some()),
                "invalid corrective field"
            );
        }
    }
    Ok(())
}
impl Rig {
    pub(super) fn driven(&self, pose: &Pose) -> Pose {
        let mut output = pose.clone();
        for d in &self.data.recipe.drivers {
            let gain = d.signal(pose);
            for (joint, angles) in &d.rotate_deg {
                let row = output.entry(joint.clone()).or_default();
                for i in 0..3 {
                    row[i] += gain * angles[i]
                }
            }
        }
        output
    }
    pub(super) fn correct(
        &self,
        pose: &Pose,
        parts: &Objects,
        name: &str,
        m: &mut Mesh,
        palette: &skin::Palette<'_>,
    ) -> Result<()> {
        for d in &self.data.recipe.drivers {
            let gain = d.signal(pose);
            if gain == 0. || d.fields.is_empty() {
                continue;
            }
            for f in &d.fields {
                let area = f.selection.area(parts)?;
                if area.object != name {
                    continue;
                }
                let weights = area.weights(parts, &f.protect)?;
                let id = self
                    .data
                    .recipe
                    .joints
                    .iter()
                    .position(|j| j.name == d.joint)
                    .context("driver joint")?;
                let delta = palette.transforms[id].transform_vector3(Vec3::from(f.delta_mm));
                let mut target = m.p.clone();
                if let Some(method) = f.skinning {
                    for (i, value) in target.iter_mut().enumerate() {
                        if weights[i] == 0. {
                            continue;
                        }
                        let center = self.centers.get(name).map_or(Vec3::ZERO, |c| c[i]);
                        let frame = palette.blend(&self.fields[name][i], method, center)?;
                        *value = value.lerp(frame.transform_point3(parts[name].p[i]), weights[i]);
                    }
                }
                if f.relax_iterations > 0 {
                    let mut edges = BTreeSet::new();
                    for face in &m.f {
                        for i in 0..3 {
                            let a = face[i] as usize;
                            let b = face[(i + 1) % 3] as usize;
                            if weights[a] + weights[b] > 0. {
                                edges.insert((a.min(b), a.max(b)));
                            }
                        }
                    }
                    let rest = &parts[name].p;
                    for _ in 0..f.relax_iterations {
                        for &(a, b) in &edges {
                            let edge = target[b] - target[a];
                            let diff =
                                (edge - edge.normalize_or_zero() * rest[a].distance(rest[b])) * 0.5;
                            target[a] += weights[a] * diff;
                            target[b] -= weights[b] * diff;
                        }
                    }
                }
                for (i, p) in m.p.iter_mut().enumerate() {
                    *p += gain * f.strength * (target[i] - *p + weights[i] * delta)
                }
            }
        }
        Ok(())
    }
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sweep {
    from: String,
    to: String,
    steps: usize,
    max_strain: Option<f64>,
    max_volume_change: Option<f64>,
    max_drift_mm: Option<f64>,
}
impl Sweep {
    pub(super) fn generate(&self, poses: &Poses) -> Result<Poses> {
        ensure!(
            (1..=4096).contains(&self.steps),
            "expected 1 through 4096 sweep steps"
        );
        for bound in [self.max_strain, self.max_volume_change, self.max_drift_mm]
            .into_iter()
            .flatten()
        {
            ensure!(bound.is_finite() && bound >= 0., "invalid sweep bound")
        }
        let empty = Pose::new();
        let get = |s: &str| {
            if s == "Rest" {
                Ok(&empty)
            } else {
                poses
                    .get(s)
                    .with_context(|| format!("unknown endpoint {s}"))
            }
        };
        let a = get(&self.from)?;
        let b = get(&self.to)?;
        let names = a.keys().chain(b.keys()).collect::<BTreeSet<_>>();
        Ok((0..=self.steps)
            .map(|i| {
                let t = i as f32 / self.steps as f32;
                let pose = names
                    .iter()
                    .map(|&k| {
                        let v = |p: &Pose| Vec3::from(p.get(k).copied().unwrap_or_default());
                        (k.clone(), (v(a) * (1. - t) + v(b) * t).to_array())
                    })
                    .collect();
                (format!("{i:04}"), pose)
            })
            .collect())
    }
    pub(super) fn summary(&self, report: &Value) -> Result<Value> {
        let mut failures = BTreeMap::<String, Vec<[usize; 2]>>::new();
        let mut failed = 0;
        for (i, p) in report["poses"]
            .as_object()
            .context("expected samples")?
            .values()
            .enumerate()
        {
            let mut problems = vec![];
            if p["collapsed"] != 0 {
                problems.push("collapse".to_owned())
            }
            if self
                .max_strain
                .is_some_and(|n| p["peak_strain"].as_f64().unwrap() > n)
            {
                problems.push("strain".to_owned())
            }
            for hit in p["self_intersections"].as_array().unwrap() {
                if hit["pairs"].as_u64() > hit["rest_pairs"].as_u64()
                    || measure::longer(&hit["rest_length_mm"], &hit["length_mm"])
                {
                    problems.push(format!("self:{}", hit["object"]))
                }
            }
            for (k, c) in p["contacts"].as_array().unwrap().iter().enumerate() {
                let base = &report["rest_contacts"][k];
                if measure::worse_contact(base, c) {
                    problems.push(format!("contact:{k}"))
                }
            }
            for (kind, metric, bound) in [
                ("probes", "volume_change", self.max_volume_change),
                ("attachments", "drift_mm", self.max_drift_mm),
            ] {
                if let Some(max) = bound {
                    let rows = p[kind].as_object().context("expected probe results")?;
                    ensure!(!rows.is_empty(), "no {kind} for {metric}");
                    for (key, data) in rows {
                        if data[metric].as_f64().is_none_or(|v| v.abs() > max) {
                            problems.push(format!("{metric}:{key}"))
                        }
                    }
                }
            }
            if !problems.is_empty() {
                failed += 1
            }
            for problem in problems {
                let ranges = failures.entry(problem).or_default();
                if let Some(last) = ranges.last_mut()
                    && last[1] + 1 == i
                {
                    last[1] = i
                } else {
                    ranges.push([i, i])
                }
            }
        }
        Ok(
            json!({"from":self.from,"to":self.to,"steps":self.steps,"samples":self.steps+1,"failed_samples":failed,"intervals":failures,"interpolation":"component-wise intrinsic XYZ degrees; inclusive sample indices, discrete checks only"}),
        )
    }
}
