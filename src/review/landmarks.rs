use crate::{
    reference::Registration,
    reference_raster::raster,
    scene::{self, Objects},
};
use anyhow::{Result, ensure};
use glam::Vec2;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Guide {
    book: PathBuf,
    view: String,
    objects: Vec<String>,
    #[schemars(with = "BTreeMap<String, [f32; 2]>")]
    points: BTreeMap<String, Vec2>,
    radius_px: f32,
    relations: BTreeMap<String, Relation>,
}

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Relation {
    from: String,
    to: String,
    min_mm: f32,
    max_mm: f32,
    #[serde(default)]
    same_object: bool,
}

impl Guide {
    fn registration(&self) -> Registration {
        Registration {
            book: self.book.clone(),
            name: self.view.clone(),
        }
    }
    pub fn prepare(&mut self, dir: &Path, inputs: &mut Vec<PathBuf>) -> Result<()> {
        self.book = dir.join(&self.book);
        let mut plan = crate::output::Plan::default();
        self.registration().protect(&mut plan)?;
        inputs.extend(plan.inputs);
        Ok(())
    }
    pub fn evaluate(&self, parts: &Objects, baseline: Option<&Value>) -> Result<Value> {
        let (mut camera, [x, y, w, h], _, ignore) = self.registration().calibrated(None)?;
        let selected = scene::selection(parts, &self.objects)?;
        let mut data = serde_json::to_value(self)?;
        data["book"] = json!(blake3::hash(&std::fs::read(&self.book)?).to_hex().as_str());
        let scope = blake3::hash(&serde_json::to_vec(&data)?)
            .to_hex()
            .to_string();
        ensure!(
            baseline.is_none_or(|b| b["scope"] == scope),
            "landmark baseline mismatch"
        );
        let r = self.radius_px;
        ensure!(
            (0.25..=16.).contains(&r)
                && (2..=512).contains(&self.points.len())
                && !self.relations.is_empty(),
            "invalid landmark sampling or empty relations"
        );
        let min = Vec2::new(x as f32, y as f32);
        let max = min + Vec2::new(w as f32, h as f32);
        let mut lo = max;
        let mut hi = min;
        for (name, &p) in &self.points {
            ensure!(
                !name.is_empty() && (p - r).cmpge(min).all() && (p + r).cmple(max).all(),
                "landmark {name} outside reference crop"
            );
            lo = lo.min(p - r);
            hi = hi.max(p + r);
        }
        let origin = lo.floor();
        let size = ((hi.ceil() - origin) * 4.).as_usizevec2();
        ensure!(
            size.x.saturating_mul(size.y) <= 4_000_000,
            "split distant landmark groups"
        );
        camera.origin = (camera.origin - origin) * 4.;
        camera.scale /= 4.;
        let pixels = raster(parts, &camera, [0, 0, size.x, size.y], false)?;
        let objects: Vec<_> = parts.iter().collect();
        let mut topologies = BTreeMap::new();
        let mut readings = BTreeMap::new();
        let mut samples = BTreeMap::new();
        let mut failures = Vec::new();
        let mut missing = 0;
        for (name, &p) in &self.points {
            let mut hits = Vec::new();
            let mut blocked = BTreeMap::new();
            let mut total = 0;
            let center = (p - origin) * 4.;
            let low = (center - r * 4.).floor().as_usizevec2();
            let high = (center + r * 4.).ceil().as_usizevec2().min(size);
            for j in low.y..high.y {
                for i in low.x..high.x {
                    let q = origin + (Vec2::new(i as f32, j as f32) + 0.5) / 4.;
                    if p.distance_squared(q) > r * r {
                        continue;
                    }
                    total += 1;
                    if ignore.iter().any(|&[u, v, a, b]| {
                        q.x >= u as f32
                            && q.y >= v as f32
                            && q.x < (u + a) as f32
                            && q.y < (v + b) as f32
                    }) {
                        continue;
                    }
                    if let Some(hit) = pixels[j * size.x + i] {
                        let object = objects[hit.object as usize].0.as_str();
                        if selected.contains(object) {
                            hits.push(hit);
                        } else {
                            *blocked.entry(object).or_insert(0usize) += 1;
                        }
                    }
                }
            }
            let mut result = json!({"reference_px":p,"samples":total,"missing":total-hits.len(),"blockers":blocked});
            if hits.len() * 2 > total {
                hits.sort_by(|a, b| a.depth.total_cmp(&b.depth));
                let hit = hits[hits.len() / 2];
                let (object, mesh) = objects[hit.object as usize];
                let [a, b, c] = mesh.f[hit.face as usize].map(|i| mesh.p[i as usize]);
                let w = hit.barycentric;
                let point = a * w.x + b * w.y + c * w.z;
                result["at_mm"] = json!(point);
                result["object"] = json!(object);
                result["depth_mm"] = json!(hit.depth);
                if !topologies.contains_key(object) {
                    topologies.insert(object, crate::regions::topology(mesh)?);
                }
                result["region"] = json!({"object":object,"anchor":{"triangle":hit.face,"barycentric":w},"radius_mm":r*camera.scale*4.*camera.distance.map_or(1.,|d|1.-hit.depth/d),"topology":topologies[object]});
                samples.insert(name.as_str(), (hit.depth, object));
            } else {
                missing += 1;
                failures.push(
                    json!({"point":name,"reason":"insufficient visible samples","reference_px":p}),
                );
            }
            readings.insert(name, result);
        }
        let mut relations = BTreeMap::new();
        let mut ranked = Vec::new();
        for (name, rule) in &self.relations {
            ensure!(
                !name.is_empty()
                    && rule.from != rule.to
                    && self.points.contains_key(&rule.from)
                    && self.points.contains_key(&rule.to)
                    && rule.min_mm.is_finite()
                    && rule.max_mm.is_finite()
                    && rule.min_mm <= rule.max_mm,
                "invalid relation {name}"
            );
            let mut row = json!({"name":name,"rule":rule,"passed":false});
            if let (Some((a, object)), Some((b, other))) = (
                samples.get(rule.from.as_str()),
                samples.get(rule.to.as_str()),
            ) {
                let gap = b - a;
                let correction = gap.clamp(rule.min_mm, rule.max_mm) - gap;
                let split = rule.same_object && object != other;
                row["depth_delta_mm"] = json!(gap);
                row["correction_mm"] = json!(correction);
                row["split"] = json!(split);
                row["passed"] = json!(correction == 0. && !split);
                if let Some(old) =
                    baseline.and_then(|v| v["relations"][name]["correction_mm"].as_f64())
                {
                    row["error_change_mm"] = json!(correction.abs() as f64 - old.abs());
                }
                if row["passed"] != true {
                    ranked.push((correction.abs(), row.clone()));
                }
            } else {
                row["reason"] = json!("missing landmark");
                failures.push(row.clone());
            }
            relations.insert(name, row);
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        failures.extend(ranked.into_iter().map(|(_, r)| r));
        Ok(
            json!({"scope":scope,"points":readings,"relations":relations,"passed":failures.is_empty(),"missing_points":missing,"failures":failures}),
        )
    }
}
