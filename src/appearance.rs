use anyhow::{Result, ensure};
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Frame {
    pub size: usize,
    pub color: Vec<[u8; 4]>,
    pub unshadowed: Vec<[u8; 4]>,
    pub clay: Vec<[u8; 4]>,
    pub signals: Vec<[u8; 4]>,
    pub ids: Vec<u32>,
    pub normal: Vec<[u8; 4]>,
    pub albedo: Vec<[u8; 4]>,
}

impl Frame {
    fn validate(&self, objects: usize) -> Result<()> {
        let n = self.size;
        ensure!(
            n > 0 && n.checked_mul(n) == Some(self.ids.len()),
            "invalid frame dimensions"
        );
        for layer in [
            &self.color,
            &self.unshadowed,
            &self.clay,
            &self.signals,
            &self.normal,
            &self.albedo,
        ] {
            ensure!(layer.len() == self.ids.len(), "incomplete appearance layer");
        }
        ensure!(
            self.ids.iter().all(|&v| v as usize <= objects),
            "unmapped appearance object ID"
        );
        Ok(())
    }
    fn interior(&self, i: usize, id: u32) -> bool {
        let n = self.size;
        [i - n, i, i + n]
            .into_iter()
            .all(|j| (j - 1..=j + 1).all(|k| self.ids[k] == id && self.color[k][3] == 255))
    }
    fn ridge(&self, i: usize, id: u32, x: usize, y: usize, sample: impl Fn(usize) -> u8) -> f32 {
        let n = self.size;
        let center = sample(i) as f32;
        let mut strength = 0f32;
        for (step, space) in [(1, x.min(n - 1 - x)), (n, y.min(n - 1 - y))] {
            for d in 1..=space.min(3) {
                let (a, b) = (i - d * step, i + d * step);
                if self.ids[a] != id || self.ids[b] != id {
                    break;
                }
                let left = sample(a) as f32 - center;
                let right = sample(b) as f32 - center;
                if left * right > 0. {
                    strength = strength.max(left.abs().min(right.abs()));
                }
            }
        }
        strength / 255.
    }
}

fn linear(v: u8) -> f32 {
    let s = v as f32 / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn rgb([r, g, b, _]: [u8; 4], lut: &[f32; 256]) -> Vec3 {
    Vec3::new(lut[r as usize], lut[g as usize], lut[b as usize])
}

fn motion(frame: &Frame, shifted: &Frame, i: usize, lut: &[f32; 256]) -> (f32, f32) {
    let sample = |f: &Frame, forward: bool| {
        let pair = |j| {
            let step = if forward { j + 1 } else { j - 1 };
            rgb(f.color[j], lut).lerp(rgb(f.color[step], lut), 0.375 * 0.5)
        };
        let row = if forward { i + f.size } else { i - f.size };
        pair(i).lerp(pair(row), 0.25 * 0.5)
    };
    let base = rgb(frame.color[i], lut).distance_squared(rgb(shifted.color[i], lut)) / 3.;
    let aligned = sample(frame, false).distance_squared(sample(shifted, true)) / 3.;
    (base, aligned)
}

const CHANNELS: [&str; 8] = [
    "beauty",
    "unshadowed",
    "clay",
    "albedo",
    "normal",
    "shadow_delta",
    "roughness",
    "metallic",
];

fn high_pass(frame: &Frame, i: usize, lut: &[f32; 256]) -> [f32; 8] {
    let n = frame.size;
    let filter = |map: &[[u8; 4]], normal: bool| {
        let at = |j: usize| {
            if normal {
                let [r, g, b, _] = map[j];
                Vec3::new(r as f32, g as f32, b as f32) / 127.5 - Vec3::ONE
            } else {
                rgb(map[j], lut)
            }
        };
        at(i) - 0.25 * (at(i - 1) + at(i + 1) + at(i - n) + at(i + n))
    };
    let finish = |map: &[[u8; 4]]| {
        let at = |j: usize| map[j][3] as f32 / 255.;
        Vec3::splat(at(i) - 0.25 * (at(i - 1) + at(i + 1) + at(i - n) + at(i + n)))
    };
    let beauty = filter(&frame.color, false);
    let unshadowed = filter(&frame.unshadowed, false);
    [
        beauty,
        unshadowed,
        filter(&frame.clay, false),
        filter(&frame.albedo, false),
        filter(&frame.normal, true),
        beauty - unshadowed,
        finish(&frame.normal),
        finish(&frame.albedo),
    ]
    .map(|v| v.length_squared() / 3.)
}

fn round(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn mean(sum: f64, count: usize) -> Option<f64> {
    (count != 0).then(|| round(sum / count as f64))
}

fn rms(squared: f64, count: usize) -> Option<f64> {
    (count != 0).then(|| round((squared / count as f64).sqrt()))
}

#[derive(Default, Clone, Copy)]
struct Variation {
    count: usize,
    squared: [f64; 8],
}

impl Variation {
    fn add(&mut self, samples: [f32; 8]) {
        self.count += 1;
        for (sum, v) in self.squared.iter_mut().zip(samples) {
            *sum += v as f64;
        }
    }
    fn report(&self) -> Value {
        Value::Object(
            CHANNELS
                .iter()
                .zip(self.squared)
                .map(|(&name, sum)| (name.to_owned(), json!(rms(sum, self.count))))
                .collect(),
        )
    }
}

const KINDS: [&str; 11] = [
    "frame_contact",
    "saturation",
    "highlight",
    "shadow_risk",
    "shadow_ridge",
    "motion",
    "detail",
    "shadow_sensitive",
    "albedo",
    "roughness",
    "metallic",
];
const THRESHOLDS: [f32; KINDS.len()] = [
    1.,
    1.,
    1. / 255.,
    0.1,
    0.05,
    0.015,
    0.025,
    0.05,
    0.000001,
    0.000001,
    0.000001,
];
const BLOCK: usize = 24;

#[derive(Default, Clone, Copy)]
struct Peak {
    count: usize,
    value: f32,
    pixel: [usize; 2],
    min: [usize; 2],
    max: [usize; 2],
}

impl Peak {
    fn add(&mut self, x: usize, y: usize, value: f32) {
        if self.count == 0 {
            self.min = [x, y]
        }
        self.count += 1;
        self.min = [self.min[0].min(x), self.min[1].min(y)];
        self.max = [self.max[0].max(x), self.max[1].max(y)];
        if value > self.value {
            self.pixel = [x, y];
            self.value = value
        }
    }
    fn score(self) -> f32 {
        self.value * (self.count as f32).sqrt()
    }
}

#[derive(Default)]
struct Region {
    peaks: [Peak; KINDS.len()],
    variation: Variation,
}

#[derive(Default)]
struct Summary {
    surface: usize,
    sides: [usize; 4],
    white: usize,
    coincident: usize,
    sums: [f64; 4],
    maxima: [f32; 4],
    variation: Variation,
    matched: usize,
    raw: f64,
    compensated: f64,
    hits: [usize; KINDS.len()],
    controls: [usize; 3],
    ranks: [Vec<(f32, Value)>; KINDS.len()],
}

impl Summary {
    fn record(&mut self, id: u32, region: Region, objects: &[String], limit: usize) {
        for (k, peak) in region.peaks.into_iter().enumerate() {
            if peak.count == 0 {
                continue;
            }
            self.hits[k] += peak.count;
            let score = peak.score();
            let list = &mut self.ranks[k];
            let at = list.partition_point(|entry| entry.0 >= score);
            if at >= limit {
                continue;
            }
            let mut item = json!({
                "object":objects[id as usize-1],"peak_px":peak.pixel,"peak":round(peak.value as f64),
                "bounds_px":[peak.min,peak.max],"pixels":peak.count
            });
            if k >= 3 && region.variation.count > 0 {
                item["local_rms"] = region.variation.report();
            }
            list.insert(at, (score, item));
            list.truncate(limit);
        }
    }

    fn report(self, size: usize) -> Value {
        let mut ranked = Value::Object(Default::default());
        for (k, name) in KINDS.iter().enumerate() {
            ranked[*name] = json!({
                "threshold":round(THRESHOLDS[k] as f64),
                "pixels":self.hits[k],
                "regions":self.ranks[k].iter().map(|(_,v)|v).collect::<Vec<_>>()
            })
        }
        let signal = |k: usize| {
            json!({
                "mean":mean(self.sums[k],self.surface),
                "peak":(self.surface>0).then(||round(self.maxima[k] as f64))
            })
        };
        json!({
            "coverage":{
                "size_px":size,"surface_px":self.surface,"interior_px":self.variation.count,
                "frame_contact_px":self.hits[0],
                "edges_px":{"left":self.sides[0],"right":self.sides[1],"top":self.sides[2],"bottom":self.sides[3]}
            },
            "highlights":{"saturated_px":self.hits[1],"white_px":self.white,
                "specular_luma":signal(1),"excess":signal(2),"excess_px":self.hits[2]},
            "shadow_control":{"raw_ridge_px":self.controls[0],"corrected_ridge_px":self.controls[1],"raw_only_px":self.controls[2],"sensitive_px":self.hits[7]},
            "shadow":{"attenuation":signal(0),"bias_risk":signal(3),"risk_px":self.hits[3],
                "ridge_px":self.hits[4],"ridge_with_risk_px":self.coincident,"visible_highpass_rms":rms(self.variation.squared[5],self.variation.count)},
            "motion":{"matched_px":self.matched,"excluded_surface_px":self.surface-self.matched,
                "raw_rms":rms(self.raw,self.matched),"compensated_rms":rms(self.compensated,self.matched),
                "shift_px":[0.375,0.25]},
            "variation":self.variation.report(),
            "ranked":ranked,
            "method":{
                "scope":"Screen-space estimates. Frame contact suggests possible cropping. Saturation means any sRGB channel reached 255. Excess and specular signals cap at one.",
                "shadow_control":"Compare identical samples with flat and slope-aware depth tests. Raw-only ridges cross the 0.05 threshold only in the flat test. Sensitive ranks locate a drop in ridge amplitude of at least 0.05. Both maps are zero with shadows off.",
                "shadow":"Bias risk estimates potential self-shadowing. Ridges are measured attenuation peaks or troughs against both neighbors 1–3 pixels away. Thin cast shadows also qualify.",
                "motion":"Linear RGB RMS on matching opaque 3x3 interiors, compared directly and at a bilinear midpoint. A residual suggests shimmer, resampling error or visibility changes.",
                "variation":"RMS of center minus four-neighbor mean on opaque interiors. Linear RGB, signed geometry normals, scalar roughness and metallic. Shadow delta uses beauty minus unshadowed. Compare with clay and albedo for attribution. Contrast alone does not establish a defect.",
                "ranking":"Per object in 24x24 blocks by peak times square root of affected pixels. Inclusive zero-based [x,y] bounds from top left. Local RMS uses the entire object interior in that block."
            }
        })
    }
}

pub fn analyze_surfaces(
    frame: &mut Frame,
    shifted: &mut Frame,
    objects: &[String],
    limit: usize,
) -> Result<Value> {
    let mut sources = BTreeMap::new();
    let mut map = vec![0];
    for (i, name) in objects.iter().enumerate() {
        map.push(*sources.entry(name).or_insert((i + 1) as u32));
    }
    if sources.len() == objects.len() {
        return analyze(frame, shifted, objects, limit);
    }
    let remap = |f: &mut Frame| -> Result<Vec<u32>> {
        f.validate(objects.len())?;
        let ids = f.ids.iter().map(|&id| map[id as usize]).collect();
        Ok(std::mem::replace(&mut f.ids, ids))
    };
    let old = remap(frame)?;
    let result = remap(shifted).and_then(|other| {
        let r = analyze(frame, shifted, objects, limit);
        shifted.ids = other;
        r
    });
    frame.ids = old;
    result
}
pub fn analyze(frame: &Frame, shifted: &Frame, objects: &[String], limit: usize) -> Result<Value> {
    frame.validate(objects.len())?;
    shifted.validate(objects.len())?;
    ensure!(
        frame.size == shifted.size,
        "mismatched appearance frame dimensions"
    );
    let n = frame.size;
    let lut = std::array::from_fn(|i| linear(i as u8));
    let mut report = Summary::default();
    for by in (0..n).step_by(BLOCK) {
        for bx in (0..n).step_by(BLOCK) {
            let mut regions = BTreeMap::<u32, Region>::new();
            for y in by..(by + BLOCK).min(n) {
                for x in bx..(bx + BLOCK).min(n) {
                    let i = y * n + x;
                    let id = frame.ids[i];
                    if id == 0 {
                        continue;
                    }
                    let region = regions.entry(id).or_default();
                    report.surface += 1;
                    let sides = [x == 0, x + 1 == n, y == 0, y + 1 == n];
                    for (count, side) in report.sides.iter_mut().zip(sides) {
                        *count += side as usize
                    }
                    let edge = sides.contains(&true);
                    let [r, g, b, _] = frame.color[i];
                    let saturated = r.max(g).max(b) == 255;
                    report.white += usize::from(r.min(g).min(b) == 255);
                    let channels = frame.signals[i].map(|v| v as f32 / 255.);
                    for (k, value) in channels.into_iter().enumerate() {
                        report.sums[k] += value as f64;
                        report.maxima[k] = report.maxima[k].max(value);
                    }
                    let mut scores = [
                        edge as u8 as f32,
                        saturated as u8 as f32,
                        channels[2],
                        channels[3],
                        0.,
                        0.,
                        0.,
                        0.,
                        0.,
                        0.,
                        0.,
                    ];
                    if !edge && frame.interior(i, id) {
                        let detail = high_pass(frame, i, &lut);
                        region.variation.add(detail);
                        report.variation.add(detail);
                        scores[4] = frame.ridge(i, id, x, y, |j| frame.signals[j][0]);
                        let raw = frame.ridge(i, id, x, y, |j| frame.clay[j][3]);
                        let corrected = frame.ridge(i, id, x, y, |j| frame.unshadowed[j][3]);
                        let threshold = THRESHOLDS[4];
                        report.controls[0] += usize::from(raw >= threshold);
                        report.controls[1] += usize::from(corrected >= threshold);
                        report.controls[2] +=
                            usize::from(raw >= threshold && corrected < threshold);
                        scores[7] = (raw - corrected).max(0.);
                        report.coincident +=
                            usize::from(scores[3] >= THRESHOLDS[3] && scores[4] >= THRESHOLDS[4]);
                        scores[6] = detail[0].sqrt();
                        scores[8] = detail[3].sqrt();
                        scores[9] = detail[6].sqrt();
                        scores[10] = detail[7].sqrt();
                        if shifted.interior(i, id) {
                            let (a, b) = motion(frame, shifted, i, &lut);
                            report.matched += 1;
                            report.raw += a as f64;
                            report.compensated += b as f64;
                            scores[5] = b.sqrt();
                        }
                    }
                    for (k, value) in scores.into_iter().enumerate() {
                        if value >= THRESHOLDS[k] {
                            region.peaks[k].add(x, y, value)
                        }
                    }
                }
            }
            for (id, region) in regions {
                report.record(id, region, objects, limit)
            }
        }
    }
    let mut data = report.report(n);
    let mut geometry = blake3::Hasher::new();
    let mut shadows = blake3::Hasher::new();
    let mut identities = vec![[0u8; 8]];
    for name in objects {
        identities.push(
            blake3::hash(name.as_bytes()).as_bytes()[..8]
                .try_into()
                .unwrap(),
        );
    }
    for f in [frame, shifted] {
        let mut controls = Vec::with_capacity(n * 10);
        for row in (0..f.ids.len()).step_by(n) {
            controls.clear();
            for i in row..row + n {
                controls.extend_from_slice(&identities[f.ids[i] as usize]);
                if f.ids[i] > 0 {
                    controls.extend_from_slice(&f.normal[i][..3]);
                    controls.extend_from_slice(&f.clay[i][..3]);
                }
            }
            geometry.update(&controls);
            controls.clear();
            for i in row..row + n {
                if f.ids[i] > 0 {
                    controls.extend([
                        f.clay[i][3],
                        f.unshadowed[i][3],
                        f.signals[i][0],
                        f.signals[i][3],
                    ]);
                }
            }
            shadows.update(&controls);
        }
    }
    data["controls"] = json!({
        "geometry":geometry.finalize().to_hex().as_str(),
        "shadow":shadows.finalize().to_hex().as_str()
    });
    data["method"]["controls"] = json!(
        "BLAKE3 over both visible sample grids. Geometry uses source object names, geometric normals and clay RGB. Shadow uses raw, corrected and selected attenuation plus bias risk. Quantized screen signals cannot rule out hidden changes."
    );
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> Frame {
        let size = 16;
        let solid = vec![[128, 128, 128, 255]; size * size];
        Frame {
            size,
            color: solid.clone(),
            unshadowed: solid.clone(),
            clay: solid.clone(),
            albedo: solid,
            signals: vec![[0; 4]; size * size],
            ids: vec![1; size * size],
            normal: vec![[128, 128, 255, 255]; size * size],
        }
    }

    fn report(a: &Frame, b: &Frame) -> Value {
        analyze(a, b, &["test".into()], 1).unwrap()
    }

    #[test]
    fn material_partitions_preserve_interior_and_surface_identity() {
        let mut f = flat();
        let mut g = flat();
        let original = report(&f, &g);
        f.ids[50..110].fill(3);
        g.ids[55..115].fill(3);
        let changed = analyze_surfaces(
            &mut f,
            &mut g,
            &["test".into(), "hidden".into(), "test".into()],
            1,
        )
        .unwrap();
        assert_eq!(changed["controls"], original["controls"]);
        assert_eq!(changed["coverage"], original["coverage"]);
        assert_eq!(changed["motion"], original["motion"]);
        assert_eq!(f.ids[51], 3);
        assert_eq!(g.ids[114], 3);
    }

    #[test]
    fn flat_depth_control_isolated_from_material() {
        let mut f = flat();
        for i in (0..f.ids.len()).step_by(2) {
            f.clay[i][3] = 0;
        }
        let v = report(&f, &f);
        assert_eq!(v["shadow_control"]["raw_only_px"], 196);
        assert_eq!(v["shadow_control"]["corrected_ridge_px"], 0);
        assert_eq!(v["ranked"]["shadow_sensitive"]["pixels"], 196);
        assert_eq!(v["variation"]["albedo"], 0.);
    }

    #[test]
    fn finish_variation_is_distinct_from_geometry_and_tint() {
        let mut a = flat();
        let original = report(&a, &a);
        a.normal[36][3] = 42;
        a.albedo[74][3] = 0;
        let result = report(&a, &a);
        assert_eq!(result["controls"], original["controls"]);
        assert_eq!(result["variation"]["normal"], 0.);
        assert_eq!(result["variation"]["albedo"], 0.);
        for (channel, pixel) in [("roughness", [4, 2]), ("metallic", [10, 4])] {
            assert!(result["variation"][channel].as_f64().unwrap() > 0.);
            assert_eq!(
                result["ranked"][channel]["regions"][0]["peak_px"],
                json!(pixel)
            );
        }
        a.normal[36][0] = 44;
        assert_ne!(
            report(&a, &a)["controls"]["geometry"],
            original["controls"]["geometry"]
        );
        a.signals[36][0] = 44;
        assert_ne!(
            report(&a, &a)["controls"]["shadow"],
            original["controls"]["shadow"]
        );
    }

    #[test]
    fn flat_interiors_and_clipping() {
        let mut f = flat();
        let v = report(&f, &f);
        assert_eq!(v["coverage"]["frame_contact_px"], 60);
        assert_eq!(v["motion"]["matched_px"], 196);
        assert_eq!(v["motion"]["compensated_rms"], 0.);
        assert_eq!(v["variation"]["beauty"], 0.);
        f.color[20] = [255, 150, 75, 255];
        f.signals[20] = [0, 210, 80, 0];
        let v = report(&f, &f);
        assert_eq!(v["highlights"]["saturated_px"], 1);
        assert_eq!(
            v["ranked"]["highlight"]["regions"][0]["peak_px"],
            json!([4, 1])
        );
        f.ids.fill(0);
        assert!(report(&f, &f)["motion"]["compensated_rms"].is_null());
        f.ids[1] = 2;
        assert!(analyze(&f, &f, &["test".into()], 2).is_err());
    }

    #[test]
    fn stripes_separate_shadow_material_and_bias() {
        let mut f = flat();
        for i in (0..f.ids.len()).step_by(2) {
            f.color[i] = [48, 48, 48, 255];
            f.signals[i][0] = 160;
        }
        let shadow = report(&f, &f);
        assert_eq!(shadow["shadow"]["ridge_px"], 196);
        assert_eq!(shadow["shadow"]["risk_px"], 0);
        assert!(shadow["variation"]["shadow_delta"].as_f64().unwrap() > 0.04);
        assert_eq!(shadow["variation"]["albedo"], 0.);
        f.unshadowed.clone_from(&f.color);
        f.albedo.clone_from(&f.color);
        f.signals.fill([0, 0, 0, 100]);
        let material = report(&f, &f);
        assert_eq!(material["shadow"]["ridge_px"], 0);
        assert_eq!(material["shadow"]["risk_px"], 256);
        assert_eq!(material["variation"]["shadow_delta"], 0.);
        assert_eq!(material["variation"]["clay"], 0.);
        assert!(material["variation"]["albedo"].as_f64().unwrap() > 0.04);
    }

    #[test]
    fn single_shadow_edge_has_contrast_without_banding() {
        let mut f = flat();
        for i in 0..f.ids.len() {
            if i % f.size >= f.size / 2 {
                f.color[i] = [64, 64, 64, 255];
                f.signals[i][0] = 170;
            }
        }
        let v = report(&f, &f);
        assert_eq!(v["shadow"]["ridge_px"], 0);
        assert!(v["variation"]["shadow_delta"].as_f64().unwrap() > 0.);
        assert_eq!(v["ranked"]["detail"]["regions"][0]["object"], "test");
        assert_eq!(
            v["ranked"]["detail"]["regions"][0]["bounds_px"],
            json!([[7, 1], [8, 14]])
        );
    }

    #[test]
    fn subpixel_reprojection_and_identity_mask() {
        let mut a = flat();
        let mut b = flat();
        for i in 0..a.ids.len() {
            let color = |s: u8| [s, s, s, 255];
            let code = (8 * (i % a.size) + 4 * (i / a.size) + 40) as u8;
            a.color[i] = color(code);
            b.color[i] = color(code - 4);
        }
        let m = &report(&a, &b)["motion"];
        assert!(m["raw_rms"].as_f64().unwrap() > 0.005);
        assert!(m["compensated_rms"].as_f64().unwrap() < 0.001);
        b.color[136] = [255; 4];
        let v = report(&a, &b);
        assert_eq!(
            v["ranked"]["motion"]["regions"][0]["peak_px"],
            json!([8, 8])
        );
        b.ids[136] = 0;
        let v = report(&a, &b);
        assert_eq!(v["motion"]["matched_px"], 187);
        assert_eq!(v["ranked"]["motion"]["pixels"], 0);
    }
}
