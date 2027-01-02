use super::{Deformation, Mesh, Objects, Patch};
use crate::{
    goals::{self, Goal},
    selection::Selection,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Search {
    selection: Selection,
    #[serde(default)]
    protect: Vec<Selection>,
    goals: Vec<Goal>,
    #[serde(default)]
    directions: Vec<[f32; 3]>,
    #[serde(default)]
    mirror_x: bool,
    #[schemars(range(min = 1, max = 128))]
    candidates: usize,
    max_shift_mm: f32,
    #[serde(default)]
    require_improvement: bool,
}
impl Search {
    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        ensure!(
            (1..=128).contains(&self.candidates)
                && self.max_shift_mm > 0.
                && self.max_shift_mm.is_finite()
                && self.directions.len() <= 16
                && !self.goals.is_empty(),
            "expected goals, 1–128 candidates, at most 16 directions and a positive displacement budget"
        );
        let a = self.selection.area(parts)?;
        let mut weight = a.weights(parts, &self.protect)?;
        let flip = Vec3::new(-1., 1., 1.);
        if self.mirror_x {
            ensure!(a.spatial(), "supply separate mirrored surface selections");
            let mut other = a.clone();
            other.center *= flip;
            for (w, v) in weight.iter_mut().zip(other.weights(parts, &self.protect)?) {
                *w = w.max(v);
            }
        }
        let original = parts[&a.object].clone();
        let patch = Patch::new(&original, weight)?;
        let normals = original.normals();
        let dirs = self
            .directions
            .iter()
            .map(|v| {
                Vec3::from(*v)
                    .try_normalize()
                    .context("invalid search direction")
            })
            .collect::<Result<Vec<_>>>()?;
        let initial = goals::evaluate(parts, &self.goals)?;
        let mut best = if initial.valid && initial.measured {
            initial.loss
        } else {
            f64::INFINITY
        };
        let mut after = initial.report.clone();
        let mut picked = None;
        let mut result = original.clone();
        let mut trials = vec![];
        let count = 3 + dirs.len() * 2;
        let mut center = original.p.clone();
        for i in 0..self.candidates {
            if best == 0. {
                break;
            }
            let j = i % count;
            if j == 0 {
                center.clone_from(&result.p);
            }
            let step = self.max_shift_mm * 0.5f32.powi((i / count).min(12) as i32);
            let mut p = center.clone();
            for &k in &patch.active {
                let base = original.p[k];
                let mut w = patch.weight[k];
                let movement = match j {
                    0 => {
                        let ring = &patch.neighbors[k];
                        let d = ring.iter().map(|&h| center[h] - center[k]).sum::<Vec3>()
                            / ring.len() as f32;
                        normals[k] * (d.dot(normals[k]) * 0.75).clamp(-step, step)
                    }
                    1 => normals[k] * step,
                    2 => -normals[k] * step,
                    _ => {
                        let mut dir = dirs[(j - 3) / 2];
                        if self.mirror_x {
                            if base.x * a.center.x < 0. {
                                dir *= flip;
                            }
                            dir.x *= (base.x.abs() / (a.radius * 0.25)).min(1.);
                        }
                        dir * if j % 2 == 1 { step } else { -step }
                    }
                };
                w = w.clamp(0., 1.);
                let delta =
                    (center[k] - base + movement * w).clamp_length_max(self.max_shift_mm * w);
                p[k] = base + delta;
            }
            let mut candidate = original.clone();
            let mut row = json!({"index":i,"mode":match j{0=>"fair",1=>"out",2=>"in",_=>"axis"},"step_mm":step});
            if j > 2 {
                row["axis"] = json!(dirs[(j - 3) / 2] * if j % 2 == 1 { 1. } else { -1. });
            }
            let trial = (|| -> Result<()> {
                let change = candidate.deform(p)?;
                ensure!(change.changed_vertices > 0, "no effect");
                row["max_move_mm"] = json!(change.max_move_mm);
                let slot = parts.get_mut(&a.object).unwrap();
                std::mem::swap(slot, &mut candidate);
                let assessment = goals::evaluate(parts, &self.goals);
                std::mem::swap(parts.get_mut(&a.object).unwrap(), &mut candidate);
                let score = assessment?;
                row["loss"] = json!(score.loss);
                if !score.valid || !score.measured {
                    row["failed"] = score.report["checks"].clone();
                    anyhow::bail!("hard limit");
                }
                if score.loss >= best {
                    row["status"] = json!("dominated");
                    return Ok(());
                }
                best = score.loss;
                after = score.report;
                result = candidate;
                picked = Some(i);
                row["status"] = json!("improved");
                Ok(())
            })();
            if let Err(e) = trial {
                row["rejected"] = json!(format!("{e:#}"));
            }
            trials.push(row);
        }
        ensure!(best.is_finite(), "no feasible solution: {}", json!(trials));
        ensure!(
            !self.require_improvement || !initial.measured || !initial.valid || best < initial.loss,
            "no improvement: {}",
            json!(trials)
        );
        let mut m: Mesh = original;
        let mut change = m.deform(result.p)?;
        change.shape_reports.push(json!({"operation":"search","object":a.object,"selection":self.selection,"before":initial.report,"after":after,"limits_met":after["passed"],"winner":picked,"trials":trials}));
        parts.insert(a.object, m);
        Ok(change)
    }
}
