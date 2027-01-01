use crate::{
    reference_camera::Camera,
    reference_raster::{Sample, selected},
    scene::{self, Objects},
    studio::Shot,
};
use anyhow::{Result, ensure};
use glam::Vec2;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    name: String,
    camera: Shot,
    size: usize,
    objects: Vec<String>,
    weight: f64,
    max_silhouette_px: Option<f64>,
    max_normal_rms_deg: Option<f64>,
    max_depth_rms_mm: Option<f64>,
    max_boundary_fraction: Option<f64>,
    min_feature_iou: Option<f64>,
    min_feature_pixels: Option<usize>,
}

struct ShotData {
    name: String,
    camera: Camera,
    size: usize,
    selected: BTreeSet<usize>,
    source: Vec<Option<Sample>>,
    limits: [Option<f64>; 5],
    min_pixels: usize,
}

fn line(a: &mut [f64]) {
    let mut env: Vec<(usize, f64, f64)> = vec![];
    for (x, &v) in a.iter().enumerate() {
        if !v.is_finite() {
            continue;
        }
        let mut start = f64::NEG_INFINITY;
        while let Some(&(p, y, z)) = env.last() {
            start = (v - y + (x * x - p * p) as f64) / (2. * (x - p) as f64);
            if start > z {
                break;
            }
            env.pop();
            start = f64::NEG_INFINITY;
        }
        env.push((x, v, start));
    }
    if env.is_empty() {
        return;
    }
    let mut at = 0;
    for (x, v) in a.iter_mut().enumerate() {
        while at + 1 < env.len() && env[at + 1].2 <= x as f64 {
            at += 1;
        }
        *v = env[at].1 + (x.abs_diff(env[at].0) as f64).powi(2);
    }
}

fn distance(a: &[Option<Sample>], n: usize) -> Vec<f64> {
    let mut d: Vec<_> = a
        .iter()
        .map(|p| if p.is_some() { 0. } else { f64::INFINITY })
        .collect();
    for r in d.chunks_exact_mut(n) {
        line(r);
    }
    let mut col = vec![0.; n];
    for x in 0..n {
        for y in 0..n {
            col[y] = d[y * n + x];
        }
        line(&mut col);
        for y in 0..n {
            d[y * n + x] = col[y].sqrt();
        }
    }
    d
}
#[derive(Default)]
pub(super) struct Views {
    shots: Vec<ShotData>,
    pub weights: BTreeMap<String, Vec<f64>>,
}
impl Views {
    pub fn read(file: Option<&Path>, src: &Objects) -> Result<Self> {
        let mut result = Self::default();
        let Some(path) = file else { return Ok(result) };
        let goals: Vec<Goal> = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(!goals.is_empty(), "expected at least one view");
        let mut names = BTreeSet::new();
        let items: Vec<_> = src.iter().collect();
        let mut pixels = 0;
        for g in goals {
            ensure!(
                (16..=2048).contains(&g.size)
                    && g.weight.is_finite()
                    && g.weight >= 1.
                    && g.weight <= 1e6
                    && names.insert(g.name.clone()),
                "invalid view size, priority or duplicate view"
            );
            let n = g.size;
            pixels += n * n;
            ensure!(pixels <= 16_777_216, "view suite exceeds 16M pixels");
            let limits = [
                g.max_silhouette_px,
                g.max_normal_rms_deg,
                g.max_depth_rms_mm,
                g.max_boundary_fraction,
                g.min_feature_iou,
            ];
            for (i, v) in limits.iter().enumerate() {
                ensure!(
                    v.is_none_or(|x| x.is_finite() && x >= 0. && (i < 3 || x <= 1.)),
                    "invalid view tolerance"
                );
            }
            let c = g.camera.camera(g.name.clone())?;
            let camera = Camera {
                origin: Vec2::splat(n as f32 / 2.),
                scale: c.span / n as f32,
                axes: [c.right, c.up, c.forward],
                center: c.center,
                distance: None,
            };
            camera.validate()?;
            let scope = scene::selection(src, &g.objects)?;
            let ids: BTreeSet<_> = items
                .iter()
                .enumerate()
                .filter_map(|(i, (name, _))| scope.contains(name.as_str()).then_some(i))
                .collect();
            let mut source = selected(src, &camera, [0, 0, n, n], true, false, |_| true)?;
            mask(&mut source, &ids);
            ensure!(
                source.iter().any(Option::is_some),
                "view {} has no visible source samples",
                g.name
            );
            for (k, s) in source.iter().enumerate() {
                let Some(h) = s else { continue };
                let (name, m) = items[h.object as usize];
                let border = [
                    (!k.is_multiple_of(n)).then(|| k - 1),
                    k.checked_sub(n),
                    (k % n + 1 < n).then_some(k + 1),
                    Some(k + n),
                ]
                .into_iter()
                .any(|idx| {
                    idx.and_then(|i| source.get(i))
                        .copied()
                        .flatten()
                        .is_none_or(|q| {
                            q.object != h.object
                                || q.normal.dot(h.normal) < 0.90
                                || q.color.iter().zip(h.color).any(|(a, b)| a.abs_diff(b) > 40)
                        })
                });
                let weights = result
                    .weights
                    .entry(name.clone())
                    .or_insert_with(|| vec![1.; m.f.len()]);
                let w = &mut weights[h.face as usize];
                *w = (*w).max(if border { g.weight } else { g.weight.sqrt() });
            }
            result.shots.push(ShotData {
                name: g.name,
                camera,
                size: n,
                selected: ids,
                source,
                limits,
                min_pixels: g.min_feature_pixels.unwrap_or(1),
            });
        }
        Ok(result)
    }
    pub fn evaluate(&self, target: &Objects, limit: usize) -> Result<Value> {
        let mut checks = vec![];
        let mut passed = true;
        let entries: Vec<_> = target.keys().collect();
        for view in &self.shots {
            let n = view.size;
            let mut t = selected(target, &view.camera, [0, 0, n, n], true, false, |_| true)?;
            mask(&mut t, &view.selected);
            let s = &view.source;
            let [sd, td] = [distance(s, n), distance(&t, n)];
            let (mut angle, mut depth, mut contour, mut matched, mut visible) =
                (0., 0., 0f64, 0usize, 0usize);
            let mut features = BTreeMap::<u32, (usize, usize, usize)>::new();
            for (k, (a, b)) in s.iter().zip(&t).enumerate() {
                if a.is_none() && b.is_none() {
                    continue;
                }
                visible += 1;
                if let Some(x) = a {
                    features.entry(x.object).or_default().0 += 1;
                    contour = contour.max(td[k]);
                }
                if let Some(y) = b {
                    features.entry(y.object).or_default().1 += 1;
                    contour = contour.max(sd[k]);
                }
                if let (Some(x), Some(y)) = (a, b)
                    && x.object == y.object
                {
                    features.entry(x.object).or_default().2 += 1;
                    matched += 1;
                    angle +=
                        (x.normal.dot(y.normal).clamp(-1., 1.).acos().to_degrees() as f64).powi(2);
                    depth += ((x.depth - y.depth) as f64).powi(2);
                }
            }
            let total = features.len();
            let mut ranked:Vec<_>=features.into_iter().filter(|(_, (a,b,c))| a+b-c >= view.min_pixels).map(|(i,(a,b,c))|{
                let iou=c as f64/(a+b-c) as f64;
                (iou,json!({"object":entries[i as usize],"source_px":a,"target_px":b,"iou":iou,"rule":{"objects":[entries[i as usize]],"min_triangles":target[entries[i as usize]].f.len()*2}}))
            }).collect();
            ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
            let rms = |v: f64| (v / matched.max(1) as f64).sqrt();
            let values = [
                contour,
                rms(angle),
                rms(depth),
                1. - matched as f64 / visible as f64,
                ranked.first().map_or(0., |x| x.0),
            ];
            let ok = matched > 0
                && (!ranked.is_empty() || view.limits[4].is_none())
                && values
                    .iter()
                    .zip(view.limits)
                    .enumerate()
                    .all(|(i, (&x, t))| t.is_none_or(|t| if i == 4 { x >= t } else { x <= t }));
            passed &= ok;
            checks.push(json!({"name":view.name,"passed":ok,"matched_px":matched,"union_px":visible,"max_silhouette_px":contour,"normal_rms_deg":(matched>0).then_some(values[1]),"depth_rms_mm":(matched>0).then_some(values[2]),"boundary_fraction":values[3],"min_feature_iou":ranked.first().map(|x|x.0),"excluded_features":total-ranked.len(),"min_feature_pixels":view.min_pixels,"findings":ranked.into_iter().take(limit).map(|x|x.1).collect::<Vec<_>>()}));
        }
        Ok(json!({"passed":passed,"checks":checks}))
    }
}
fn mask(p: &mut [Option<Sample>], objects: &BTreeSet<usize>) {
    for s in p {
        if s.is_some_and(|hit| !objects.contains(&(hit.object as usize))) {
            *s = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squared_distance_envelope() {
        for mask in 0..256u32 {
            let mut a: Vec<_> = (0..8)
                .map(|x| {
                    if mask & (1 << x) == 0 {
                        f64::INFINITY
                    } else {
                        (x * x % 7) as f64
                    }
                })
                .collect();
            let source = a.clone();
            line(&mut a);
            for (x, d) in a.iter().enumerate() {
                let exact = source
                    .iter()
                    .enumerate()
                    .map(|(y, v)| v + (y.abs_diff(x) as f64).powi(2))
                    .fold(f64::INFINITY, f64::min);
                assert_eq!(*d, exact);
            }
        }
    }
}
