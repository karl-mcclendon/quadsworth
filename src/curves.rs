use crate::{
    regions::{self, Anchor},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Path {
    pub(crate) points_mm: Vec<[f32; 3]>,
    pub(crate) samples: usize,
    #[serde(default)]
    pub closed: bool,
}
impl Path {
    pub fn stations(&self) -> Result<(Vec<Vec3>, f32)> {
        let mut p: Vec<Vec3> = self.points_mm.iter().copied().map(Vec3::from).collect();
        let min = if self.closed { 3 } else { 2 };
        ensure!(
            p.len() >= min && (min..=4096).contains(&self.samples),
            "invalid curve or sample count"
        );
        if self.closed {
            p.push(p[0])
        }
        let mut s = vec![0.];
        for pair in p.windows(2) {
            let next = s.last().unwrap() + pair[0].distance(pair[1]);
            ensure!(
                next.is_finite() && next > *s.last().unwrap(),
                "invalid curve segment"
            );
            s.push(next)
        }
        let step = s.last().unwrap() / (self.samples - usize::from(!self.closed)) as f32;
        ensure!(step > 0., "curve sample spacing too small");
        let points = (0..self.samples)
            .map(|i| {
                let t = i as f32 * step;
                let j = s.partition_point(|&v| v <= t).min(p.len() - 1);
                p[j - 1].lerp(p[j], ((t - s[j - 1]) / (s[j] - s[j - 1])).min(1.))
            })
            .collect();
        Ok((points, step))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    object: String,
    path: Path,
    max_distance_mm: f32,
    radius_mm: f32,
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Witness {
    anchor: Anchor,
    point_mm: [f32; 3],
    normal: [f32; 3],
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Band {
    pub object: String,
    pub topology: String,
    samples: Vec<Witness>,
}
impl Capture {
    pub fn run(&self, parts: &Objects) -> Result<Value> {
        let m = parts.get(&self.object).context("missing curve object")?;
        ensure!(
            self.radius_mm > 0. && self.max_distance_mm >= 0.,
            "invalid capture limits"
        );
        let (points, step) = self.path.stations()?;
        let topology = regions::topology(m)?;
        let normals = m.normals();
        let mut samples = vec![];
        for (i, p) in points.into_iter().enumerate() {
            let anchor = regions::closest(m, p)?;
            let (point, normal) = regions::interpolate(m, &normals, anchor)?;
            ensure!(
                point.distance(p) <= self.max_distance_mm,
                "capture outside tolerance at station {i}"
            );
            samples.push(Witness {
                anchor,
                point_mm: point.to_array(),
                normal: normal.to_array(),
            });
        }
        let band = Band {
            object: self.object.clone(),
            topology,
            samples,
        };
        Ok(json!({"selection":{"band":band,"radius_mm":self.radius_mm},"step_mm":step}))
    }
}
impl Band {
    pub fn vertices(
        name: &str,
        mesh: &crate::mesh::Mesh,
        ids: impl Iterator<Item = usize>,
    ) -> Result<Self> {
        let normals = mesh.normals();
        let mut samples = vec![];
        for i in ids {
            ensure!(samples.len() < 65536, "capture exceeds 65536 vertices");
            ensure!(normals[i].is_normalized(), "undefined vertex normal");
            samples.push(Witness {
                anchor: Anchor::Vertex { vertex: i as u32 },
                point_mm: mesh.p[i].to_array(),
                normal: normals[i].to_array(),
            })
        }
        ensure!(!samples.is_empty(), "no vertices to capture");
        Ok(Self {
            object: name.into(),
            samples,
            topology: regions::topology(mesh)?,
        })
    }
    pub fn first(&self) -> Result<Anchor> {
        Ok(self.samples.first().context("empty band")?.anchor)
    }
    fn positions(&self, parts: &Objects) -> Result<Vec<(Vec3, Vec3)>> {
        let m = parts.get(&self.object).context("missing band object")?;
        ensure!(
            (1..=65536).contains(&self.samples.len()) && regions::topology(m)? == self.topology,
            "invalid band or changed topology, recapture explicitly"
        );
        let normals = m.normals();
        self.samples
            .iter()
            .map(|s| regions::interpolate(m, &normals, s.anchor))
            .collect()
    }
    pub fn seeds(&self, parts: &Objects) -> Result<Vec<(Anchor, Vec3)>> {
        Ok(self
            .samples
            .iter()
            .zip(self.positions(parts)?)
            .map(|(s, (p, _))| (s.anchor, p))
            .collect())
    }
    pub fn drift(&self, parts: &Objects, normal: bool) -> Result<(f64, Value)> {
        let mut worst = (0., 0, Vec3::ZERO);
        for (i, (s, (p, n))) in self.samples.iter().zip(self.positions(parts)?).enumerate() {
            let base = Vec3::from(s.normal)
                .try_normalize()
                .context("invalid baseline normal")?;
            let value = if normal {
                base.cross(n).length().atan2(base.dot(n)).to_degrees()
            } else {
                p.distance(s.point_mm.into())
            };
            ensure!(value.is_finite(), "invalid baseline");
            if i == 0 || value > worst.0 {
                worst = (value, i, p)
            }
        }
        let region = regions::finding(
            &parts[&self.object],
            &self.object,
            self.samples[worst.1].anchor,
            0.,
        )?;
        Ok((
            worst.0 as f64,
            json!({"samples":self.samples.len(),"station":worst.1,"at_mm":worst.2,"object":self.object,"selection":{"connected":region}}),
        ))
    }
}
