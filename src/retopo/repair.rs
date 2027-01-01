use super::{Plan, Rule, build_one, reduce::Series, remesh::Check, solve, views::Views};
use crate::{
    relations::Relations,
    scene::{self, Objects},
};
use anyhow::Result;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Work<'a> {
    pub src: &'a Objects,
    pub target: &'a mut Objects,
    pub stats: &'a mut [Check],
    pub series: &'a mut [Series],
    pub counts: &'a mut [usize],
    pub plan: &'a mut Plan,
    pub views: &'a Views,
}

fn failures(status: &Value) -> BTreeSet<(String, String)> {
    let mut failures = BTreeSet::new();
    for c in status["checks"].as_array().unwrap() {
        for r in c["results"].as_array().unwrap() {
            if r["passed"] == false {
                failures.insert((
                    c["name"].as_str().unwrap().to_owned(),
                    r["object"].as_str().unwrap().to_owned(),
                ));
            }
        }
    }
    failures
}

fn rules(
    status: &Value,
    suite: &Relations,
    geometry: &Objects,
    scale: f64,
    strength: f64,
    guard: bool,
) -> Result<BTreeMap<String, Vec<Rule>>> {
    let mut proposals = BTreeMap::<String, Vec<Rule>>::new();
    for check in status["checks"].as_array().unwrap() {
        let lo = suite.minimum(check["name"].as_str().unwrap())?;
        for r in check["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["passed"] == false)
        {
            let a = r["object"].as_str().unwrap();
            let b = r["against"].as_str().unwrap();
            let crossings = r["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r == "crossings");
            let mut locations = vec![];
            let length = |name: &str| {
                let m = &geometry[name];
                let [l, h] = m.bounds();
                (h - l).length() as f64 / (m.f.len() as f64).sqrt()
            };
            let p: Vec3 = serde_json::from_value(r["point_mm"].clone())?;
            let q: Vec3 = serde_json::from_value(r["target_mm"].clone())?;
            let range = (length(a).min(length(b)) * 3.)
                .max(p.distance(q) as f64 * 1.25)
                .max(1e-4);
            if crossings {
                for pair in r["crossing_pairs"].as_array().unwrap() {
                    let [l, h]: [Vec3; 2] = serde_json::from_value(pair["bounds_mm"].clone())?;
                    let mid = l.midpoint(h);
                    let axis = (h - l).max_position();
                    let radius = range.max((h - l)[axis] as f64 * 0.215);
                    let mut v = Vec3::ZERO;
                    v[axis] = (h - l)[axis] * 0.44;
                    let against = pair["against"].as_str().unwrap();
                    locations.push((mid - v, radius, against));
                    if v.length() as f64 > radius * 0.6 {
                        locations.push((mid + v, radius, against));
                    }
                }
            }
            if locations.is_empty() {
                locations.push((p.midpoint(q), range, b));
            }
            for (point, radius, peer) in locations {
                for (name, other) in [(a, peer), (peer, a)] {
                    if name == peer && !crossings && guard {
                        continue;
                    }
                    let proposals = proposals.entry(name.to_owned()).or_default();
                    if guard
                        && lo >= 0.
                        && !proposals
                            .iter()
                            .any(|r| r.against.iter().any(|v| v == other))
                    {
                        proposals.push(Rule {
                            objects: vec![name.to_owned()],
                            against: vec![other.to_owned()],
                            gap_mm: Some(lo),
                            ..Rule::default()
                        });
                    }
                    if !proposals.iter().any(|r| {
                        r.center_mm
                            .is_some_and(|p| (p.distance(point) as f64) < radius * scale * 0.85)
                    }) {
                        proposals.push(Rule {
                            objects: vec![name.to_owned()],
                            center_mm: Some(point),
                            radius_mm: Some(radius * scale),
                            weight: Some(strength),
                            ..Rule::default()
                        });
                    }
                }
            }
        }
    }
    Ok(proposals)
}

impl Work<'_> {
    pub fn run(&mut self, suite: &Relations) -> Result<Value> {
        let mut status = suite.evaluate(self.target)?;
        let mut failed = failures(&status);
        let initial = failed.len();
        let mut attempts = vec![];
        let mut applied = vec![];
        let index: BTreeMap<_, _> = self
            .src
            .keys()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect();
        let mut guards = 0;
        for (scale, strength, guard) in [
            (1., 48., true),
            (0.75, 32., true),
            (1., 48., false),
            (0.5, 12., false),
            (1.6, 96., false),
            (1.35, 8., true),
        ] {
            if failed.is_empty() {
                break;
            }
            let changes = rules(&status, suite, self.target, scale, strength, guard)?;
            let mut trials = vec![];
            for (name, extra) in changes {
                let i = index[name.as_str()];
                if self.counts[i] == 0 {
                    continue;
                }
                let fixed = self.target[&name].f.len();
                let mut matched: Vec<_> = self
                    .plan
                    .rules
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.objects.iter().any(|p| scene::matches(&name, p)))
                    .collect();
                let start = self.plan.rules.len();
                matched.extend(extra.iter().enumerate().map(|(k, r)| (start + k, r)));
                let seq = match solve(
                    &name,
                    &self.src[&name],
                    &matched,
                    fixed,
                    self.src,
                    self.views,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        attempts.push(json!({"object":name,"rejected":e.to_string()}));
                        continue;
                    }
                };
                guards += seq.blocked;
                if seq.steps.len() != self.counts[i]
                    || (0..extra.len()).any(|k| !seq.hits.contains(&(start + k)))
                {
                    continue;
                }
                let (m, stats) = build_one(&name, &self.src[&name], &seq, self.counts[i])?;
                let old = self.target.insert(name.clone(), m).unwrap();
                trials.push((i, name, old, seq, stats, extra));
            }
            if trials.is_empty() {
                continue;
            }
            let next = suite.evaluate(self.target)?;
            let remaining = failures(&next);
            let keep = remaining.len() < failed.len()
                && remaining.is_subset(&failed)
                && super::audit(self.target).is_ok()
                && self.views.evaluate(self.target, 0)?["passed"] == true;
            attempts.push(json!({"candidate_objects":trials.len(),"weight":strength,"radius_scale":scale,"guarded":guard,"remaining":remaining.len(),"kept":keep,"regressed":remaining.difference(&failed).collect::<Vec<_>>()}));
            for (i, name, old, seq, stat, extra) in trials {
                if keep {
                    self.stats[i] = stat;
                    self.series[i] = seq;
                    applied.extend(extra.iter().map(|r| json!(r)));
                    self.plan.rules.extend(extra);
                } else {
                    self.target.insert(name, old);
                }
            }
            if keep {
                failed = remaining;
                status = next;
            }
        }
        let mut residual = vec![];
        for check in status["checks"].as_array().unwrap() {
            for r in check["results"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["passed"] == false)
            {
                residual.push(json!({"check":check["name"],"contact":r}));
            }
        }
        Ok(
            json!({"initial_failed_pairs":initial,"remaining_pairs":failed.len(),"passed":status["passed"],"failed_checks":status["failed"],"guard_rejections":guards,"attempts":attempts,"applied_rules":applied,"unresolved":residual}),
        )
    }
}
