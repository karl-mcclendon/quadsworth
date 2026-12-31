use crate::mesh::View;
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub metric: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub max_increase: Option<f64>,
    pub max_decrease: Option<f64>,
}

impl Rule {
    fn relative(&self) -> bool {
        self.max_increase.is_some() || self.max_decrease.is_some()
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.metric
                .split('.')
                .all(|s| !s.is_empty() && s.trim() == s),
            "expected a dotted appearance metric"
        );
        ensure!(
            self.relative() || self.min.is_some() || self.max.is_some(),
            "{} has no limits",
            self.metric
        );
        ensure!(
            [self.min, self.max]
                .into_iter()
                .flatten()
                .all(f64::is_finite)
                && self.min.zip(self.max).is_none_or(|(a, b)| a <= b)
                && [self.max_increase, self.max_decrease]
                    .into_iter()
                    .flatten()
                    .all(|d| d.is_finite() && d >= 0.),
            "invalid limits for {}",
            self.metric
        );
        Ok(())
    }

    fn breaches(&self, now: f64, before: Option<f64>) -> Vec<Value> {
        let mut failures = vec![];
        if let Some(min) = self.min
            && below(now, min)
        {
            failures.push(json!({"rule":"min","limit":min,"actual":now}));
        }
        if let Some(max) = self.max
            && below(max, now)
        {
            failures.push(json!({"rule":"max","limit":max,"actual":now}));
        }
        if let Some(prior) = before {
            if let Some(max) = self.max_increase
                && below(prior + max, now)
            {
                failures.push(json!({"rule":"max_increase","limit":max,"actual":now-prior}));
            }
            if let Some(max) = self.max_decrease
                && below(now + max, prior)
            {
                failures.push(json!({"rule":"max_decrease","limit":max,"actual":prior-now}));
            }
        }
        failures
    }
}

fn below(a: f64, b: f64) -> bool {
    b - a > 8. * f64::EPSILON * a.abs().max(b.abs())
}

fn indexed(rules: &[Rule]) -> Result<BTreeMap<&str, &Rule>> {
    let mut map = BTreeMap::new();
    for r in rules {
        r.validate()?;
        ensure!(
            map.insert(r.metric.as_str(), r).is_none(),
            "duplicate rule for {}",
            r.metric
        );
    }
    Ok(map)
}

fn checks(report: &Value) -> Result<&Map<String, Value>> {
    ensure!(
        report["version"].as_u64() == Some(1),
        "unsupported review version"
    );
    let checks = report["checks"]
        .as_object()
        .context("missing review checks")?;
    ensure!(!checks.is_empty(), "empty review");
    for (name, check) in checks {
        ensure!(
            !name.trim().is_empty() && !check["scope"].is_null() && check["appearance"].is_object(),
            "invalid review check {name:?}"
        );
    }
    Ok(checks)
}

fn reading(data: &Value, metric: &str) -> Option<f64> {
    let motion = matches!(metric, "motion.raw_rms" | "motion.compensated_rms")
        || metric.starts_with("ranked.motion.");
    let interior = matches!(
        metric,
        "shadow.ridge_px" | "shadow.ridge_with_risk_px" | "shadow.visible_highpass_rms"
    ) || [
        "variation.",
        "shadow_control.",
        "ranked.shadow_ridge.",
        "ranked.shadow_sensitive.",
        "ranked.detail.",
        "ranked.albedo.",
        "ranked.roughness.",
        "ranked.metallic.",
    ]
    .iter()
    .any(|s| metric.starts_with(s));
    if (motion && data["motion"]["matched_px"].as_u64() == Some(0))
        || (interior && data["coverage"]["interior_px"].as_u64() == Some(0))
    {
        return None;
    }
    let mut v = data;
    for key in metric.split('.') {
        v = if v.is_array() {
            v.get(key.parse::<usize>().ok()?)?
        } else {
            v.get(key)?
        };
    }
    v.as_f64().filter(|x| x.is_finite())
}

fn fields(data: &Value, prefix: &str, names: &mut BTreeSet<String>) {
    if let Some(map) = data.as_object() {
        for (key, val) in map {
            if prefix.is_empty()
                && matches!(
                    key.as_str(),
                    "ranked" | "render" | "probe" | "method" | "passes"
                )
            {
                continue;
            }
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if val.is_number() || val.is_null() {
                names.insert(path);
            } else if val.is_object() {
                fields(val, &path, names)
            }
        }
    }
}

fn group(metric: &str) -> Option<&str> {
    Some(match metric {
        "coverage.frame_contact_px" => "frame_contact",
        "highlights.saturated_px" | "highlights.white_px" => "saturation",
        "shadow.risk_px" | "shadow.bias_risk.mean" | "shadow.bias_risk.peak" => "shadow_risk",
        "shadow.ridge_px"
        | "shadow.ridge_with_risk_px"
        | "shadow.visible_highpass_rms"
        | "variation.shadow_delta" => "shadow_ridge",
        "motion.compensated_rms" | "motion.raw_rms" => "motion",
        _ if metric.starts_with("ranked.") => metric.split('.').nth(1)?,
        _ if metric.starts_with("coverage.edges_px.") => "frame_contact",
        _ if metric.starts_with("highlights.") => "highlight",
        _ if metric.starts_with("shadow_control.") => "shadow_sensitive",
        "variation.albedo" => "albedo",
        "variation.roughness" => "roughness",
        "variation.metallic" => "metallic",
        _ if metric.starts_with("variation.") => "detail",
        _ => return None,
    })
}

fn suggested(normal: &Value) -> Option<&'static str> {
    let d = serde_json::from_value::<Vec3>(normal.clone())
        .ok()?
        .try_normalize()?;
    [
        ("front", View::Front),
        ("three", View::Three),
        ("profile", View::Profile),
        ("back", View::Back),
        ("left", View::Left),
        ("top", View::Top),
        ("under", View::Under),
    ]
    .into_iter()
    .max_by(|(_, a), (_, b)| a.axes()[2].dot(d).total_cmp(&b.axes()[2].dot(d)))
    .map(|(name, _)| name)
}

fn location(check: &Value, metric: &str, source: &str) -> Option<Value> {
    let rank = metric
        .strip_prefix("ranked.")
        .and_then(|s| s.split_once(".regions."))
        .and_then(|(_, s)| s.split('.').next()?.parse::<usize>().ok())
        .unwrap_or(0);
    let kind = group(metric).map(|kind| {
        if kind == "albedo" && check["appearance"]["ranked"][kind].is_null() {
            "detail"
        } else {
            kind
        }
    });
    if let Some(kind) = kind
        && let Some(hit) = check["appearance"]["ranked"][kind]["regions"].get(rank)
    {
        let point = &hit["sample"];
        return Some(
            json!({"source":source,"kind":kind,"object":hit.get("object").unwrap_or(&point["object"]),
            "local_rms":hit["local_rms"],"peak_px":hit["peak_px"],"peak":hit["peak"],"bounds_px":hit["bounds_px"],
            "world_mm":point["world_mm"],"normal":point["normal"],"material":point["material"],
            "suggested_view":suggested(&point["normal"])}),
        );
    }
    let region = &check["region"];
    region.is_object().then(|| {
        json!({"source":source,"kind":"region","object":region["object"],
        "world_mm":region["center"],"radius_mm":region["radius_mm"],"normal":region["normal"],
        "suggested_view":suggested(&region["normal"])})
    })
}

fn preference(metric: &str, rule: Option<&Rule>, current: f64, prior: f64) -> Option<bool> {
    let rising = current > prior;
    if let Some(r) = rule {
        let want_more = r.min.is_some() || r.max_decrease.is_some();
        let want_less = r.max.is_some() || r.max_increase.is_some();
        if want_more != want_less {
            return Some(rising == want_more);
        }
        let distance =
            |x: f64| r.min.map_or(0., |v| (v - x).max(0.)) + r.max.map_or(0., |v| (x - v).max(0.));
        let (a, b) = (distance(current), distance(prior));
        return (a != b).then_some(a < b);
    }
    match metric {
        "coverage.frame_contact_px"
        | "highlights.saturated_px"
        | "highlights.white_px"
        | "highlights.excess_px"
        | "highlights.excess.mean"
        | "highlights.excess.peak"
        | "motion.compensated_rms"
        | "shadow.risk_px"
        | "shadow.ridge_with_risk_px"
        | "shadow.bias_risk.mean"
        | "shadow.bias_risk.peak" => Some(!rising),
        _ => None,
    }
}

fn signal(metric: &str) -> &'static str {
    match metric {
        "variation.albedo" => "texture",
        "variation.roughness" | "variation.metallic" => "finish",
        "variation.normal" | "variation.clay" => "geometry",
        "variation.shadow_delta" => "shadow_response",
        _ if metric.starts_with("shadow") => "shadow",
        _ if metric.starts_with("motion.") => "motion",
        _ if metric.starts_with("coverage.") => "coverage",
        _ if metric.starts_with("highlights.") => "highlights",
        _ if metric.starts_with("ranked.") => signal_rank(metric),
        _ => "shading",
    }
}

fn signal_rank(metric: &str) -> &'static str {
    match group(metric) {
        Some("albedo") => "texture",
        Some("roughness" | "metallic") => "finish",
        Some("shadow_ridge" | "shadow_sensitive" | "shadow_risk") => "shadow",
        Some("motion") => "motion",
        Some("frame_contact") => "coverage",
        Some("highlight" | "saturation") => "highlights",
        _ => "shading",
    }
}

#[derive(Default)]
struct Report {
    material_changes: BTreeMap<String, Value>,
    regressions: Vec<Value>,
    improvements: Vec<Value>,
    deltas: Vec<Value>,
    violations: Vec<Value>,
    deferred: Vec<Value>,
    unusable: Vec<Value>,
    unavailable: Vec<Value>,
}

impl Report {
    fn attribute(&mut self, name: &str, current: &Value, baseline: &Value) {
        let check = &current["checks"][name];
        let old = &baseline["checks"][name];
        let a = &check["appearance"];
        let b = &old["appearance"];
        let revisions = (
            &current["material_revision"],
            &baseline["material_revision"],
        );
        let changed = revisions
            .0
            .as_str()
            .zip(revisions.1.as_str())
            .filter(|(a, b)| a.starts_with("v2:") == b.starts_with("v2:"))
            .map(|(x, y)| x != y);
        let intent = check["intentional_material"] == true;
        let stable = |key: &str| {
            a["controls"][key]
                .as_str()
                .zip(b["controls"][key].as_str())
                .map(|(x, y)| x == y)
        };
        let mut evidence = BTreeMap::new();
        let mut added = Vec::new();
        let mut missing = Vec::new();
        let mut risks = Vec::new();
        for metric in [
            "variation.albedo",
            "variation.roughness",
            "variation.metallic",
            "variation.clay",
            "variation.normal",
            "variation.unshadowed",
            "variation.beauty",
            "variation.shadow_delta",
            "motion.compensated_rms",
            "highlights.saturated_px",
            "highlights.white_px",
            "highlights.excess_px",
            "highlights.excess.mean",
            "highlights.excess.peak",
            "coverage.frame_contact_px",
            "shadow.risk_px",
            "shadow.ridge_with_risk_px",
            "shadow.bias_risk.mean",
            "shadow.bias_risk.peak",
        ] {
            let Some((now, prior)) = reading(a, metric).zip(reading(b, metric)) else {
                missing.push(metric);
                continue;
            };
            let mut row =
                json!({"baseline":prior,"current":now,"delta":now-prior,"signal":signal(metric)});
            if below(prior, now) {
                if matches!(signal(metric), "texture" | "finish") {
                    added.push(metric);
                }
                if preference(metric, None, now, prior) == Some(false) {
                    risks.push(metric);
                }
                row["location"] = json!(location(check, metric, "current"));
            }
            evidence.insert(metric, row);
        }
        let failed = self.violations.iter().any(|v| v["check"] == name);
        let unusable = self.unusable.iter().any(|v| v["check"] == name);
        let stable_geometry = stable("geometry");
        let stable_shadow = stable("shadow");
        let same_mesh = current["renders"][name]["geometry_revision"]
            .as_str()
            .zip(baseline["renders"][name]["geometry_revision"].as_str())
            .map(|(a, b)| a == b);
        let same_controls = stable_geometry == Some(true) && stable_shadow == Some(true);
        let detail_attribution = if unusable || !missing.is_empty() {
            "ambiguous"
        } else if added.is_empty() {
            "no_increase"
        } else if intent
            && changed == Some(true)
            && (same_mesh == Some(true) || (same_mesh.is_none() && same_controls))
        {
            "intended_material"
        } else {
            "ambiguous"
        };
        let classification = if unusable {
            "ambiguous"
        } else if failed || !risks.is_empty() {
            "artifact_risk"
        } else if !missing.is_empty()
            || stable_geometry != Some(true)
            || stable_shadow != Some(true)
        {
            "ambiguous"
        } else if detail_attribution == "intended_material" {
            "expected_detail"
        } else if evidence.values().all(|v| v["delta"] == 0.) {
            "unchanged"
        } else {
            "ambiguous"
        };
        self.material_changes.insert(name.to_string(), json!({
            "classification":classification,"detail_attribution":detail_attribution,"source_geometry_equal":same_mesh, "intentional_material":intent,
            "material_revision":{"current":revisions.0, "baseline":revisions.1,"changed":changed},
            "geometry_controls_equal":stable_geometry,"shadow_controls_equal":stable_shadow,
            "added_detail":added,"artifact_signals":risks,"missing":missing,
            "violated":failed,"unusable":unusable,"evidence":evidence
        }));
    }

    fn compare(
        &mut self,
        name: &str,
        check: &Value,
        old: Option<&Value>,
        rules: &BTreeMap<&str, &Rule>,
    ) {
        let current = &check["appearance"];
        let prior = old.map(|p| &p["appearance"]);
        let mut names: BTreeSet<_> = rules.keys().map(|k| k.to_string()).collect();
        fields(current, "", &mut names);
        if let Some(p) = prior {
            fields(p, "", &mut names)
        }
        for (source, entry) in [("current", Some(check)), ("baseline", old)] {
            if let Some(e) = entry
                && e["appearance"]["coverage"]["surface_px"]
                    .as_u64()
                    .unwrap_or(0)
                    == 0
            {
                self.unusable.push(json!({"check":name,"source":source,"reason":"no visible surface samples","location":location(e,"",source)}));
                return;
            }
        }
        for metric in names {
            let rule = rules.get(metric.as_str()).copied();
            if let Some(r) = rule
                && old.is_none()
                && r.relative()
            {
                self.deferred.push(json!({"check":name,"metric":metric,"max_increase":r.max_increase,"max_decrease":r.max_decrease}));
            }
            let now = reading(current, &metric);
            let before = prior.and_then(|p| reading(p, &metric));
            if now.is_none() || (old.is_some() && before.is_none()) {
                let source = if now.is_none() { "current" } else { "baseline" };
                let message = json!({"check":name,"metric":metric,"source":source,"reason":"missing or nonnumeric samples",
                    "location":location(check,&metric,"current").or_else(||old.and_then(|p|location(p,&metric,"baseline")))});
                if now.is_none() && (rule.is_some() || before.is_some())
                    || before.is_none() && old.is_some() && rule.is_some_and(Rule::relative)
                {
                    self.unusable.push(message)
                } else {
                    self.unavailable.push(message)
                }
            }
            let Some(now) = now else { continue };
            let delta = before.map(|p| now - p);
            let limits = rule.map_or_else(Vec::new, |r| r.breaches(now, before));
            let score = before
                .filter(|&v| v != now)
                .map_or(0., |v| (now - v).abs() / now.abs().max(v.abs()));
            let mut row = json!({"check":name,"metric":metric,"signal":signal(&metric),"current":now,"baseline":before,"delta":delta,"score":score});
            if before.is_some() {
                self.deltas.push(row.clone())
            }
            let violated = !limits.is_empty();
            if violated {
                row["breaches"] = json!(limits);
                row["location"] = json!(
                    location(check, &metric, "current")
                        .or_else(|| old.and_then(|p| location(p, &metric, "baseline")))
                );
                self.violations.push(row.clone());
            }
            if let (Some(old), Some(before)) = (old, before)
                && below(now.min(before), now.max(before))
                && let Some(improved) =
                    preference(&metric, rule, now, before).or(violated.then_some(false))
            {
                let live = || location(check, &metric, "current");
                let past = || location(old, &metric, "baseline");
                row["location"] = json!(if improved {
                    past().or_else(live)
                } else {
                    live().or_else(past)
                });
                if improved {
                    self.improvements.push(row)
                } else {
                    self.regressions.push(row)
                }
            }
        }
    }

    fn finish(mut self) -> Value {
        for list in [
            &mut self.regressions,
            &mut self.improvements,
            &mut self.deltas,
            &mut self.violations,
        ] {
            list.sort_by(|a, b| {
                b["score"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&a["score"].as_f64().unwrap_or_default())
            });
        }
        json!({"material_changes":self.material_changes,
            "material_method":"Detail attribution checks measured surface changes against edit intent and the source mesh. Artifact risk is reported independently. Expected detail requires explicit intent, a changed material input revision, increased visible texture or finish variation, unchanged geometry and shadow controls, complete samples, no increased artifact signals and no breached limits. Signals describe association, not cause. No rule or regression is waived.",
            "passed":self.unusable.is_empty() && self.violations.is_empty(),"regressions":self.regressions,
            "improvements":self.improvements,"deltas":self.deltas,"violations":self.violations,
            "deferred":self.deferred,"unusable":self.unusable,"unavailable":self.unavailable,
            "method":"Signed deltas in native units. Ranked by absolute delta divided by the larger absolute reading. Only explicit limits and unusable samples affect pass status. Locations use the top-ranked associated signal block or the selected region."})
    }
}

pub fn evaluate(current: &Value, baseline: Option<&Value>, rules: &[Rule]) -> Result<Value> {
    let checks_now = checks(current)?;
    let checks_before = baseline.map(checks).transpose()?;
    if let Some(prior) = checks_before {
        ensure!(
            checks_now.len() == prior.len() && checks_now.keys().all(|k| prior.contains_key(k)),
            "baseline check names do not match"
        );
    }
    let defaults = indexed(rules)?;
    let mut report = Report::default();
    for (name, check) in checks_now {
        let old = checks_before.map(|map| &map[name]);
        ensure!(
            old.is_none_or(|e| e["scope"] == check["scope"]),
            "baseline scope mismatch for {name}"
        );
        let local: Vec<Rule> = check
            .get("rules")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .with_context(|| format!("invalid rules for {name}"))?
            .unwrap_or_default();
        let mut active = defaults.clone();
        active.extend(indexed(&local)?);
        report.compare(name, check, old, &active);
        if let Some(baseline) = baseline {
            report.attribute(name, current, baseline);
        }
    }
    Ok(report.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(error: f64, visible: u32) -> Value {
        json!({"version":1,"checks":{"shot":{"scope":"s","region":{"object":"foil","center":[1,2,3],"normal":[0,1,0],"radius_mm":10},
            "appearance":{"coverage":{"surface_px":visible},"motion":{"compensated_rms":error},
                "variation":{"normal":error},"ranked":{"motion":{"regions":[{"object":"edge","peak_px":[7,11],"sample":{"normal":[1,0,0],"world_mm":[2,4,6]}}]}}}
        }}})
    }

    fn rules(data: Value) -> Vec<Rule> {
        serde_json::from_value(data).unwrap()
    }

    #[test]
    fn descriptive_changes_include_peaks_without_assuming_detail_is_bad() {
        let old = review(0.1, 30);
        let next = review(0.5, 40);
        let result = evaluate(&next, Some(&old), &[]).unwrap();
        assert_eq!(result["passed"], true);
        assert_eq!(result["deltas"].as_array().unwrap().len(), 3);
        assert_eq!(result["regressions"].as_array().unwrap().len(), 1);
        let hit = &result["regressions"][0];
        assert_eq!(hit["metric"], "motion.compensated_rms");
        assert_eq!(hit["delta"], 0.4);
        assert_eq!(hit["location"]["object"], "edge");
        assert_eq!(hit["location"]["peak_px"], json!([7, 11]));
        assert_eq!(hit["location"]["suggested_view"], "profile");
        let reversed = evaluate(&old, Some(&next), &[]).unwrap();
        assert_eq!(
            reversed["improvements"][0]["location"]["source"],
            "baseline"
        );
    }

    #[test]
    fn overrides_apply_per_metric_and_retain_the_other_defaults() {
        let old = review(0.4, 100);
        let mut now = review(0.2, 40);
        let defaults = rules(
            json!([{"metric":"coverage.surface_px","min":10},{"metric":"variation.normal","min":0.28,"max_decrease":0.05}]),
        );
        now["checks"]["shot"]["rules"] = json!([{"metric":"coverage.surface_px","min":50}]);
        let result = evaluate(&now, Some(&old), &defaults).unwrap();
        assert_eq!(result["passed"], false);
        assert_eq!(result["violations"].as_array().unwrap().len(), 2);
        assert_eq!(result["regressions"][0]["metric"], "coverage.surface_px");
        assert_eq!(
            result["regressions"][0]["location"]["suggested_view"],
            "top"
        );
        assert_eq!(
            result["regressions"][1]["breaches"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            result["improvements"][0]["metric"],
            "motion.compensated_rms"
        );
    }

    #[test]
    fn initial_review_applies_absolute_limits_and_defers_changes() {
        let rules =
            rules(json!([{"metric":"motion.compensated_rms","max":0.21,"max_increase":0.00005}]));
        let a = review(0.2024, 20);
        let b = review(0.20245, 20);
        let c = review(0.25, 20);
        let first = evaluate(&c, None, &rules).unwrap();
        assert_eq!(first["deferred"][0]["metric"], "motion.compensated_rms");
        assert_eq!(first["passed"], false);
        assert_eq!(evaluate(&b, Some(&a), &rules).unwrap()["passed"], true);
        let result = evaluate(&c, Some(&a), &rules).unwrap();
        assert_eq!(
            result["violations"][0]["breaches"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn sample_loss_is_never_scored_as_an_improvement() {
        let old = review(0.1, 30);
        let gone = review(0., 0);
        for (current, prior) in [(&gone, &old), (&old, &gone)] {
            let result = evaluate(current, Some(prior), &[]).unwrap();
            assert_eq!(result["passed"], false);
            assert_eq!(result["improvements"], json!([]));
        }
        let mut missing = old.clone();
        missing["checks"]["shot"]["appearance"]["motion"]["compensated_rms"] = Value::Null;
        let result = evaluate(&missing, Some(&old), &[]).unwrap();
        assert_eq!(result["unusable"][0]["metric"], "motion.compensated_rms");
        let rule = rules(json!([{"metric":"motion.compensated_rms","max_increase":0.1}]));
        assert_eq!(
            evaluate(&old, Some(&missing), &rule).unwrap()["passed"],
            false
        );
    }

    #[test]
    fn empty_interiors_cannot_hide_a_ridge_regression() {
        let mut current = review(0.1, 30);
        current["checks"]["shot"]["appearance"]["shadow"] = json!({"ridge_px":0});
        current["checks"]["shot"]["appearance"]["coverage"]["interior_px"] = json!(0);
        let rule = rules(json!([{"metric":"shadow.ridge_px","max":0}]));
        let result = evaluate(&current, None, &rule).unwrap();
        assert_eq!(result["unusable"][0]["metric"], "shadow.ridge_px");
        assert_eq!(result["passed"], false);
    }

    fn surface(revision: &str, intent: bool) -> Value {
        use crate::appearance::{Frame, analyze};
        let flat = vec![[128, 128, 128, 255]; 100];
        let mut f = Frame {
            size: 10,
            color: flat.clone(),
            unshadowed: flat.clone(),
            clay: flat.clone(),
            normal: flat.clone(),
            albedo: flat,
            signals: vec![[0; 4]; 100],
            ids: vec![1; 100],
        };
        if revision == "pattern" {
            f.albedo[33][0] = 0;
            f.normal[42][3] = 0;
        }
        let appearance = analyze(&f, &f, &["tile".into()], 2).unwrap();
        json!({"version":1,"material_revision":revision,
            "checks":{"tile":{"scope":"s","intentional_material":intent, "appearance":appearance}}})
    }

    #[test]
    fn legacy_and_portable_revisions_are_incomparable() {
        let old = surface("legacy", false);
        let now = surface("v2:portable", true);
        let report = evaluate(&now, Some(&old), &[]).unwrap();
        let result = &report["material_changes"]["tile"];
        assert!(result["material_revision"]["changed"].is_null());
        assert_ne!(result["classification"], "expected_detail");
    }
    #[test]
    fn expected_detail_requires_intent_and_measurements() {
        let base = surface("flat", false);
        let mut now = surface("pattern", false);
        let classify = |now: &Value, base: &Value| {
            evaluate(now, Some(base), &[]).unwrap()["material_changes"]["tile"].clone()
        };
        assert_eq!(classify(&now, &base)["classification"], "ambiguous");
        now["checks"]["tile"]["intentional_material"] = json!(true);
        let material = classify(&now, &base);
        assert_eq!(material["classification"], "expected_detail");
        assert_eq!(
            material["added_detail"],
            json!(["variation.albedo", "variation.roughness"])
        );
        assert_eq!(
            material["evidence"]["variation.roughness"]["location"]["peak_px"],
            json!([2, 4])
        );
        assert_eq!(material["material_revision"]["baseline"], "flat");
        let mut legacy = base.clone();
        let prior = &mut legacy["checks"]["tile"]["appearance"];
        prior.as_object_mut().unwrap().remove("controls");
        prior["variation"]
            .as_object_mut()
            .unwrap()
            .remove("roughness");
        let result = evaluate(&now, Some(&legacy), &[]).unwrap();
        assert_eq!(result["passed"], true);
        assert_eq!(
            result["material_changes"]["tile"]["classification"],
            "ambiguous"
        );
        for key in ["geometry", "shadow"] {
            let mut mixed = now.clone();
            mixed["checks"]["tile"]["appearance"]["controls"][key] = json!("changed");
            assert_eq!(classify(&mixed, &base)["classification"], "ambiguous");
        }
        now["material_revision"] = json!("flat");
        assert_eq!(classify(&now, &base)["classification"], "ambiguous");
    }

    #[test]
    fn deliberate_pattern_never_hides_flicker_shadow_or_rule_failure() {
        let base = surface("flat", false);
        let mut now = surface("pattern", true);
        let limits = rules(json!([{"metric":"variation.roughness", "max_increase":0.0}]));
        let result = evaluate(&now, Some(&base), &limits).unwrap();
        assert_eq!(result["passed"], false);
        assert_eq!(result["violations"][0]["signal"], "finish");
        assert_eq!(
            result["material_changes"]["tile"]["classification"],
            "artifact_risk"
        );
        let a = &mut now["checks"]["tile"]["appearance"];
        a["motion"]["compensated_rms"] = json!(0.2);
        a["shadow"]["risk_px"] = json!(3);
        let result = evaluate(&now, Some(&base), &[]).unwrap();
        assert_eq!(
            result["material_changes"]["tile"]["classification"],
            "artifact_risk"
        );
        assert_eq!(
            result["material_changes"]["tile"]["artifact_signals"],
            json!(["motion.compensated_rms", "shadow.risk_px"])
        );
        assert_eq!(result["regressions"].as_array().unwrap().len(), 2);
        assert_eq!(result["passed"], true);
    }

    #[test]
    fn incompatible_reviews_and_invalid_rules_fail_closed() {
        let a = review(0., 1);
        let mut b = a.clone();
        b["checks"]["shot"]["scope"] = json!("different");
        assert!(evaluate(&a, Some(&b), &[]).is_err());
        b["checks"]["shot"]["scope"] = json!("s");
        b["checks"]["other"] = b["checks"]["shot"].clone();
        assert!(evaluate(&a, Some(&b), &[]).is_err());
        b["version"] = json!(2);
        assert!(evaluate(&b, None, &[]).is_err());
        for value in [
            json!({"metric":"x","min":3,"max":2}),
            json!({"metric":"x","max_decrease":-1}),
            json!({"metric":"x"}),
        ] {
            assert!(evaluate(&a, None, &rules(json!([value]))).is_err());
        }
        assert!(serde_json::from_value::<Rule>(json!({"metric":"x","maximum":2})).is_err());
    }
}
