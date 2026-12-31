use crate::{
    reference::Registration,
    reference_raster::{Sample, raster},
    scene,
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use glam::Vec2;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Dark,
    Light,
    Edge,
    Center,
    Ridge,
    Valley,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    points: Vec<Vec2>,
    mode: Mode,
    radius: f32,
    #[serde(default)]
    snap: f32,
    #[serde(default)]
    objects: Vec<String>,
    width: Option<f32>,
    spacing: Option<f32>,
    minimum: Option<f32>,
}
fn lum(rgb: &[u8]) -> f32 {
    (0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32) / 255.
}
fn signal(mode: Mode, [a, b, c]: [f32; 3]) -> f32 {
    match mode {
        Mode::Dark | Mode::Valley => (a + c) * 0.5 - b,
        Mode::Light | Mode::Ridge => b - (a + c) * 0.5,
        Mode::Edge => (a - c).abs(),
        Mode::Center => 1.,
    }
}
fn search(
    radius: f32,
    minimum: f32,
    mut score: impl FnMut(f32) -> Option<f32>,
) -> Option<(f32, f32)> {
    let n = (radius * 4.).floor() as i32;
    let mut best = None;
    let mut max = 0.;
    for i in -n..=n {
        let t = i as f32 * 0.25;
        if let Some(v) = score(t)
            && v >= minimum
        {
            let rank = v / (1. + (t / radius).powi(2));
            if rank > max {
                max = rank;
                best = Some((t, v));
            }
        }
    }
    best
}

pub fn features(
    parts: &Objects,
    view: &Registration,
    path: &Path,
    samples: bool,
    baseline: Option<&Path>,
) -> Result<Value> {
    let (camera, [x, y, w, h], image, ignore) = view.calibrated(None)?;
    let data = fs::read(path)?;
    let tracks: BTreeMap<String, Track> = serde_json::from_slice(&data)?;
    ensure!(!tracks.is_empty(), "empty feature set");
    let mut hash = blake3::Hasher::new();
    hash.update(b"feature-measurements-v1")
        .update(&data)
        .update(&fs::read(&view.book)?)
        .update(view.name.as_bytes());
    let scope = hash.finalize().to_hex().to_string();
    let before = if let Some(file) = baseline {
        let before: Value = serde_json::from_slice(&fs::read(file)?)?;
        ensure!(
            before["features"]["scope"] == scope,
            "feature baseline mismatch"
        );
        Some(before)
    } else {
        None
    };
    let objects: Vec<_> = parts.iter().collect();
    let mut out = json!({"scope":scope});
    let min = Vec2::new(x as f32, y as f32);
    let max = min + Vec2::new(w as f32, h as f32);
    let inside = |p: Vec2| p.cmpge(min).all() && p.cmplt(max).all();
    let visible = |p: Vec2| {
        inside(p)
            && !ignore.iter().any(|&[a, b, c, d]| {
                p.x >= a as f32 && p.x < (a + c) as f32 && p.y >= b as f32 && p.y < (b + d) as f32
            })
    };
    let mut lo = max;
    let mut hi = min;
    let mut total = 0;
    for (label, t) in &tracks {
        let width = t.width.unwrap_or(1.5);
        ensure!(
            t.points.len() >= 2
                && t.points.iter().all(|&p| inside(p))
                && (0.25..=128.).contains(&t.radius)
                && (0.0..=64.).contains(&t.snap)
                && (0.25..=64.).contains(&width)
                && (0.5..=512.).contains(&t.spacing.unwrap_or(3.))
                && t.minimum.unwrap_or(0.) >= 0.,
            "invalid feature {label}"
        );
        ensure!(
            t.mode != Mode::Center || !t.objects.is_empty(),
            "center requires object selection"
        );
        for pattern in &t.objects {
            ensure!(
                parts.keys().any(|k| scene::matches(k, pattern)),
                "unknown object {pattern}"
            );
        }
        for &p in &t.points {
            let pad = Vec2::splat(t.radius + t.snap + width + 1.);
            lo = lo.min(p - pad);
            hi = hi.max(p + pad);
        }
    }
    let start = lo.floor().max(min);
    let size = (hi.ceil().min(max) - start) * 4.;
    let stride = size.x as usize;
    ensure!(
        stride * size.y as usize <= 12_000_000,
        "split distant features into smaller batches"
    );
    let mut zoom = camera.clone();
    zoom.origin = (camera.origin - start) * 4.;
    zoom.scale /= 4.;
    let model = raster(parts, &zoom, [0, 0, stride, size.y as usize], true)?;
    let sample = |p: Vec2| -> Option<Sample> {
        let q = (p - start) * 4.;
        if !visible(p) || q.min_element() < 0. || q.cmpge(size).any() {
            return None;
        }
        let mut hit = model[q.y as usize * stride + q.x as usize]?;
        let grid = q - Vec2::splat(0.5);
        let ij = grid.floor();
        if ij.min_element() >= 0. && (ij + Vec2::ONE).cmplt(size).all() {
            let i = ij.y as usize * stride + ij.x as usize;
            let uv = grid - ij;
            if let [Some(a), Some(b), Some(c), Some(d)] = [i, i + 1, i + stride, i + stride + 1]
                .map(|j| model[j].filter(|s| s.object == hit.object))
            {
                let top = a.depth + (b.depth - a.depth) * uv.x;
                let bottom = c.depth + (d.depth - c.depth) * uv.x;
                hit.depth = top + (bottom - top) * uv.y;
            }
        }
        Some(hit)
    };
    let source =
        |p: Vec2| visible(p).then(|| lum(&image.rgba[p.y as usize * image.width + p.x as usize]));
    let (mut loss_sum, mut sample_sum, mut matched_sum, mut skipped) =
        (0f64, 0usize, 0usize, 0usize);
    for (label, t) in tracks {
        let width = t.width.unwrap_or(1.5);
        let spacing = t.spacing.unwrap_or(3.);
        let depth = matches!(t.mode, Mode::Ridge | Mode::Valley);
        let minimum = t.minimum.unwrap_or(if depth { 0.05 } else { 0.025 });
        let accept = |s: Sample| {
            t.objects.is_empty()
                || t.objects
                    .iter()
                    .any(|pattern| scene::matches(objects[s.object as usize].0, pattern))
        };
        let mut rows = Vec::new();
        let (mut error, mut matched, mut count, mut rejected, mut relief) =
            (0., 0usize, 0usize, 0usize, 0.);
        let mut blockers = BTreeMap::new();
        let mut worst = None;
        let mut peak = -1.;
        for (index, seg) in t.points.windows(2).enumerate() {
            let dir = seg[1] - seg[0];
            ensure!(dir.length() > 0., "duplicate feature point in {label}");
            let normal = dir.normalize().perp();
            let n = (dir.length() / spacing).ceil() as usize;
            total += n + 1;
            ensure!(total <= 50000, "too many feature samples");
            for step in usize::from(index > 0)..=n {
                let guide = seg[0].lerp(seg[1], step as f32 / n as f32);
                if !visible(guide) {
                    rejected += 1;
                    continue;
                }
                let target = if t.snap > 0. {
                    let mode = match t.mode {
                        Mode::Edge => Mode::Edge,
                        Mode::Light => Mode::Light,
                        _ => Mode::Dark,
                    };
                    let Some((d, _)) = search(t.snap, 0.025, |d| {
                        let p = guide + normal * d;
                        Some(signal(
                            mode,
                            [
                                source(p - normal * width)?,
                                source(p)?,
                                source(p + normal * width)?,
                            ],
                        ))
                    }) else {
                        rejected += 1;
                        continue;
                    };
                    guide + normal * d
                } else {
                    guide
                };
                count += 1;
                let get = |d: f32| sample(target + normal * d);
                let hit = if t.mode == Mode::Center {
                    let mut best = None;
                    let mut start = None;
                    let n = (t.radius * 4.).floor() as i32;
                    for i in -n..=n + 1 {
                        if i <= n && get(i as f32 / 4.).is_some_and(accept) {
                            start.get_or_insert(i);
                        } else if let Some(a) = start.take() {
                            if a == -n || i > n {
                                continue;
                            }
                            let mid = (a + i - 1) as f32 / 8.;
                            if best.is_none_or(|(d, _): (f32, f32)| mid.abs() < d.abs()) {
                                best = Some((mid, (i - a) as f32 / 4.));
                            }
                        }
                    }
                    best
                } else {
                    search(t.radius, minimum, |d| {
                        let b = get(d).filter(|s| accept(*s))?;
                        let a = get(d - width)?;
                        let c = get(d + width)?;
                        if depth && (a.object != b.object || b.object != c.object) {
                            return None;
                        }
                        Some(signal(
                            t.mode,
                            [a, b, c].map(|s| if depth { s.depth } else { lum(&s.color) }),
                        ))
                    })
                };
                let Some((d, strength)) = hit else {
                    let surface = get(0.);
                    let name = surface.map(|s| objects[s.object as usize].0);
                    if let Some(s) = surface
                        && !accept(s)
                    {
                        *blockers
                            .entry(objects[s.object as usize].0)
                            .or_insert(0usize) += 1;
                    }
                    if samples {
                        rows.push(json!({"target":target,"missing":true,"visible_object":name}));
                    }
                    continue;
                };
                let s = get(d).context("invalid feature correspondence")?;
                let (name, m) = objects[s.object as usize];
                let p = m.p[s.vertex as usize];
                let [right, up, front] = camera.axes;
                let factor = camera.scale
                    * camera
                        .distance
                        .map_or(1., |dist| 1. - front.dot(p - camera.center) / dist);
                let delta = (up * normal.y - right * normal.x) * d * factor;
                let row = json!({"target":target,"model":target+normal*d,"offset_px":d,"strength":strength,"object":name,"vertex":s.vertex,"at_mm":p,"delta_mm":delta});
                if d.abs() > peak {
                    peak = d.abs();
                    worst = Some(row.clone());
                }
                if samples {
                    rows.push(row);
                }
                error += d.abs();
                matched += 1;
                relief += strength;
            }
        }
        let mut result = json!({"samples":count,"excluded":rejected,"matched":matched,"missing":count-matched,
            "mae_px":(matched>0).then(||error/matched as f32),"worst":worst});
        if count > 0 {
            let loss = (error + (count - matched) as f32 * t.radius) / count as f32;
            loss_sum += loss as f64 * count as f64;
            sample_sum += count;
            matched_sum += matched;
            result["loss_px"] = json!(loss);
            if let Some(base) = &before
                && let Some(old) = base["features"]["tracks"][&label]["loss_px"].as_f64()
            {
                result["loss_delta_px"] = json!(loss as f64 - old);
            }
        }
        if !blockers.is_empty() {
            result["other_surfaces_at_misses"] = json!(blockers);
        }
        if depth && matched > 0 {
            result["mean_relief_mm"] = json!(relief / matched as f32);
        }
        if samples {
            result["points"] = json!(rows);
        }
        skipped += rejected;
        out["tracks"][label] = result;
    }
    out["summary"] = json!({"samples":sample_sum,"matched":matched_sum,"missing":sample_sum-matched_sum,"excluded":skipped,
        "loss_px":(sample_sum>0).then(||loss_sum/sample_sum as f64)});
    if let Some(b) = before
        && let (Some(curr), Some(prev)) = (
            out["summary"]["loss_px"].as_f64(),
            b["features"]["summary"]["loss_px"].as_f64(),
        )
    {
        out["summary"]["loss_delta_px"] = json!(curr - prev);
    }
    Ok(out)
}
