use crate::{mesh::Mesh, scene::Objects, section::Section};
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Key = (u32, u32);
struct Contour {
    p: Vec<Vec2>,
    closed: bool,
}
struct Cut {
    contours: Vec<Contour>,
    branches: usize,
    coplanar: usize,
    conflicts: usize,
}
impl Contour {
    fn edges(&self) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
        self.p
            .iter()
            .copied()
            .zip(self.p.iter().cycle().skip(1).copied())
            .take(self.p.len() - usize::from(!self.closed))
    }
    fn bend(&self, i: usize) -> Option<(f32, f32)> {
        let n = self.p.len();
        if !self.closed && (i == 0 || i + 1 == n) {
            return None;
        }
        let a = self.p[i] - self.p[(i + n - 1) % n];
        let b = self.p[(i + 1) % n] - self.p[i];
        let cross = a.perp_dot(b);
        let denominator = a.length() * b.length() * (a + b).length();
        (denominator > 0.).then(|| (cross.atan2(a.dot(b)).to_degrees(), 2. * cross / denominator))
    }
    fn json(&self) -> Value {
        let bends: Vec<_> = (0..self.p.len()).map(|i| self.bend(i)).collect();
        json!({"closed":self.closed,"points_mm":self.p,"turn_deg":bends.iter().map(|b|b.map(|x|x.0)).collect::<Vec<_>>(),"signed_curvature_per_mm":bends.iter().map(|b|b.map(|x|x.1)).collect::<Vec<_>>()})
    }
}
fn cut(section: &Section, m: &Mesh) -> Result<Cut> {
    let mut local = section.coordinates(m)?;
    let scale = local
        .iter()
        .map(|p| p.abs().max_element())
        .fold(0., f32::max);
    for p in &mut local {
        if p.y.abs() <= scale * f32::EPSILON * 2. {
            p.y = 0.
        }
    }
    let mut points = BTreeMap::new();
    let mut lines = BTreeMap::new();
    let mut coplanar = BTreeMap::new();
    let mut flat = 0;
    let mut conflicts = 0;
    let plane = |p: Vec3| Vec2::new(p.x, p.z);
    for &f in &m.f {
        let [a, b, c] = f.map(|i| local[i as usize]);
        let n = plane((b - a).cross(c - a));
        let mut keys = vec![];
        let on_plane = [a, b, c].iter().all(|v| v.y == 0.);
        flat += usize::from(on_plane);
        for (i, j) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
            let (p, q) = (local[i as usize], local[j as usize]);
            let edge = (i.min(j), i.max(j));
            if on_plane {
                *coplanar.entry(edge).or_insert(0usize) += 1;
            }
            if p.y == 0. {
                points.insert((i, i), plane(p));
                keys.push((i, i));
            } else if p.y.signum() != q.y.signum() && q.y != 0. {
                let (x, y) = (local[edge.0 as usize], local[edge.1 as usize]);
                points.insert(edge, plane(x.lerp(y, x.y / (x.y - y.y))));
                keys.push(edge);
            }
        }
        if keys.len() != 2 {
            continue;
        }
        keys.sort();
        let (x, y) = (keys[0], keys[1]);
        let dir = n.perp_dot(points[&y] - points[&x]) > 0.;
        if let Some(prev) = lines.insert((x, y), dir)
            && prev != dir
        {
            conflicts += 1
        }
    }
    for ((i, j), k) in coplanar {
        if k == 1 {
            lines.entry(((i, i), (j, j))).or_insert(true);
        }
    }
    let mut graph = BTreeMap::<Key, BTreeSet<Key>>::new();
    for &(a, b) in lines.keys() {
        graph.entry(a).or_default().insert(b);
        graph.entry(b).or_default().insert(a);
    }
    let branches = graph.values().filter(|links| links.len() > 2).count();
    let mut contours = vec![];
    let starts: Vec<_> = graph.keys().copied().collect();
    let mut ordered = starts;
    ordered.sort_by_key(|k| graph[k].len() == 2);
    for start in ordered {
        while !graph[&start].is_empty() {
            let mut p = vec![points[&start]];
            let mut x = start;
            let mut votes = 0i32;
            while let Some(&y) = graph[&x].first() {
                let forward = lines[&(x.min(y), x.max(y))] == (x < y);
                votes += if forward { 1 } else { -1 };
                graph.get_mut(&x).unwrap().remove(&y);
                graph.get_mut(&y).unwrap().remove(&x);
                x = y;
                if x == start {
                    break;
                }
                p.push(points[&x]);
                if graph[&x].len() != 1 {
                    break;
                }
            }
            if votes.unsigned_abs() as usize != p.len() - usize::from(x != start) {
                conflicts += 1;
            }
            if votes < 0 {
                p.reverse()
            }
            if p.len() >= 2 {
                contours.push(Contour {
                    p,
                    closed: x == start,
                })
            }
        }
    }
    Ok(Cut {
        contours,
        branches,
        coplanar: flat,
        conflicts,
    })
}

#[derive(Serialize, Default)]
struct Scan {
    hits_mm: Vec<f32>,
    contour_indices: Vec<usize>,
    entering: Vec<bool>,
    walls_mm: Vec<[f32; 2]>,
    gaps_mm: Vec<[f32; 2]>,
    ambiguous: bool,
}
impl Cut {
    fn ambiguous(&self) -> bool {
        self.branches + self.coplanar + self.conflicts > 0
    }
    fn scan(&self, x: f32, horizontal: bool) -> Scan {
        let mut out = Scan {
            ambiguous: self.ambiguous(),
            ..Default::default()
        };
        let map = |p: Vec2| if horizontal { Vec2::new(p.y, p.x) } else { p };
        let mut hits = vec![];
        for (i, c) in self.contours.iter().enumerate() {
            for (p, q) in c.edges() {
                let (a, b) = (map(p), map(q));
                if a.x == x && b.x == x {
                    out.ambiguous = true;
                    continue;
                }
                if (a.x > x) != (b.x > x) {
                    let at = a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x));
                    hits.push((at, i, (a.x < b.x) != horizontal));
                    if !c.closed {
                        out.ambiguous = true
                    }
                }
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (j, (at, i, entering)) in hits.into_iter().enumerate() {
            out.hits_mm.push(at);
            out.contour_indices.push(i);
            out.entering.push(entering);
            if entering != (j % 2 == 0) {
                out.ambiguous = true
            }
        }
        out.ambiguous |=
            !out.hits_mm.len().is_multiple_of(2) || out.hits_mm.windows(2).any(|v| v[0] == v[1]);
        if !out.ambiguous {
            for (i, w) in out.hits_mm.windows(2).enumerate() {
                (if i % 2 == 0 {
                    &mut out.walls_mm
                } else {
                    &mut out.gaps_mm
                })
                .push([w[0], w[1]]);
            }
        }
        out
    }
}
pub fn report(section: &Section, m: &Mesh, heights: &[(f32, Option<f32>)]) -> Result<Value> {
    let c = cut(section, m)?;
    let scans: Vec<_> = heights
        .iter()
        .map(|&(x, _)| json!({"at_mm":x,"intervals":c.scan(x,false)}))
        .collect();
    Ok(
        json!({"plane":section,"branches":c.branches,"orientation_conflicts":c.conflicts,"coplanar_faces":c.coplanar,"contours":c.contours.iter().map(Contour::json).collect::<Vec<_>>(),"scans":scans}),
    )
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Gauge {
    plane: Section,
    stat: Stat,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum Stat {
    WallMm {
        at_mm: f32,
        index: usize,
    },
    ClearanceMm {
        at_mm: f32,
        index: usize,
    },
    CavityDepthMm {
        at_mm: f32,
        rim_mm: f32,
    },
    UndercutMm {
        axis_mm: f32,
        mouth_mm: f32,
        inside_mm: f32,
    },
    SignedCurvaturePerMm {
        near_mm: [f32; 2],
    },
    TurnDeg {
        near_mm: [f32; 2],
    },
    DeviationMm {
        contour: usize,
        points_mm: Vec<[f32; 2]>,
        closed: bool,
        spacing_mm: f32,
    },
}
fn directed(a: &Contour, b: &Contour, step: f32) -> Result<(f32, Vec2)> {
    let mut worst = (0., a.p[0]);
    let mut budget = 65536;
    for (u, v) in a.edges() {
        let n = ((u.distance(v) / step).ceil() as usize).max(1);
        ensure!(n <= budget, "deviation exceeds 65536 samples");
        budget -= n;
        for i in 0..=n {
            let q = u.lerp(v, i as f32 / n as f32);
            let d = b
                .edges()
                .map(|(x, y)| {
                    let t = ((q - x).dot(y - x) / x.distance_squared(y).max(f32::MIN_POSITIVE))
                        .clamp(0., 1.);
                    q.distance(x.lerp(y, t))
                })
                .fold(f32::INFINITY, f32::min);
            if d > worst.0 {
                worst = (d, q)
            }
        }
    }
    Ok(worst)
}
impl Gauge {
    pub fn read(&self, parts: &Objects) -> Result<(f64, Value)> {
        let name = self
            .plane
            .object
            .as_ref()
            .context("section goal requires object")?;
        let c = cut(
            &self.plane,
            parts.get(name).context("missing section object")?,
        )?;
        ensure!(
            !c.ambiguous(),
            "ambiguous section: {} branches, {} coplanar faces, {} orientation conflicts",
            c.branches,
            c.coplanar,
            c.conflicts
        );
        let scan = |x, h| -> Result<Scan> {
            let s = c.scan(x, h);
            ensure!(!s.ambiguous, "ambiguous material intervals at {x}");
            Ok(s)
        };
        use Stat::*;
        let (value, evidence) = match &self.stat {
            WallMm { at_mm, index } | ClearanceMm { at_mm, index } => {
                let s = scan(*at_mm, false)?;
                let v = if matches!(self.stat, WallMm { .. }) {
                    &s.walls_mm
                } else {
                    &s.gaps_mm
                };
                let [a, b] = *v.get(*index).context("missing section interval")?;
                (b - a, json!({"at_mm":at_mm,"interval_mm":[a,b]}))
            }
            CavityDepthMm { at_mm, rim_mm } => {
                let s = scan(*at_mm, false)?;
                let top = *s.hits_mm.last().context("missing floor")?;
                ensure!(top <= *rim_mm, "surface above rim");
                (rim_mm - top, json!({"at_mm":at_mm,"floor_mm":top}))
            }
            UndercutMm {
                axis_mm,
                mouth_mm,
                inside_mm,
            } => {
                let gap = |z| -> Result<[f32; 2]> {
                    scan(z, true)?
                        .gaps_mm
                        .into_iter()
                        .find(|[a, b]| a < axis_mm && axis_mm < b)
                        .context("no internal gap around axis")
                };
                let [a, b] = gap(*mouth_mm)?;
                let [x, y] = gap(*inside_mm)?;
                (
                    (a - x).max(y - b).max(0.),
                    json!({"mouth_mm":[a,b],"interior_mm":[x,y],"interior_width_mm":y-x,"returns_mm":[a-x,y-b]}),
                )
            }
            SignedCurvaturePerMm { near_mm } | TurnDeg { near_mm } => {
                let (p, b) = c
                    .contours
                    .iter()
                    .flat_map(|line| {
                        line.p
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &p)| line.bend(i).map(|v| (p, v)))
                    })
                    .min_by(|(p, _), (q, _)| {
                        p.distance_squared((*near_mm).into())
                            .total_cmp(&q.distance_squared((*near_mm).into()))
                    })
                    .context("missing section bend")?;
                (
                    if matches!(self.stat, TurnDeg { .. }) {
                        b.0
                    } else {
                        b.1
                    },
                    json!({"at_mm":p,"turn_deg":b.0,"signed_curvature_per_mm":b.1}),
                )
            }
            DeviationMm {
                contour,
                points_mm,
                closed,
                spacing_mm,
            } => {
                let a = c.contours.get(*contour).context("missing contour")?;
                ensure!(
                    a.closed == *closed
                        && points_mm.len() >= 2 + usize::from(*closed)
                        && *spacing_mm > 0.,
                    "invalid target or closure mismatch"
                );
                let b = Contour {
                    p: points_mm.iter().copied().map(Vec2::from).collect(),
                    closed: *closed,
                };
                let f = directed(a, &b, *spacing_mm)?;
                let r = directed(&b, a, *spacing_mm)?;
                (
                    f.0.max(r.0),
                    json!({"measured_to_target":f,"target_to_measured":r,"spacing_mm":spacing_mm}),
                )
            }
        };
        ensure!(value.is_finite(), "invalid section result");
        Ok((value as f64, evidence))
    }
}
