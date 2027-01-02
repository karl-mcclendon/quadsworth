mod contact;
mod solve;

use super::*;
use contact::Patch;
use glam::{DMat3, DVec3, Mat3};
use solve::{Row, State};
use std::collections::BTreeSet;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    joint: String,
    axis: usize,
    range_deg: [f32; 2],
    curve: motion::Curve,
    regions: Option<Vec<Selection>>,
    #[serde(default)]
    protect: Vec<Selection>,
    #[serde(default)]
    targets: Vec<Target>,
    #[serde(default)]
    contacts: Vec<ContactBand>,
    max_fields: usize,
    max_delta_mm: f64,
    max_strain_increase: f64,
    tolerance_mm: f64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Target {
    pose: String,
    selection: Selection,
    goal: Goal,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Goal {
    PositionMm([f64; 3]),
    OffsetMm([f64; 3]),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ContactBand {
    #[serde(default)]
    poses: BTreeSet<String>,
    selection: Selection,
    against: Selection,
    direction: [f64; 3],
    min_mm: f64,
    max_mm: Option<f64>,
}
struct Basis {
    name: String,
    selection: Selection,
    protect: Vec<Selection>,
    weights: Vec<f32>,
}
struct Point {
    name: String,
    weights: Vec<(usize, f64)>,
    desired: DVec3,
    index: usize,
}
struct Band {
    a: Patch,
    b: Patch,
    direction: DVec3,
    min: f64,
    max: Option<f64>,
    index: usize,
}
struct Frame<'a> {
    name: &'a str,
    start: BTreeMap<String, Vec<DVec3>>,
    basis: &'a [Basis],
    transform: DMat3,
    points: Vec<Point>,
    bands: Vec<&'a Band>,
    tolerance: f64,
}
fn mean(p: &[DVec3], weights: &[(usize, f64)]) -> DVec3 {
    weights.iter().map(|&(i, w)| p[i] * w).sum()
}
impl Frame<'_> {
    fn response(&self, name: &str, weights: &[(usize, f64)], axis: DVec3) -> Vec<DVec3> {
        let local = self.transform.transpose() * axis;
        self.basis
            .iter()
            .map(|b| {
                if b.name != name {
                    DVec3::ZERO
                } else {
                    local
                        * weights
                            .iter()
                            .map(|&(i, w)| w * b.weights[i] as f64)
                            .sum::<f64>()
                }
            })
            .collect()
    }
    fn evaluate(&self, x: &[DVec3], state: &mut State) {
        let mut posed = self.start.clone();
        for (b, &delta) in self.basis.iter().zip(x) {
            if delta == DVec3::ZERO {
                continue;
            }
            if let Some(points) = posed.get_mut(&b.name) {
                let step = self.transform * delta;
                for (p, &w) in points.iter_mut().zip(&b.weights) {
                    *p += step * w as f64
                }
            }
        }
        for t in &self.points {
            let at = mean(&posed[&t.name], &t.weights);
            let diff = t.desired - at;
            let met = diff.length() <= self.tolerance;
            state.unmet += usize::from(!met);
            state.results.push(json!({"pose":self.name,"target":t.index,"position_mm":at,"residual_mm":diff,"met":met}));
            for (i, axis) in DVec3::AXES.into_iter().enumerate() {
                state.rows.push(Row {
                    jac: self.response(&t.name, &t.weights, axis),
                    error: diff[i],
                });
            }
        }
        for c in &self.bands {
            let a = &posed[&c.a.name];
            let b = &posed[&c.b.name];
            let Some(hit) = contact::gap(&c.a, &c.b, a, b, c.direction) else {
                state.unmet += 1;
                state.missing += 1;
                state.results.push(json!({"pose":self.name,"contact":c.index,"met":false,"missing":"projected_overlap"}));
                continue;
            };
            let gap = hit.gap;
            let met = gap >= c.min - 1e-6 && c.max.is_none_or(|m| gap <= m + 1e-6);
            state.unmet += usize::from(!met);
            state.penetrating |= gap < -1e-6;
            state.results.push(json!({"pose":self.name,"contact":c.index,"gap_mm":gap,"at_mm":mean(a,&hit.a),"against_mm":mean(b,&hit.b),"met":met}));
            let inset = c
                .max
                .map_or(self.tolerance, |m| ((m - c.min) * 0.5).min(self.tolerance));
            let desired = if gap < c.min {
                c.min + inset
            } else if let Some(max) = c.max.filter(|m| gap > *m) {
                max - inset
            } else {
                gap
            };
            let mut jac = self.response(&c.b.name, &hit.b, c.direction);
            for (v, w) in jac
                .iter_mut()
                .zip(self.response(&c.a.name, &hit.a, c.direction))
            {
                *v -= w
            }
            state.rows.push(Row {
                jac,
                error: desired - gap,
            });
        }
    }
}

fn evaluate(frames: &[Frame], x: &[DVec3]) -> State {
    let mut state = State::default();
    for frame in frames {
        frame.evaluate(x, &mut state)
    }
    state
}

impl Plan {
    fn basis(&self, parts: &Objects, rig: &Rig) -> Result<Vec<Basis>> {
        let mut fixed: BTreeMap<String, Vec<Selection>> = BTreeMap::new();
        for s in &self.protect {
            let a = s.area(parts)?;
            ensure!(
                parts[&a.object]
                    .p
                    .iter()
                    .enumerate()
                    .any(|(i, &p)| a.weight(i, p) > 0.),
                "empty protected region"
            );
            fixed.entry(a.object).or_default().push(s.clone());
        }
        let mut rigid = BTreeSet::new();
        for binding in &rig.data.recipe.bindings {
            if let Binding::Rigid { objects, .. } = binding {
                rigid.extend(scene::selection(parts, objects)?);
            }
        }
        let mut fields = vec![];
        let mut seen = BTreeSet::new();
        let selections = match &self.regions {
            Some(explicit) => explicit.iter().collect::<Vec<_>>(),
            None => self
                .targets
                .iter()
                .map(|t| &t.selection)
                .chain(
                    self.contacts
                        .iter()
                        .flat_map(|c| [&c.selection, &c.against]),
                )
                .collect(),
        };
        for s in selections {
            let a = s.area(parts)?;
            if rigid.contains(a.object.as_str()) {
                ensure!(self.regions.is_none(), "rigid fit region {}", a.object);
                continue;
            }
            if self.regions.is_none()
                && a.spatial()
                && !seen.insert((
                    a.object.clone(),
                    a.center.to_array().map(f32::to_bits),
                    a.radius.to_bits(),
                ))
            {
                continue;
            }
            ensure!(fields.len() < 256, "expected at most 256 fit regions");
            let protect = fixed.get(&a.object).cloned().unwrap_or_default();
            let weights = a.weights(parts, &protect)?;
            fields.push(Basis {
                name: a.object,
                selection: s.clone(),
                protect,
                weights,
            });
        }
        ensure!(
            fixed.keys().all(|n| fields.iter().any(|b| &b.name == n)),
            "protection outside fitted objects"
        );
        ensure!(!fields.is_empty(), "no movable fit regions");
        Ok(fields)
    }
    fn bands(&self, parts: &Objects, poses: &Poses) -> Result<Vec<Band>> {
        self.contacts
            .iter()
            .enumerate()
            .map(|(index, c)| {
                ensure!(
                    c.poses.iter().all(|n| poses.contains_key(n)),
                    "unknown sample in contact {index}"
                );
                ensure!(
                    c.min_mm.is_finite()
                        && c.min_mm >= 0.
                        && c.max_mm.is_none_or(|m| m.is_finite() && m >= c.min_mm),
                    "invalid contact band {index}"
                );
                let direction = DVec3::from(c.direction)
                    .try_normalize()
                    .context("invalid contact direction")?;
                let a = Patch::new(&c.selection, parts)?;
                let b = Patch::new(&c.against, parts)?;
                a.distinct(&b)?;
                Ok(Band {
                    a,
                    b,
                    direction,
                    min: c.min_mm,
                    max: c.max_mm,
                    index,
                })
            })
            .collect()
    }
    fn frames<'a>(
        &self,
        model: &Model,
        rig: &Rig,
        poses: &'a Poses,
        basis: &'a [Basis],
        bands: &'a [Band],
        driver: &motion::Driver,
    ) -> Result<Vec<Frame<'a>>> {
        let parts = &model.parts;
        let joint = rig
            .data
            .recipe
            .joints
            .iter()
            .position(|j| j.name == self.joint)
            .context("missing driver joint")?;
        for target in &self.targets {
            ensure!(
                poses.contains_key(&target.pose),
                "unknown fit sample {}",
                target.pose
            )
        }
        let mut frames = vec![];
        for (name, pose) in poses {
            let active: Vec<_> = bands
                .iter()
                .filter(|b| {
                    let at = &self.contacts[b.index].poses;
                    at.is_empty() || at.contains(name)
                })
                .collect();
            if active.is_empty() && !self.targets.iter().any(|t| &t.pose == name) {
                continue;
            }
            let mesh = rig.deform(parts, pose, None)?;
            let transform = Mat3::from(rig.transforms(pose)[joint].matrix3).as_dmat3()
                * driver.signal(pose) as f64;
            let mut start = BTreeMap::new();
            let mut add = |n: &str| {
                start
                    .entry(n.to_owned())
                    .or_insert_with(|| mesh[n].p.iter().map(|v| v.as_dvec3()).collect::<Vec<_>>());
            };
            for b in &active {
                add(&b.a.name);
                add(&b.b.name)
            }
            let mut points = vec![];
            for (index, t) in self
                .targets
                .iter()
                .enumerate()
                .filter(|(_, t)| &t.pose == name)
            {
                let area = t.selection.area(parts)?;
                let mut weights: Vec<_> = parts[&area.object]
                    .p
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| (i, area.weight(i, p) as f64))
                    .filter(|(_, w)| *w > 0.)
                    .collect();
                let total: f64 = weights.iter().map(|p| p.1).sum();
                ensure!(total > 0., "empty target {index}");
                for (_, w) in &mut weights {
                    *w /= total
                }
                add(&area.object);
                let desired = match t.goal {
                    Goal::PositionMm(p) => DVec3::from(p),
                    Goal::OffsetMm(d) => {
                        DVec3::from(d)
                            + weights
                                .iter()
                                .map(|&(i, w)| mesh[&area.object].p[i].as_dvec3() * w)
                                .sum::<DVec3>()
                    }
                };
                ensure!(desired.is_finite(), "nonfinite target {index}");
                points.push(Point {
                    name: area.object,
                    weights,
                    desired,
                    index,
                });
            }
            frames.push(Frame {
                name,
                start,
                basis,
                transform,
                points,
                bands: active,
                tolerance: self.tolerance_mm,
            });
        }
        Ok(frames)
    }
    pub(super) fn run(
        &self,
        model: &Model,
        rig: &Rig,
        poses: &Poses,
        sweep: Option<&motion::Sweep>,
        baseline: &Value,
    ) -> Result<Value> {
        ensure!(
            (1..=256).contains(&self.max_fields)
                && (1..=4096).contains(&(self.targets.len() + self.contacts.len()))
                && self.max_delta_mm.is_finite()
                && self.max_delta_mm > 0.
                && self.max_delta_mm <= f32::MAX as f64
                && self.max_strain_increase.is_finite()
                && self.max_strain_increase >= 0.
                && self.tolerance_mm.is_finite()
                && self.tolerance_mm > 0.,
            "invalid fit budget or empty constraints"
        );
        let ids = rig
            .data
            .recipe
            .joints
            .iter()
            .enumerate()
            .map(|(i, j)| (j.name.clone(), i))
            .collect();
        let mut driver = motion::Driver::corrective(
            self.joint.clone(),
            self.axis,
            self.range_deg,
            self.curve.clone(),
        );
        driver.check(&ids)?;
        let parts = &model.parts;
        let basis = self.basis(parts, rig)?;
        let bands = self.bands(parts, poses)?;
        let mut frames = self.frames(model, rig, poses, &basis, &bands, &driver)?;
        let before = evaluate(&frames, &[]);
        let x = solve::solve(self, &frames, basis.len());
        let mut selected = vec![];
        for (index, (b, delta)) in basis.iter().zip(x).enumerate() {
            let d = delta.as_vec3();
            if d.length_squared() > 1e-14 {
                driver.append(b.selection.clone(), b.protect.clone(), d.to_array());
                selected.push(json!({"region":index,"selection":b.selection,"delta_mm":d}));
            }
        }
        let mut recipe = rig.data.recipe.clone();
        if !selected.is_empty() {
            recipe.drivers.push(driver)
        }
        let declared = recipe.contacts.len();
        for band in &bands {
            let (a, b) = (&band.a.name, &band.b.name);
            let matches = |object: &str, patterns: &[String]| {
                patterns.iter().any(|p| scene::matches(object, p))
            };
            if a != b
                && !recipe.contacts.iter().any(|pair| {
                    (matches(a, &pair.objects) && matches(b, &pair.against))
                        || (matches(b, &pair.objects) && matches(a, &pair.against))
                })
            {
                recipe.contacts.push(Contact {
                    objects: vec![a.clone()],
                    against: vec![b.clone()],
                });
            }
        }
        let guards = &recipe.contacts[declared..];
        let guarded = if guards.is_empty() {
            None
        } else {
            let mut input = rig.data.recipe.clone();
            input.contacts.extend_from_slice(guards);
            Some(Rig::build(model, input)?)
        };
        let mut candidate = Rig::build(model, recipe)?;
        for f in &mut frames {
            let posed = candidate.deform(parts, &poses[f.name], None)?;
            for (name, p) in &mut f.start {
                *p = posed[name].p.iter().map(|v| v.as_dvec3()).collect()
            }
        }
        let after = evaluate(&frames, &[]);
        let names = parts.keys().map(String::as_str).collect();
        let guarded_eval = guarded
            .as_ref()
            .map(|r| r.measure(parts, poses, &names, 0))
            .transpose()?;
        let baseline = guarded_eval.as_ref().unwrap_or(baseline);
        let trial = candidate.measure(parts, poses, &names, 0)?;
        let mut failures = vec![];
        if let Some(reason) = optimize::regression(baseline, &trial, self.max_strain_increase) {
            failures.push(reason);
        }
        let extra: Poses = rig
            .data
            .recipe
            .poses
            .iter()
            .filter(|(key, p)| poses.get(*key) != Some(*p))
            .map(|(n, p)| (n.clone(), p.clone()))
            .collect();
        if !extra.is_empty() {
            let base = guarded
                .as_ref()
                .unwrap_or(rig)
                .measure(parts, &extra, &names, 0)?;
            let result = candidate.measure(parts, &extra, &names, 0)?;
            if let Some(reason) = optimize::regression(&base, &result, self.max_strain_increase) {
                failures.push(format!("stored: {reason}"))
            }
        }
        let summary = sweep.map(|s| s.summary(&trial)).transpose()?;
        if summary.as_ref().is_some_and(|v| v["failed_samples"] != 0) {
            failures.push("sweep".into());
        }
        if after.penetrating {
            failures.push("penetration".into())
        }
        if after.missing > 0 {
            failures.push("missing_contact".into())
        }
        let checked_pairs = candidate.data.recipe.contacts.split_off(declared);
        let accepted = after.unmet == 0 && failures.is_empty();
        let peaks = |key: &str| {
            trial["poses"]
                .as_object()
                .unwrap()
                .values()
                .filter_map(|v| v[key].as_f64())
                .reduce(f64::max)
        };
        Ok(
            json!({"accepted":accepted,"additional_contact_checks":checked_pairs,"selected":selected,"unmet":after.unmet,"failures":failures,
            "before":before.results,"after":after.results,"samples":poses.len(),"additional_stored":extra.keys().collect::<Vec<_>>(),
            "peak_strain":peaks("peak_strain"),"max_rms_strain":peaks("rms_strain"),"sweep":summary,
            "recipe":accepted.then_some(&candidate.data.recipe)}),
        )
    }
}
