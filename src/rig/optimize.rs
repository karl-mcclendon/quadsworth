use super::*;
use std::collections::BTreeSet;
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Search {
    #[serde(default)]
    pivots: Vec<Pivot>,
    #[serde(default)]
    weights: Vec<Weight>,
    #[serde(default)]
    protect: Vec<Selection>,
    rounds: usize,
    max_strain_increase: f64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Pivot {
    joint: String,
    step_mm: [f32; 3],
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Weight {
    selection: Selection,
    joints: Vec<String>,
    strength: f32,
}
fn num(v: &Value) -> f64 {
    v.as_f64().expect("numeric rig measurement")
}
fn score(eval: &Value) -> f64 {
    let poses = eval["poses"].as_object().unwrap();
    poses
        .values()
        .map(|p| num(&p["peak_strain"]) + num(&p["rms_strain"]))
        .sum::<f64>()
        / poses.len() as f64
}
pub(super) fn regression(a: &Value, b: &Value, budget: f64) -> Option<String> {
    for (key, p) in a["poses"].as_object().unwrap() {
        let q = &b["poses"][key];
        for metric in ["peak_strain", "rms_strain", "collapsed"] {
            let slack = if metric == "collapsed" { 0. } else { budget };
            if num(&q[metric]) > num(&p[metric]) + slack + 1e-6 {
                return Some(format!("{key}: {metric}"));
            }
        }
        for (i, c) in q["contacts"].as_array().unwrap().iter().enumerate() {
            let base = &p["contacts"][i];
            if measure::worse_contact(base, c) {
                return Some(format!("{key}: contact {i}"));
            }
        }
        for hit in q["self_intersections"].as_array().unwrap() {
            let base = p["self_intersections"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["object"] == hit["object"]);
            if num(&hit["pairs"]) > base.map_or(0., |r| num(&r["pairs"]))
                || base.is_some_and(|r| measure::longer(&r["length_mm"], &hit["length_mm"]))
            {
                return Some(format!("{key}: self crossing"));
            }
        }
        for (name, probe) in q["probes"].as_object().unwrap() {
            for metric in ["volume_change", "area_change"] {
                if let Some(v) = p["probes"][name][metric].as_f64()
                    && probe[metric]
                        .as_f64()
                        .is_none_or(|x| x.abs() > v.abs() + budget + 1e-6)
                {
                    return Some(format!("{key}: {name} {metric}"));
                }
            }
        }
        for (name, value) in q["attachments"].as_object().unwrap() {
            if num(&value["drift_mm"]) > num(&p["attachments"][name]["drift_mm"]) + 0.001 {
                return Some(format!("{key}: {name} drift"));
            }
        }
    }
    None
}
impl Search {
    fn variants(&self, recipe: &Recipe, scale: f32) -> Result<Vec<(Value, Recipe)>> {
        let mut trials = vec![];
        for p in &self.pivots {
            let index = recipe
                .joints
                .iter()
                .position(|j| j.name == p.joint)
                .context("unknown search joint")?;
            ensure!(
                p.step_mm.iter().all(|v| v.is_finite() && *v >= 0.),
                "expected nonnegative pivot steps"
            );
            for (axis, &step) in p.step_mm.iter().enumerate() {
                if step == 0. {
                    continue;
                }
                for delta in [-step * scale, step * scale] {
                    let mut trial = recipe.clone();
                    trial.joints[index].position_mm[axis] += delta;
                    trials.push((json!({"joint":p.joint,"axis":axis,"delta_mm":delta}), trial));
                }
            }
        }
        for w in &self.weights {
            ensure!(
                w.strength > 0. && w.strength <= 1.,
                "invalid search strength"
            );
            for joint in &w.joints {
                let mut trial = recipe.clone();
                let c = Correction {
                    selection: w.selection.clone(),
                    target: Weights::from([(joint.clone(), 1.)]),
                    strength: w.strength * scale,
                };
                trials.push((json!({"correction":c}), {
                    trial.corrections.push(c);
                    trial
                }));
            }
        }
        Ok(trials)
    }
    pub(super) fn run(&self, model: &Model, rig: &Rig, poses: &Poses) -> Result<Value> {
        let n = self.pivots.len().saturating_mul(6)
            + self.weights.iter().map(|w| w.joints.len()).sum::<usize>();
        ensure!(
            (1..=16).contains(&self.rounds)
                && n > 0
                && n <= 256 / self.rounds
                && self.max_strain_increase.is_finite()
                && self.max_strain_increase >= 0.,
            "expected 1..16 rounds, nonnegative allowed strain increase, up to 256 trials"
        );
        let parts = &model.parts;
        let names = parts.keys().map(String::as_str).collect::<BTreeSet<_>>();
        let measure = |r: &Rig| r.measure(parts, poses, &names, 0);
        let base = measure(rig)?;
        let mut best_score = score(&base);
        let mut best = rig.data.recipe.clone();
        let mut trials = Vec::new();
        let mut chosen = vec![];
        let mut fixed = Vec::new();
        for guard in &self.protect {
            let area = guard.area(parts)?;
            let indices = parts[&area.object]
                .p
                .iter()
                .enumerate()
                .filter_map(|(i, &p)| (area.weight(i, p) > 0.).then_some(i))
                .collect::<Vec<_>>();
            ensure!(!indices.is_empty(), "empty protected region");
            fixed.push((area.object, indices));
        }
        let protected = |r: &Rig| -> Result<Vec<Vec3>> {
            let mut result = Vec::new();
            if !fixed.is_empty() {
                for pose in poses.values() {
                    let mesh = r.deform(parts, pose, None)?;
                    for (name, indices) in &fixed {
                        result.extend(indices.iter().map(|&i| mesh[name].p[i]))
                    }
                }
            }
            Ok(result)
        };
        let before = protected(rig)?;
        for round in 0..self.rounds {
            let mut accepted = None;
            let candidates = self.variants(&best, 0.5f32.powi(round as i32))?;
            ensure!(!candidates.is_empty(), "no search variables");
            for (edit, candidate) in candidates {
                let current = Rig::build(model, candidate)?;
                let eval = measure(&current)?;
                let value = score(&eval);
                let mut reason = regression(&base, &eval, self.max_strain_increase);
                if reason.is_none()
                    && before
                        .iter()
                        .zip(protected(&current)?)
                        .any(|(a, b)| a.distance(b) > 1e-4)
                {
                    reason = Some("protected region moved".to_string())
                }
                if reason.is_none() && value < best_score - 1e-7 {
                    best_score = value;
                    best = current.data.recipe;
                    accepted = Some(edit.clone());
                }
                trials.push(json!({"round":round,"edit":edit,"score":value,"regression":reason}));
            }
            if let Some(edit) = accepted {
                chosen.push(edit)
            }
        }
        Ok(
            json!({"baseline_score":score(&base),"score":best_score,"improved":!chosen.is_empty(),"selected":chosen,"trials":trials,"recipe":best,"objective":"mean of per-pose peak plus area-weighted RMS strain over all objects"}),
        )
    }
}
