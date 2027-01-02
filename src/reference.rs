use crate::{
    based, extension,
    mesh::{View, parse_vec},
    parent,
    reference_camera::Camera,
    reference_image::Image,
    reference_raster::raster,
    scene::Objects,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

type Rect = [usize; 4];
type Book = BTreeMap<String, Reference>;
pub fn rect(s: &str) -> Result<Rect> {
    let r: Rect = s
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .ok()
        .context("expected x,y,width,height")?;
    ensure!(valid(r), "invalid rectangle");
    Ok(r)
}
fn valid([x, y, w, h]: Rect) -> bool {
    w > 0 && h > 0 && x.checked_add(w).is_some() && y.checked_add(h).is_some()
}
fn pixel(s: &str) -> Result<Vec2> {
    let (x, y) = s.split_once(',').context("expected x,y")?;
    let p = Vec2::new(x.parse()?, y.parse()?);
    ensure!(p.is_finite(), "invalid pixel");
    Ok(p)
}
#[derive(Serialize, Deserialize)]
struct Mark {
    pixel: Vec2,
    object: String,
    at: String,
}
#[derive(Serialize, Deserialize)]
struct Reference {
    image: PathBuf,
    digest: String,
    crop: Rect,
    camera: Camera,
    threshold: u8,
    mask: Option<PathBuf>,
    mask_digest: Option<String>,
    ignore: Vec<Rect>,
    marks: BTreeMap<String, Mark>,
}
#[derive(Subcommand)]
pub enum Action {
    #[command(about = "Register a PNG and its camera in a shared .qref file")]
    Add {
        #[command(flatten)]
        target: Registration,
        image: PathBuf,
        #[arg(long, value_enum, default_value = "front")]
        view: View,
        #[arg(long,value_parser=rect)]
        crop: Option<Rect>,
        #[arg(long,value_parser=pixel,allow_hyphen_values=true,help="Pixel x,y corresponding to --center")]
        origin: Option<Vec2>,
        #[arg(long,value_parser=parse_vec,allow_hyphen_values=true,default_value="0,0,0")]
        center: Vec3,
        #[arg(
            long,
            conflicts_with = "height",
            help = "Millimeters per pixel at the center"
        )]
        scale: Option<f32>,
        #[arg(long, help = "World height of crop in millimeters")]
        height: Option<f32>,
        #[arg(long, help = "Perspective eye distance in mm, otherwise orthographic")]
        distance: Option<f32>,
        #[arg(long, default_value_t = 40)]
        threshold: u8,
        #[arg(
            long,
            help = "White foreground on black, same dimensions as source PNG"
        )]
        mask: Option<PathBuf>,
        #[arg(long,value_parser=rect)]
        ignore: Vec<Rect>,
        #[arg(long)]
        replace: bool,
    },
    #[command(about = "Fit camera to JSON pairs of [[x,y,z],[u,v]] in mm and pixels")]
    Fit {
        #[command(flatten)]
        target: Registration,
        pairs: PathBuf,
    },
    #[command(about = "Track an image point against a model anchor")]
    Mark {
        #[command(flatten)]
        target: Registration,
        label: String,
        #[arg(value_parser=pixel)]
        pixel: Vec2,
        #[arg(long, default_value = "base")]
        object: String,
        #[arg(long)]
        at: Option<String>,
    },
    #[command(about = "Read saved camera, source and observations")]
    Show {
        #[command(flatten)]
        target: Registration,
    },
}
#[derive(Args)]
pub struct Registration {
    pub book: PathBuf,
    pub name: String,
}
#[derive(Args)]
#[group(id = "CompareArgs")]
pub struct Compare {
    #[command(flatten)]
    registration: Registration,
    #[arg(long,value_parser=rect,help="Measure only this source rectangle x,y,width,height")]
    region: Option<Rect>,
    #[arg(long)]
    overlay: Option<PathBuf>,
    #[arg(long)]
    heatmap: Option<PathBuf>,
    #[arg(long, default_value_t = 0.55)]
    opacity: f32,
    #[arg(long, help = "Report horizontal extents every N rows")]
    rows: Option<usize>,
    #[arg(long, help = "Report vertical extents every N columns")]
    columns: Option<usize>,
    #[arg(
        long,
        help = "Include all foreground intervals on sampled rows and columns"
    )]
    runs: bool,
    #[arg(
        long,
        help = "Compare against a previous JSON report with identical calibration and scope"
    )]
    baseline: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 5,
        help = "Return up to N largest local differences and suggested edits"
    )]
    errors: usize,
}
fn read(book: &Path) -> Result<Book> {
    extension(book, "qref")?;
    Ok(serde_json::from_slice(
        &fs::read(book).with_context(|| book.display().to_string())?,
    )?)
}
fn digest(path: &Path) -> Result<String> {
    Ok(blake3::hash(&fs::read(path)?).to_hex().to_string())
}
fn contains([x, y, w, h]: Rect, r: Rect) -> bool {
    valid([x, y, w, h])
        && valid(r)
        && r[0] >= x
        && r[1] >= y
        && r[0] + r[2] <= x + w
        && r[1] + r[3] <= y + h
}
fn check_mask(path: &Path, image: &Image) -> Result<Image> {
    let mask = Image::read(path)?;
    ensure!(
        (mask.width, mask.height) == (image.width, image.height),
        "mask size differs from image"
    );
    Ok(mask)
}
impl Action {
    pub fn run(&self) -> Result<Value> {
        let action = self;
        let Registration { book, name } = match self {
            Action::Add { target, .. }
            | Action::Mark { target, .. }
            | Action::Fit { target, .. }
            | Action::Show { target } => target,
        };
        let name = name.as_str();
        extension(book, "qref")?;
        ensure!(!name.is_empty() && name != "*", "invalid reference name");
        let mut views = if !book.try_exists()? && matches!(action, Action::Add { .. }) {
            Book::new()
        } else {
            read(book)?
        };
        let dir = parent(book);
        let mut report = json!({"book":book,"name":name});
        if let Action::Add {
            image,
            view,
            crop,
            origin,
            center,
            scale,
            height,
            distance,
            threshold,
            mask,
            ignore,
            replace,
            ..
        } = action
        {
            ensure!(*view != View::Sheet, "select one camera");
            ensure!(
                *replace || !views.contains_key(name),
                "reference exists, use --replace to reset"
            );
            let input = Image::read(image)?;
            let full = [0, 0, input.width, input.height];
            let crop = crop.unwrap_or(full);
            ensure!(
                contains(full, crop) && ignore.iter().all(|&r| contains(full, r)),
                "rectangle outside image"
            );
            if let Some(m) = mask {
                check_mask(m, &input)?;
            }
            let camera = Camera {
                origin: origin.unwrap_or(Vec2::new(
                    crop[0] as f32 + crop[2] as f32 / 2.,
                    crop[1] as f32 + crop[3] as f32 / 2.,
                )),
                scale: scale.unwrap_or_else(|| height.unwrap_or(crop[3] as f32) / crop[3] as f32),
                axes: view.axes(),
                center: *center,
                distance: *distance,
            };
            camera.validate()?;
            views.insert(
                name.into(),
                Reference {
                    image: based(image, dir)?,
                    digest: digest(image)?,
                    crop,
                    camera,
                    threshold: *threshold,
                    mask: mask.as_ref().map(|p| based(p, dir)).transpose()?,
                    mask_digest: mask.as_deref().map(digest).transpose()?,
                    ignore: ignore.clone(),
                    marks: BTreeMap::new(),
                },
            );
        }
        let r = views.get_mut(name).context("unknown reference")?;
        match action {
            Action::Mark {
                label,
                pixel,
                object,
                at,
                ..
            } => {
                ensure!(
                    pixel.min_element() >= 0.
                        && contains(r.crop, [pixel.x as usize, pixel.y as usize, 1, 1]),
                    "mark outside crop"
                );
                r.marks.insert(
                    label.clone(),
                    Mark {
                        pixel: *pixel,
                        object: object.clone(),
                        at: at.clone().unwrap_or_else(|| label.clone()),
                    },
                );
            }
            Action::Fit { pairs, .. } => {
                let points: Vec<(Vec3, Vec2)> = serde_json::from_slice(&fs::read(pairs)?)?;
                report["rms_px"] = json!(r.camera.fit(&points)?);
                r.camera.validate()?;
            }
            _ => {}
        }
        report["reference"] = json!(r);
        if !matches!(action, Action::Show { .. }) {
            crate::save(&views, book)?;
        }
        Ok(report)
    }
}

fn intervals(values: impl Iterator<Item = bool>, offset: usize) -> Vec<[usize; 2]> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (i, on) in values.chain([false]).enumerate() {
        if on {
            start.get_or_insert(offset + i);
        } else if let Some(left) = start.take() {
            ranges.push([left, offset + i - 1]);
        }
    }
    ranges
}

fn bounds(runs: &[[usize; 2]]) -> Option<[usize; 2]> {
    Some([runs.first()?[0], runs.last()?[1]])
}

impl Registration {
    pub fn protect(&self, plan: &mut crate::output::Plan) -> Result<()> {
        plan.inputs.push(self.book.clone());
        for r in read(&self.book)?.into_values() {
            let dir = parent(&self.book);
            plan.inputs.push(dir.join(r.image));
            plan.inputs.extend(r.mask.map(|p| dir.join(p)));
        }
        Ok(())
    }
}
impl Compare {
    pub fn preflight(&self, plan: &mut crate::output::Plan) -> Result<()> {
        for p in self.overlay.iter().chain(self.heatmap.iter()) {
            extension(p, "png")?;
            plan.outputs.push(p.clone());
        }
        if !plan.outputs.is_empty() {
            self.registration.protect(plan)?;
            plan.inputs.extend(self.baseline.clone());
        }
        Ok(())
    }
    pub fn run(&self, parts: &Objects, only: &[String]) -> Result<Value> {
        let Registration { book, name } = &self.registration;
        let views = read(book)?;
        let baseline = self
            .baseline
            .as_ref()
            .map(|file| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(file)?)?) })
            .transpose()?;
        let selection = crate::scene::canonical_patterns(only);
        let measure = |label: &str, r: &Reference| -> Result<Value> {
            let scope = blake3::hash(&serde_json::to_vec(&(label, r, self.region, &selection))?)
                .to_hex()
                .to_string();
            let prior = if let Some(ref data) = baseline {
                let prev = if name == "*" {
                    &data["comparison"][label]
                } else {
                    &data["comparison"]
                };
                ensure!(prev["scope"] == scope, "baseline mismatch for {label}");
                Some(prev)
            } else {
                None
            };
            let mut out = self.compare(parts, book, label, r)?;
            out["scope"] = json!(scope);
            if let Some(prev) = prior {
                let delta = |k: &str| -> Result<i64> {
                    let old = prev[k].as_u64().context("invalid baseline count")?;
                    let count = u32::try_from(old).context("invalid baseline count")?;
                    Ok(out[k].as_i64().unwrap() - i64::from(count))
                };
                let diff = delta("missing_px")? + delta("excess_px")?;
                out["mismatch_delta_px"] = json!(diff);
                if let (Some(a), Some(b)) = (
                    out["silhouette_iou"].as_f64(),
                    prev["silhouette_iou"].as_f64(),
                ) {
                    out["iou_delta"] = json!(a - b);
                }
            }
            Ok(out)
        };
        if name == "*" {
            ensure!(
                self.overlay.is_none() && self.heatmap.is_none() && self.region.is_none(),
                "select one view for images or a region"
            );
            let mut results = json!({});
            for (label, r) in &views {
                results[label] = measure(label, r)?;
            }
            return Ok(results);
        }
        measure(name, views.get(name).context("unknown reference")?)
    }
    fn compare(&self, parts: &Objects, book: &Path, name: &str, r: &Reference) -> Result<Value> {
        r.camera.validate()?;
        ensure!(
            (0.0..=1.0).contains(&self.opacity) && self.rows != Some(0) && self.columns != Some(0),
            "invalid opacity or row interval"
        );
        ensure!(
            !self.runs || self.rows.is_some() || self.columns.is_some(),
            "--runs needs --rows or --columns"
        );
        let dir = parent(book);
        let source = dir.join(&r.image);
        let mask = r.mask.as_ref().map(|p| dir.join(p));
        if let Some(p) = &mask {
            ensure!(
                Some(digest(p)?) == r.mask_digest,
                "mask changed, register it again"
            );
        }
        ensure!(
            digest(&source)? == r.digest,
            "source image changed, register it again"
        );
        let image = Image::read(&source)?;
        let region = self.region.unwrap_or(r.crop);
        let [x, y, w, h] = region;
        ensure!(
            contains([0, 0, image.width, image.height], r.crop) && contains(r.crop, region),
            "region outside registered crop"
        );
        let mut overlay = self
            .overlay
            .as_ref()
            .map(|_| image.crop(region))
            .transpose()?;
        let mut heat = self
            .heatmap
            .as_ref()
            .map(|_| image.crop(region))
            .transpose()?;
        let foreground = if let Some(m) = mask {
            check_mask(&m, &image)?
                .crop(region)?
                .rgba
                .iter()
                .map(|p| p[0] > 127 && p[3] > 127)
                .collect()
        } else {
            let foreground = image.crop(r.crop)?.foreground(r.threshold)?;
            (y..y + h)
                .flat_map(|row| {
                    let start = (row - r.crop[1]) * r.crop[2] + x - r.crop[0];
                    foreground[start..start + w].iter().copied()
                })
                .collect::<Vec<bool>>()
        };
        drop(image);
        let mut ignore = vec![false; w * h];
        for &[a, b, c, d] in &r.ignore {
            ensure!(valid([a, b, c, d]), "invalid exclusion region");
            for row in y.max(b)..(y + h).min(b + d) {
                for col in x.max(a)..(x + w).min(a + c) {
                    ignore[(row - y) * w + col - x] = true;
                }
            }
        }
        let model = raster(parts, &r.camera, region, overlay.is_some())?;
        let scan = |offset: usize,
                    indices: std::iter::StepBy<std::ops::Range<usize>>,
                    mut line: Value| {
            let target = intervals(indices.clone().map(|i| foreground[i] && !ignore[i]), offset);
            let actual = intervals(indices.map(|i| model[i].is_some() && !ignore[i]), offset);
            line["reference"] = json!(bounds(&target));
            line["model"] = json!(bounds(&actual));
            if self.runs {
                line["reference_runs"] = json!(target);
                line["model_runs"] = json!(actual);
            }
            line
        };
        let mut counts = [0usize; 4];
        let mut ignored = 0;
        let mut rows = Vec::new();
        for row in 0..h {
            let start = row * w;
            for i in start..start + w {
                let k = 2 * usize::from(model[i].is_some()) + usize::from(foreground[i]);
                if ignore[i] {
                    ignored += 1;
                } else {
                    counts[k] += 1;
                }
                if let Some(heat) = &mut heat {
                    heat.rgba[i] = if ignore[i] {
                        [52, 52, 58, 255]
                    } else {
                        [
                            [19, 24, 35, 255],
                            [252, 132, 63, 255],
                            [51, 209, 232, 255],
                            [123, 133, 157, 255],
                        ][k]
                    };
                }
                if let Some(overlay) = &mut overlay
                    && let Some(rgb) = model[i].map(|v| v.color)
                {
                    let p = &mut overlay.rgba[i];
                    for j in 0..3 {
                        p[j] = (p[j] as f32 * (1. - self.opacity) + rgb[j] as f32 * self.opacity)
                            .round() as u8;
                    }
                    p[3] = 255;
                }
            }
            if self.rows.is_some_and(|step| row % step == 0) {
                rows.push(scan(x, (start..start + w).step_by(1), json!({"y":row+y})));
            }
        }
        let [_, missing, excess, matched] = counts;
        let union = missing + excess + matched;
        ensure!(ignored < w * h, "region fully excluded");
        let mut report = json!({"name":name,"region":region,"scale_mm_per_px":r.camera.scale,
        "silhouette_iou":(union>0).then(||matched as f64/union as f64),
        "matched_px":matched,"missing_px":missing,"excess_px":excess,"ignored_px":ignored});
        if self.errors > 0 {
            report["errors"] = crate::reference_errors::rank(
                &model,
                &foreground,
                &ignore,
                parts,
                &r.camera,
                region,
                self.errors,
            );
        }
        if self.rows.is_some() {
            report["rows"] = json!(rows);
        }
        if let Some(step) = self.columns {
            let columns: Vec<_> = (0..w)
                .step_by(step)
                .map(|col| scan(y, (col..w * h).step_by(w), json!({"x":x+col})))
                .collect();
            report["columns"] = json!(columns);
        }
        for (label, mark) in &r.marks {
            let Some(m) = parts.get(&mark.object) else {
                report["unresolved"][label] = json!(mark.object);
                continue;
            };
            let point = m.p[m.anchors()(&mark.at)?];
            let p = r
                .camera
                .project(point)
                .context("landmark behind camera")?
                .truncate();
            report["marks"][label] = json!({"reference":mark.pixel,"model":p,"error_px":p.distance(mark.pixel),"delta_px":p-mark.pixel});
        }
        for (path, img) in [(&self.overlay, overlay), (&self.heatmap, heat)] {
            if let (Some(p), Some(img)) = (path, img) {
                img.save(p)?;
            }
        }
        Ok(report)
    }
}

impl Registration {
    pub fn calibrated(&self, region: Option<Rect>) -> Result<(Camera, Rect, Image, Vec<Rect>)> {
        let r = read(&self.book)?
            .remove(&self.name)
            .context("unknown reference")?;
        r.camera.validate()?;
        let source = parent(&self.book).join(&r.image);
        ensure!(
            digest(&source)? == r.digest,
            "source image changed, register it again"
        );
        let image = Image::read(&source)?;
        let rect = region.unwrap_or(r.crop);
        ensure!(
            contains([0, 0, image.width, image.height], r.crop)
                && contains(r.crop, rect)
                && r.ignore.iter().all(|&r| valid(r)),
            "invalid crop, region or exclusion"
        );
        Ok((r.camera, rect, image, r.ignore))
    }
}

pub fn verify(parts: &Objects, book: PathBuf, baseline: PathBuf, max_drop: f64) -> Result<Value> {
    ensure!((0.0..=1.).contains(&max_drop), "invalid allowable IoU drop");
    let opts = Compare {
        registration: Registration {
            book,
            name: "*".into(),
        },
        baseline: Some(baseline),
        region: None,
        overlay: None,
        heatmap: None,
        opacity: 0.55,
        rows: None,
        columns: None,
        runs: false,
        errors: 5,
    };
    let views = opts.run(parts, &[])?;
    let results = views.as_object().context("missing view scores")?;
    ensure!(!results.is_empty(), "no reference views");
    let passed = results
        .values()
        .all(|r| r["iou_delta"].as_f64().is_some_and(|v| v >= -max_drop));
    Ok(json!({"passed":passed,"views":views}))
}
