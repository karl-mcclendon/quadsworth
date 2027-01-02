use crate::{
    probe,
    regions::{self, Region},
    scene::{self, Objects},
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(schemars::JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Suite {
    checks: Vec<Check>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    name: String,
    under: Vec<String>,
    cover: Vec<String>,
    region: Option<Region>,
    #[schemars(with = "Option<[f32; 3]>")]
    center_mm: Option<Vec3>,
    rect_mm: Option<[f32; 4]>,
    radius_mm: Option<f32>,
    #[schemars(with = "[f32; 3]")]
    direction: Vec3,
    #[schemars(with = "[f32; 3]")]
    up: Vec3,
    #[serde(default)]
    tilt_deg: f32,
    spacing_mm: f32,
    #[serde(default)]
    min_gap_mm: f32,
    #[serde(default)]
    max_violations: usize,
    #[serde(default)]
    keep_visible: bool,
}

impl Check {
    fn grid(&self, parts: &Objects) -> Result<(Vec<Vec3>, Vec<Vec3>)> {
        let anchor = self
            .region
            .as_ref()
            .map(|r| regions::resolve(parts, r))
            .transpose()?;
        ensure!(
            self.center_mm.is_some() != anchor.is_some(),
            "expected one region or center_mm"
        );
        let center = self
            .center_mm
            .or_else(|| anchor.as_ref().map(|r| r.center))
            .unwrap();
        ensure!(
            center.is_finite()
                && self.spacing_mm > 0.
                && self.min_gap_mm >= 0.
                && (0.0..90.0).contains(&self.tilt_deg),
            "invalid sample center, spacing, gap or tilt"
        );
        let d = self
            .direction
            .try_normalize()
            .context("invalid direction")?;
        let right = self
            .up
            .cross(d)
            .try_normalize()
            .context("invalid up axis")?;
        let up = d.cross(right);
        let mut dirs = vec![d];
        if self.tilt_deg > 0. {
            let s = self.tilt_deg.to_radians().tan();
            for v in [right, -right, up, -up] {
                dirs.push((d + v * s).normalize());
            }
        }
        let step = self.spacing_mm;
        ensure!(
            !self.keep_visible || self.min_gap_mm == 0.,
            "keep_visible does not accept min_gap_mm"
        );
        ensure!(
            self.rect_mm.is_none() || self.radius_mm.is_none(),
            "choose one region shape"
        );
        let radius = self
            .radius_mm
            .or_else(|| anchor.as_ref().map(|r| r.radius_mm));
        let [x0, y0, x1, y1] = if let Some(rect) = self.rect_mm {
            rect
        } else {
            let r = radius.context("missing radius_mm or rect_mm")?;
            ensure!(r > 0., "expected positive radius");
            let extent = (r / step).floor() * step;
            [-extent, -extent, extent, extent]
        };
        let nx = ((x1 - x0) / step + 0.00001).floor();
        let ny = ((y1 - y0) / step + 0.00001).floor();
        ensure!(
            x1 >= x0 && y1 >= y0 && (nx + 1.) * (ny + 1.) <= 1_000_000.,
            "invalid rectangle or more than one million samples per view"
        );
        let mut points = Vec::new();
        for i in 0..=nx as usize {
            for j in 0..=ny as usize {
                let x = x0 + i as f32 * step;
                let y = y0 + j as f32 * step;
                if self.rect_mm.is_some() || radius.is_some_and(|r| x.hypot(y) <= r) {
                    points.push(center + right * x + up * y);
                }
            }
        }
        ensure!(!points.is_empty(), "empty coverage grid");
        Ok((points, dirs))
    }

    fn evaluate(&self, parts: &Objects, baseline: Option<&Value>) -> Result<Value> {
        let scope = blake3::hash(&serde_json::to_vec(self)?)
            .to_hex()
            .to_string();
        let (points, dirs) = self.grid(parts)?;
        let under = scene::selection(parts, &self.under)?;
        let cover = scene::selection(parts, &self.cover)?;
        ensure!(under.is_disjoint(&cover), "overlapping coverage selections");
        if let Some(prev) = baseline {
            ensure!(
                prev["scope"] == scope
                    && prev["views"]
                        .as_array()
                        .is_some_and(|a| a.len() == dirs.len()),
                "coverage baseline settings differ"
            );
        }
        let mut views = Vec::new();
        let mut passed = true;
        for (k, d) in dirs.into_iter().enumerate() {
            let source = probe::hits(
                parts.iter().filter(|(n, _)| under.contains(n.as_str())),
                &points,
                d,
            )?;
            let layer = probe::hits(
                parts.iter().filter(|(n, _)| cover.contains(n.as_str())),
                &points,
                d,
            )?;
            let mut missing = 0;
            let mut uncovered = 0;
            let mut gaps = 0;
            let mut behind = 0;
            let mut violations = 0;
            let mut new = 0;
            let mut mask = vec![0u8; points.len().div_ceil(8)];
            let prior = baseline
                .map(|p| -> Result<Vec<u8>> {
                    let text = p["views"][k]["mask"]
                        .as_str()
                        .context("missing coverage mask")?;
                    ensure!(
                        text.is_ascii() && text.len() == mask.len() * 2,
                        "invalid coverage mask length"
                    );
                    (0..text.len())
                        .step_by(2)
                        .map(|i| Ok(u8::from_str_radix(&text[i..i + 2], 16)?))
                        .collect()
                })
                .transpose()?;
            let mut failures = Vec::new();
            let mut min_gap: Option<f32> = None;
            for (i, (a, b)) in source.into_iter().zip(layer).enumerate() {
                let Some((z, name)) = a else {
                    missing += 1;
                    continue;
                };
                let gap = b.map(|(depth, _)| depth - z);
                let covered = match gap {
                    None => {
                        uncovered += 1;
                        false
                    }
                    Some(delta) => {
                        min_gap = Some(min_gap.map_or(delta, |g| g.min(delta)));
                        if delta <= 0. {
                            behind += 1;
                            false
                        } else if delta < self.min_gap_mm {
                            gaps += 1;
                            false
                        } else {
                            true
                        }
                    }
                };
                if covered == self.keep_visible {
                    violations += 1;
                    let bit = 1 << (i % 8);
                    mask[i / 8] |= bit;
                    if prior.as_ref().is_some_and(|old| old[i / 8] & bit == 0) {
                        new += 1;
                    }
                    if failures.len() < 8 {
                        failures.push(json!({"at_mm":points[i]+z*d,"under":name,"cover":b.map(|(_,obj)|obj),"gap_mm":gap}));
                    }
                }
            }
            let ok = missing == 0 && violations <= self.max_violations && new == 0;
            passed &= ok;
            let mask: String = mask.iter().map(|v| format!("{v:02x}")).collect();
            views.push(json!({"direction":d,"samples":points.len(),"missing_source":missing,"missing_cover":uncovered,"behind":behind,"too_close":gaps,"min_gap_mm":min_gap,"violations":violations,"new_violations":new,"examples":failures,"mask":mask,"passed":ok}));
        }
        Ok(json!({"scope":scope,"views":views,"passed":passed}))
    }
}

pub fn run(parts: &Objects, path: &Path, baseline: Option<&Path>) -> Result<Value> {
    let suite: Suite = serde_json::from_slice(&fs::read(path)?)?;
    let previous: Option<Value> = baseline
        .map(|p| -> Result<_> { Ok(serde_json::from_slice(&fs::read(p)?)?) })
        .transpose()?;
    ensure!(!suite.checks.is_empty(), "empty coverage suite");
    if let Some(p) = &previous {
        ensure!(
            p["checks"]
                .as_object()
                .is_some_and(|v| v.len() == suite.checks.len()),
            "coverage baseline check set differs"
        );
    }
    let mut checks = BTreeMap::new();
    let mut passed = true;
    for c in suite.checks {
        ensure!(
            !c.name.is_empty() && !checks.contains_key(&c.name),
            "invalid or duplicate coverage check"
        );
        let result = c
            .evaluate(parts, previous.as_ref().map(|p| &p["checks"][&c.name]))
            .with_context(|| format!("coverage check {}", c.name))?;
        passed &= result["passed"] == true;
        checks.insert(c.name, result);
    }
    Ok(json!({"passed":passed,"checks":checks}))
}
