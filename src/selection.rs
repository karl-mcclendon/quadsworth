use crate::{
    regions::{self, Region},
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, JsonSchema, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Selection {
    Connected {
        connected: Box<Selection>,
        #[serde(default)]
        boundaries: Vec<Selection>,
    },
    Band {
        band: crate::curves::Band,
        radius_mm: f32,
    },
    Surface(Region),
    Sphere {
        object: String,
        center_mm: [f32; 3],
        radius_mm: f32,
    },
    Landmark {
        object: String,
        landmark: String,
        radius_mm: f32,
    },
}
#[derive(Clone)]
pub struct Area {
    pub object: String,
    pub center: Vec3,
    pub radius: f32,
    distances: Option<Vec<f32>>,
}
impl Area {
    pub fn spatial(&self) -> bool {
        self.distances.is_none()
    }
    fn distance(&self, i: usize, p: Vec3) -> f32 {
        self.distances
            .as_ref()
            .map_or_else(|| p.distance(self.center), |d| d[i])
    }
    pub fn weight(&self, i: usize, p: Vec3) -> f32 {
        let t = (1. - self.distance(i, p).powi(2) / self.radius.powi(2)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
    pub fn weights(&self, parts: &Objects, protect: &[Selection]) -> Result<Vec<f32>> {
        mobility(parts, &self.object, Some(self), protect)
    }
}
pub fn mobility(
    parts: &Objects,
    name: &str,
    active: Option<&Area>,
    protect: &[Selection],
) -> Result<Vec<f32>> {
    let m = parts.get(name).context("missing edited object")?;
    let fixed = protect
        .iter()
        .map(|s| s.area(parts))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        active.is_none_or(|a| a.object == name) && fixed.iter().all(|v| v.object == name),
        "protected selections must be on the edited object"
    );
    ensure!(
        fixed.iter().all(|s| m
            .p
            .iter()
            .enumerate()
            .any(|(i, &p)| s.distance(i, p) <= s.radius)),
        "empty protected selection"
    );
    let w: Vec<_> =
        m.p.iter()
            .zip(&m.mask)
            .enumerate()
            .map(|(i, (&p, mask))| {
                let freedom = fixed
                    .iter()
                    .map(|f| ((f.distance(i, p) / f.radius - 1.) * 4.).clamp(0., 1.))
                    .fold(1., f32::min);
                active.map_or(1., |a| a.weight(i, p)) * (1. - mask) * freedom
            })
            .collect();
    ensure!(
        w.iter().any(|&w| w > 0.),
        "no movable vertices in selection"
    );
    Ok(w)
}
impl Selection {
    pub fn area(&self, parts: &Objects) -> Result<Area> {
        let (object, center, radius) = match self {
            Self::Connected {
                connected,
                boundaries,
            } => {
                let mut a = connected.area(parts)?;
                ensure!(a.spatial(), "a connected seed must be a point");
                let m = &parts[&a.object];
                let anchor = match connected.as_ref() {
                    Self::Surface(r) => r.anchor,
                    Self::Landmark { landmark, .. } => regions::Anchor::Vertex {
                        vertex: m.marks[landmark],
                    },
                    _ => regions::pin(m, &a.object, a.center, a.radius)?.anchor,
                };
                a.center = regions::interpolate(m, &m.normals(), anchor)?.0;
                let stops = boundaries
                    .iter()
                    .map(|b| b.area(parts))
                    .collect::<Result<Vec<_>>>()?;
                ensure!(
                    stops.iter().all(|s| s.object == a.object),
                    "boundary object mismatch"
                );
                a.distances = Some(distances(m, &[(anchor, a.center)], a.radius, &stops));
                return Ok(a);
            }
            Self::Band { band, radius_mm } => {
                ensure!(
                    *radius_mm > 0. && radius_mm.is_finite(),
                    "invalid band radius"
                );
                let seeds = band.seeds(parts)?;
                let d = distances(&parts[&band.object], &seeds, *radius_mm, &[]);
                return Ok(Area {
                    object: band.object.clone(),
                    center: seeds[0].1,
                    radius: *radius_mm,
                    distances: Some(d),
                });
            }
            Self::Surface(r) => {
                let at = regions::resolve(parts, r)?;
                (at.object, at.center, at.radius_mm)
            }
            Self::Sphere {
                object,
                center_mm,
                radius_mm,
            } => (object.clone(), Vec3::from(*center_mm), *radius_mm),
            Self::Landmark {
                object,
                landmark,
                radius_mm,
            } => {
                let m = parts.get(object).context("missing landmark object")?;
                let index = m.marks.get(landmark).context("missing landmark")?;
                (object.clone(), m.p[*index as usize], *radius_mm)
            }
        };
        ensure!(
            parts.contains_key(&object) && center.is_finite() && radius > 0. && radius.is_finite(),
            "invalid selection on {object}"
        );
        Ok(Area {
            object,
            center,
            radius,
            distances: None,
        })
    }
}
#[derive(JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reproject {
    from_mm: [f32; 3],
    normal: [f32; 3],
    max_distance_mm: f32,
    min_normal_dot: f32,
}
#[derive(JsonSchema, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointQuery {
    selection: Selection,
    #[serde(default)]
    expand_mm: f32,
    reproject: Option<Reproject>,
    #[serde(default)]
    capture_vertices: bool,
}
#[derive(JsonSchema, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Query {
    Point(PointQuery),
    Capture { capture: crate::curves::Capture },
}
impl Query {
    pub fn run(&self, parts: &Objects) -> Result<Value> {
        match self {
            Self::Point(q) => q.run(parts),
            Self::Capture { capture } => capture.run(parts),
        }
    }
}
impl PointQuery {
    pub fn run(&self, parts: &Objects) -> Result<Value> {
        let (seed, stops) = match &self.selection {
            Selection::Connected {
                connected,
                boundaries,
            } => (connected.as_ref(), Some(boundaries)),
            s => (s, None),
        };
        ensure!(
            !matches!(seed, Selection::Connected { .. })
                && (stops.is_none() || !matches!(seed, Selection::Band { .. })),
            "a connected seed must be a point"
        );
        let mut proof = Value::Null;
        let mut region = if let Some(w) = &self.reproject {
            let Selection::Surface(r) = seed else {
                anyhow::bail!("reprojection needs a surface anchor")
            };
            let m = parts
                .get(&r.object)
                .context("missing destination surface")?;
            let p = Vec3::from(w.from_mm);
            let n = Vec3::from(w.normal)
                .try_normalize()
                .context("invalid witness normal")?;
            ensure!(
                w.max_distance_mm.is_finite()
                    && w.max_distance_mm > 0.
                    && (0.0..=1.).contains(&w.min_normal_dot),
                "invalid reprojection thresholds"
            );
            let new = regions::pin(m, &r.object, p, r.radius_mm)?;
            let at = regions::resolve(parts, &new)?;
            let distance = p.distance(at.center);
            let dot = n.dot(at.normal).clamp(-1., 1.);
            ensure!(
                distance <= w.max_distance_mm && dot >= w.min_normal_dot,
                "reprojection outside tolerance: distance_mm {distance}, normal_dot {dot}"
            );
            proof = json!({"distance_mm":distance,"normal_dot":dot,"confidence":dot*(1.-distance/w.max_distance_mm),"topology_changed":new.topology!=r.topology});
            new
        } else if let Selection::Surface(r) = seed {
            r.clone()
        } else {
            let a = seed.area(parts)?;
            let m = &parts[&a.object];
            match seed {
                Selection::Landmark { landmark, .. } => Region {
                    object: a.object.clone(),
                    topology: regions::topology(m)?,
                    anchor: regions::Anchor::Vertex {
                        vertex: m.marks[landmark],
                    },
                    radius_mm: a.radius,
                },
                Selection::Band { band, .. } => Region {
                    object: a.object.clone(),
                    topology: band.topology.clone(),
                    anchor: band.first()?,
                    radius_mm: a.radius,
                },
                _ => regions::pin(m, &a.object, a.center, a.radius)?,
            }
        };
        region.radius_mm += self.expand_mm;
        let resolved = regions::resolve(parts, &region)?;
        let m = &parts[&region.object];
        let mut count = 0;
        let mut bounds = [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)];
        let selection = if let Some(boundaries) = stops {
            Selection::Connected {
                connected: Box::new(Selection::Surface(region.clone())),
                boundaries: boundaries.clone(),
            }
        } else if let Selection::Band { band, .. } = seed {
            Selection::Band {
                band: band.clone(),
                radius_mm: region.radius_mm,
            }
        } else {
            Selection::Surface(region.clone())
        };
        let area = selection.area(parts)?;
        for (i, &p) in m.p.iter().enumerate() {
            if area.distance(i, p) <= region.radius_mm {
                count += 1;
                bounds[0] = bounds[0].min(p);
                bounds[1] = bounds[1].max(p);
            }
        }
        let mut result = json!({"selection":selection,"center_mm":resolved.center,"normal":resolved.normal,"vertices":count,"bounds_mm":(count>0).then_some(bounds),"reprojection":proof});
        if self.capture_vertices {
            let ids =
                m.p.iter()
                    .enumerate()
                    .filter_map(|(i, &p)| (area.distance(i, p) <= region.radius_mm).then_some(i));
            result["band"] = json!(crate::curves::Band::vertices(&area.object, m, ids)?);
        }
        Ok(result)
    }
}

fn distances(
    m: &crate::mesh::Mesh,
    seeds: &[(regions::Anchor, Vec3)],
    radius: f32,
    stops: &[Area],
) -> Vec<f32> {
    use std::{cmp::Reverse, collections::BinaryHeap};
    let mut edges = vec![vec![]; m.p.len()];
    for &f in &m.f {
        for [i, j] in [[0, 1], [1, 2], [2, 0]] {
            let (a, b) = (f[i] as usize, f[j] as usize);
            edges[a].push(b);
            edges[b].push(a);
        }
    }
    let mut d = vec![f32::INFINITY; m.p.len()];
    let mut q = BinaryHeap::new();
    let blocked = |a: Vec3, i: usize| {
        stops.iter().any(|s| {
            let b = m.p[i];
            if !s.spatial() {
                return s.distance(i, b) <= s.radius;
            }
            let v = b - a;
            let t =
                ((s.center - a).dot(v) / v.length_squared().max(f32::MIN_POSITIVE)).clamp(0., 1.);
            s.center.distance(a + v * t) <= s.radius
        })
    };
    for &(anchor, p) in seeds {
        let ids = match anchor {
            regions::Anchor::Vertex { vertex } => [vertex; 3],
            regions::Anchor::Triangle { triangle, .. } => m.f[triangle],
        };
        for i in ids.map(|i| i as usize) {
            let cost = p.distance(m.p[i]);
            if cost < d[i] && !blocked(p, i) {
                d[i] = cost;
                q.push(Reverse((cost.to_bits(), i)))
            }
        }
    }
    while let Some(Reverse((bits, i))) = q.pop() {
        if bits != d[i].to_bits() {
            continue;
        }
        for &j in &edges[i] {
            let cost = d[i] + m.p[i].distance(m.p[j]);
            if cost <= radius * 1.25 && cost < d[j] && !blocked(m.p[i], j) {
                d[j] = cost;
                q.push(Reverse((cost.to_bits(), j)))
            }
        }
    }
    d
}
