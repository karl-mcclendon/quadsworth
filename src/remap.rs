use crate::{
    mesh::{Deformation, regular_motion},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Remap {
    objects: Vec<String>,
    #[serde(default)]
    origin_mm: [f64; 3],
    axis: [f64; 3],
    stations_mm: Vec<[f64; 2]>,
    max_shift_mm: f64,
}

impl Remap {
    fn shift(&self, x: f64) -> f64 {
        let rows = &self.stations_mm;
        let i = rows.partition_point(|s| s[0] < x);
        let [a, u] = rows[i.saturating_sub(1)];
        let [b, v] = rows[i.min(rows.len() - 1)];
        if a == b {
            u - a
        } else {
            (u - a) + ((v - b) - (u - a)) * ((x - a) / (b - a))
        }
    }

    pub fn run(&self, parts: &mut Objects) -> Result<Deformation> {
        let origin = DVec3::from(self.origin_mm);
        let direction = DVec3::from(self.axis)
            .try_normalize()
            .context("invalid remap axis")?;
        ensure!(
            !self.objects.is_empty()
                && origin.is_finite()
                && self.max_shift_mm.is_finite()
                && self.max_shift_mm >= 0.
                && (2..=4096).contains(&self.stations_mm.len())
                && self.stations_mm.iter().flatten().all(|v| v.is_finite())
                && self
                    .stations_mm
                    .windows(2)
                    .all(|r| r[0][0] < r[1][0] && r[0][1] < r[1][1]),
            "expected increasing source and target stations, objects and a finite shift bound"
        );
        let mut result = Deformation::default();
        let mut changes = BTreeMap::new();
        for name in &self.objects {
            ensure!(!changes.contains_key(name), "duplicate remap object {name}");
            let mesh = parts
                .get(name)
                .with_context(|| format!("missing remap object {name}"))?;
            let mut updated = Vec::with_capacity(mesh.p.len());
            let mut moved = 0;
            let mut maximum = 0f64;
            for &v in &mesh.p {
                let p = v.as_dvec3();
                let delta = self.shift((p - origin).dot(direction));
                let q = (p + direction * delta).as_vec3();
                ensure!(q.is_finite(), "invalid remap on {name} at {p}");
                maximum = maximum.max(p.distance(q.as_dvec3()));
                moved += usize::from(q != v);
                updated.push(q);
            }
            ensure!(
                maximum <= self.max_shift_mm,
                "remap of {name} exceeds max_shift_mm: {maximum}"
            );
            for &face in &mesh.f {
                let old = face.map(|i| mesh.p[i as usize].as_dvec3());
                let new = face.map(|i| updated[i as usize].as_dvec3());
                ensure!(
                    old == new || regular_motion(old, new),
                    "collapsed remap face on {name} at {}",
                    old[0]
                );
            }
            result.changed_vertices += moved;
            result.max_move_mm = result.max_move_mm.max(maximum as f32);
            result.shape_reports.push(json!({"operation":"remap","object":name,"changed_vertices":moved,"max_move_mm":maximum,"limits_met":true}));
            changes.insert(name, updated);
        }
        for (name, p) in changes {
            let m = parts.get_mut(name).unwrap();
            if m.p != p {
                m.p = p;
                m.sphere = None;
            }
        }
        Ok(result)
    }
}
