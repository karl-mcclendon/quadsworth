use super::*;
use crate::{
    material::{linear, srgb},
    reference_camera::Camera,
    reference_image::Image,
    reference_raster,
};
use raster::Pixel;

#[derive(Default)]
struct Surface {
    color: Vec3,
    normal: Vec3,
    orm: Vec3,
    flow: Vec2,
    finish: Vec3,
}
impl Surface {
    fn add(&mut self, [color, normal, orm, flow]: [[u8; 3]; 4], weight: f32) {
        self.color += Vec3::from(color.map(|c| linear(c as f32 / 255.))) * weight;
        self.normal += mip::decode(normal) * weight;
        self.orm += Vec3::from(orm.map(|c| c as f32 / 255.)) * weight;
        self.flow += mip::unpack(flow) * weight;
    }
    fn shade(&self, frame: glam::Mat3, scale: f32, view: Vec3, light: Vec3) -> Vec3 {
        let local = self.normal * Vec3::new(scale, scale, 1.);
        let n = (frame * local).normalize_or(frame.z_axis);
        let (y, x) = (0.5 * self.flow.y.atan2(self.flow.x)).sin_cos();
        let axis = frame * Vec3::new(x, y, 0.);
        let half = (light + view).normalize();
        let gloss = 1. - self.orm.y;
        let along = half.dot(axis - n * axis.dot(n));
        let spec = (half.dot(n).max(0.).powi(2) + self.flow.length() * along * along)
            .clamp(0., 1.)
            .powf(2. + 48. * gloss * gloss);
        let reflectance = Vec3::splat(0.04 * self.finish.x).lerp(self.color, self.orm.z);
        let inv = 1. / self.finish.z.powi(2).max(0.04);
        let sheen = self.finish.y
            * (2. + inv)
            * (1. - n.dot(half).powi(2)).max(0.).powf(inv * 0.5)
            * n.dot(light).max(0.)
            / (8. * std::f32::consts::PI);
        self.color * (0.2 + 0.8 * (1. - self.orm.z) * n.dot(light).max(0.))
            + reflectance * spec * (0.3 + gloss)
            + Vec3::splat(sheen)
    }
}
struct Maps {
    base: Vec<Image>,
    flow: Option<Image>,
    finish: Option<Image>,
}
fn baseline(ctx: &ContextData, report: &Value) -> Result<Option<Maps>> {
    let Some(path) = &ctx.opts.baseline else {
        return Ok(None);
    };
    let old: Value = serde_json::from_slice(&fs::read(path.join("report.json"))?)?;
    ensure!(
        old["target_revision"] == report["target_revision"]
            && fs::read(path.join("atlas.json"))? == fs::read(ctx.stage.join("atlas.json"))?,
        "baseline requires the same target revision and atlas"
    );
    let load = |name: &str| -> Result<Image> {
        let file = path.join(format!("{name}.png"));
        let image = Image::read(&file)?;
        ensure!(
            image.width == ctx.opts.size && image.height == ctx.opts.size,
            "baseline dimensions differ"
        );
        Ok(image)
    };
    let optional = |key: &str| -> Result<Option<Image>> {
        path.join(format!("{key}.png"))
            .try_exists()?
            .then(|| load(key))
            .transpose()
    };
    Ok(Some(Maps {
        base: vec![load("base-color")?, load("normal")?, load("orm")?],
        flow: optional("anisotropy")?,
        finish: optional("finish")?,
    }))
}
#[derive(Default)]
struct Score {
    count: usize,
    errors: [f64; 4],
    validation: [f64; 4],
    worst: f32,
    center: Vec3,
    mismatch: usize,
    wrong_family: usize,
    wrong_object: usize,
    unresolved: usize,
}
#[derive(Default)]
struct Seen {
    count: usize,
    outside: usize,
    paired: usize,
    hits: f64,
}
const TRIALS: [f32; 3] = [1., 0.65, 1.25];
fn error(a: Vec3, b: Vec3) -> f32 {
    (a - b).abs().element_sum() / 3.
}
struct Observation {
    slot: usize,
    before: Option<Vec3>,
    albedo: Vec3,
    index: usize,
    taps: [(usize, f32); 4],
    frame: glam::Mat3,
    light: [Vec3; 2],
    front: Vec3,
    reference: [Vec3; 2],
}
impl Observation {
    fn read(&self, pixels: &[Pixel]) -> Surface {
        let mut s = Surface::default();
        for (i, w) in self.taps {
            let p = &pixels[i];
            s.add([p.color, p.normal, p.orm, p.flow], w);
            s.finish += Vec4::from(p.finish.map(|x| x as f32 / 255.)).truncate() * w;
        }
        s
    }
    fn previous(&self, maps: &Maps) -> Surface {
        let mut s = Surface::default();
        for (i, w) in self.taps {
            let fetch = |m: &Image| {
                let [r, g, b, _] = m.rgba[i];
                [r, g, b]
            };
            s.add(
                [
                    fetch(&maps.base[0]),
                    fetch(&maps.base[1]),
                    fetch(&maps.base[2]),
                    maps.flow.as_ref().map_or([255, 128, 0], fetch),
                ],
                w,
            );
            let finish = maps.finish.as_ref().map_or(Vec3::X, |m| {
                Vec3::new(
                    m.rgba[i][3] as f32 / 255.,
                    linear(m.rgba[i][0] as f32 / 255.),
                    maps.base[2].rgba[i][3] as f32 / 255.,
                )
            });
            s.finish += finish * w;
        }
        s
    }
    fn compare(&self, s: &Surface, k: f32) -> [f32; 2] {
        [0, 1].map(|i| {
            error(
                self.reference[i],
                s.shade(self.frame, k, self.front, self.light[i]),
            )
        })
    }
}
pub(super) struct Review {
    samples: Vec<Observation>,
    scores: Vec<Score>,
    scales: Vec<f32>,
    old: Option<Maps>,
}
fn rgba(color: Vec3) -> [u8; 4] {
    let [r, g, b] = color.to_array().map(srgb);
    [r, g, b, 255]
}

impl Review {
    pub(super) fn start(
        ctx: &ContextData,
        jobs: &[Job],
        edges: &[seam::Edges],
        pixels: &mut [Pixel],
        report: &mut Value,
    ) -> Result<Self> {
        let old = baseline(ctx, report)?;
        let target: Objects = jobs
            .iter()
            .map(|j| (j.name.to_owned(), j.mesh.clone()))
            .collect();
        let source: Vec<_> = ctx.parts.keys().collect();
        let lookup: Vec<_> = target
            .keys()
            .map(|name| jobs.iter().position(|j| j.name == name).unwrap())
            .collect();
        let mut seen: BTreeMap<_, Seen> = source
            .iter()
            .map(|s| (s.as_str(), Seen::default()))
            .collect();
        for row in report["objects"].as_array().unwrap() {
            for (key, count) in row["contributions"].as_object().unwrap() {
                seen.get_mut(key.as_str()).unwrap().hits += count.as_f64().unwrap();
            }
        }
        let mut samples = vec![];
        let mut scores: Vec<Score> = jobs.iter().map(|_| Score::default()).collect();
        let n = ctx.opts.size.clamp(128, 768);
        let [lo, hi] = target.values().chain(ctx.parts.values()).fold(
            [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
            |[l, h], m| {
                let [a, b] = m.bounds();
                [l.min(a), h.max(b)]
            },
        );
        let scale = (hi - lo).max_element() / (n - 2) as f32;
        let mut outside = 0;
        let mut extra = 0;
        let mut offset = 0;
        for (front, up) in [
            (Vec3::Z, Vec3::Y),
            (-Vec3::Z, Vec3::Y),
            (Vec3::X, Vec3::Y),
            (-Vec3::X, Vec3::Y),
            (Vec3::Y, -Vec3::Z),
            (-Vec3::Y, Vec3::Z),
        ] {
            let right = up.cross(front);
            let cam = Camera {
                axes: [right, up, front],
                center: (hi + lo) * 0.5,
                origin: Vec2::splat(n as f32 / 2.),
                distance: None,
                scale,
            };
            let high = reference_raster::raster(ctx.parts, &cam, [0, 0, n, n], false)?;
            let low = reference_raster::raster(&target, &cam, [0, 0, n, n], false)?;
            let start = offset;
            offset += n * n;
            for (slot, (a, b)) in high.into_iter().zip(low).enumerate() {
                let Some(a) = a else {
                    extra += usize::from(b.is_some());
                    continue;
                };
                let name = source[a.object as usize].as_str();
                let coverage = seen.get_mut(name).unwrap();
                coverage.count += 1;
                let Some(b) = b else {
                    outside += 1;
                    coverage.outside += 1;
                    continue;
                };
                let index = lookup[b.object as usize];
                let j = &jobs[index];
                let paired = j.sources.contains(name) || j.extras.contains(name);
                coverage.paired += usize::from(paired);
                let score = &mut scores[index];
                score.mismatch += usize::from(!paired);
                let mut ob = observation(ctx, j, name, [a, b], index, start + slot, &cam);
                score.unresolved += usize::from(
                    ob.taps
                        .iter()
                        .any(|&(i, w)| pixels[i].chart == 0 && w > 0.01),
                );
                let key = ob.taps.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
                let id = pixels[key].source_id;
                let family = |key: usize| {
                    ctx.library
                        .families
                        .get(source[key])
                        .map_or(source[key].as_str(), |p| p.0.as_str())
                };
                score.wrong_object += usize::from(id != a.object + 1);
                score.wrong_family +=
                    usize::from(id == 0 || family((id - 1) as usize) != family(a.object as usize));
                let current = ob.read(pixels);
                let mut results = [[0.; 2]; 4];
                for (id, k) in TRIALS.iter().enumerate() {
                    results[id] = ob.compare(&current, *k);
                }
                if let Some(maps) = &old {
                    let prev = ob.previous(maps);
                    results[3] = ob.compare(&prev, 1.);
                    ob.before = Some(prev.shade(ob.frame, 1., front, ob.light[0]));
                }
                score.count += 1;
                for (id, [fit, check]) in results.iter().enumerate() {
                    score.errors[id] += *fit as f64;
                    score.validation[id] += *check as f64;
                }
                if results[0][1] > score.worst {
                    score.worst = results[0][1];
                    let [i, k, l] = j.mesh.f[b.face as usize].map(|v| v as usize);
                    let Vec3 { x, y, z } = b.barycentric;
                    score.center = j.mesh.p[i] * x + j.mesh.p[k] * y + j.mesh.p[l] * z;
                }
                samples.push(ob);
            }
        }
        let mut rows = vec![];
        let mut missing = 0;
        let mut visible = 0;
        for (name, entry) in seen {
            let [a, b] = ctx.parts[name].bounds();
            visible += usize::from(entry.count > 0);
            missing += usize::from(entry.count > 0 && entry.hits == 0.);
            rows.push(json!({"source":name,"visible_samples":entry.count,"paired_samples":entry.paired,"silhouette_samples":entry.outside,"equivalent_texels":entry.hits,"selector":{"objects":[name],"center_mm":(a+b)*0.5,"radius_mm":a.distance(b)*0.5}}));
        }
        rows.sort_by_key(|r| {
            (
                r["equivalent_texels"] != 0.,
                std::cmp::Reverse(r["visible_samples"].as_u64().unwrap()),
            )
        });
        report["source_coverage"] = json!({"views":6,"resolution":n,"visible_objects":visible,"visible_without_texels":missing,"source_only_pixels":outside,"target_only_pixels":extra,"objects":rows});
        let mut chart_scale = BTreeMap::new();
        let mut scales = vec![];
        for ((j, edge), score) in jobs.iter().zip(edges).zip(&scores) {
            let locked = j.rules.iter().any(|r| r.normal_strength.is_some())
                || ctx.repair.is_none_or(|r| r.protected(j.name));
            let best = (0..3)
                .min_by(|&a, &b| score.errors[a].total_cmp(&score.errors[b]))
                .unwrap();
            let k = if !locked
                && score.count >= 32
                && score.errors[best] < 0.99 * score.errors[0]
                && score.validation[best] < 0.99 * score.validation[0]
            {
                TRIALS[best]
            } else {
                1.
            };
            scales.push(k);
            if k != 1. {
                for &chart in &edge.charts {
                    chart_scale.insert(chart, k);
                }
            }
        }
        for p in pixels {
            if let Some(&k) = chart_scale.get(&p.chart) {
                p.normal = mip::encode(mip::decode(p.normal) * Vec3::new(k, k, 1.));
            }
        }
        Ok(Self {
            samples,
            scores,
            scales,
            old,
        })
    }

    pub(super) fn finish(
        self,
        ctx: &ContextData,
        jobs: &[Job],
        pixels: &[Pixel],
        report: &mut Value,
    ) -> Result<()> {
        let n = ctx.opts.size.clamp(128, 768);
        if !ctx.opts.focus.is_empty() {
            close_up(ctx, jobs, pixels, self.old.as_ref(), report)?;
        }
        let columns = if self.old.is_some() { 3 } else { 2 };
        let mut image = Image {
            width: columns * n,
            height: 2 * n,
            rgba: vec![[33, 39, 48, 255]; 2 * columns * n * n],
        };
        let mut measured = vec![0.; jobs.len()];
        let mut bins = BTreeMap::new();
        let mut alias = vec![0; jobs.len()];
        for ob in &self.samples {
            let current = ob.read(pixels);
            measured[ob.index] += ob.compare(&current, 1.)[1] as f64;
            let key = ob.taps.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
            if let Some(&v) = bins.get(&key) {
                if error(v, ob.albedo) > 0.08 {
                    alias[ob.index] += 1;
                }
            } else {
                bins.insert(key, ob.albedo);
            }
            if ob.slot < 2 * n * n {
                let dest = ob.slot / n * image.width + ob.slot % n;
                image.rgba[dest] = rgba(ob.reference[0]);
                if let Some(c) = ob.before {
                    image.rgba[dest + n] = rgba(c);
                }
                image.rgba[dest + (columns - 1) * n] =
                    rgba(current.shade(ob.frame, 1., ob.front, ob.light[0]));
            }
        }
        image.save(&ctx.stage.join("appearance.png"))?;
        let mut findings = vec![];
        let mut initial = 0.;
        let mut baseline = 0.;
        let mut unobserved = vec![];
        for (i, j) in jobs.iter().enumerate() {
            let s = &self.scores[i];
            if s.count == 0 {
                unobserved.push(j.name);
                continue;
            }
            let count = s.count as f64;
            initial += s.validation[0];
            baseline += s.validation[3];
            let action = if s.mismatch * 4 > s.count {
                "inspect_geometry"
            } else if alias[i] * 20 > s.count {
                "increase_density"
            } else {
                "inspect_projection"
            };
            let radius = j.mesh.bounds()[0].distance(j.mesh.bounds()[1]) * 0.1;
            findings.push(json!({"object":j.name,"samples":s.count,"error":measured[i]/count,"before_repair":s.validation[0]/count,"baseline":self.old.is_some().then_some(s.validation[3]/count),"normal_scale":self.scales[i],"foreign_source":s.mismatch,"center_object_mismatch":s.wrong_object,"center_family_mismatch":s.wrong_family,"conflicting_texel_samples":alias[i],"empty_taps":s.unresolved,"action":action,"selector":{"objects":[j.name],"center_mm":s.center,"radius_mm":radius}}));
        }
        findings.sort_by(|a, b| {
            b["error"]
                .as_f64()
                .unwrap()
                .total_cmp(&a["error"].as_f64().unwrap())
        });
        let count = self.samples.len().max(1) as f64;
        report["appearance"] = json!({"metric":"linear RGB MAE, validation light, shared silhouette, standard material maps only","excluded":["viewer fiber lobes","procedural microdetail","ambient occlusion","compression"],"samples":self.samples.len(),"error":measured.iter().sum::<f64>()/count,"before_repair":initial/count,"baseline":self.old.is_some().then_some(baseline/count),"unobserved":unobserved,"repairs":self.scales.iter().filter(|&&s|s!=1.).count(),"objects":findings});
        Ok(())
    }
}

fn observation(
    ctx: &ContextData,
    j: &Job,
    name: &str,
    [a, b]: [reference_raster::Sample; 2],
    index: usize,
    slot: usize,
    cam: &Camera,
) -> Observation {
    let [right, up, front] = cam.axes;
    let light = [
        (front + up * 0.6 - right * 0.8).normalize(),
        (front * 0.45 + right + up * 0.25).normalize(),
    ];
    let [i, k, l] = j.mesh.f[b.face as usize].map(|v| v as usize);
    let Vec3 { x, y, z } = b.barycentric;
    let s = &j.stream;
    let uv = s.uv[i] * x + s.uv[k] * y + s.uv[l] * z;
    let normal = (s.normals[i] * x + s.normals[k] * y + s.normals[l] * z).normalize_or(front);
    let frame = source::basis(
        normal,
        s.tangents[i] * x + s.tangents[k] * y + s.tangents[l] * z,
    );
    let taps = mip::taps(uv, ctx.opts.size);
    let src = ctx
        .library
        .interpolate(name, a.face as usize, a.barycentric, front);
    let reference = Surface {
        finish: src.finish,
        color: src.color,
        normal: frame.transpose() * src.normal,
        orm: src.orm,
        flow: mip::axial((frame.transpose() * src.flow).truncate(), src.flow.length()),
    };
    let reference = light.map(|l| reference.shade(frame, 1., front, l));
    Observation {
        slot,
        albedo: src.color,
        before: None,
        index,
        taps,
        frame,
        light,
        front,
        reference,
    }
}

fn close_up(
    ctx: &ContextData,
    jobs: &[Job],
    pixels: &[Pixel],
    old: Option<&Maps>,
    report: &mut Value,
) -> Result<()> {
    let target: Objects = jobs
        .iter()
        .map(|j| (j.name.to_owned(), j.mesh.clone()))
        .collect();
    let selected = scene::selection(&target, &ctx.opts.focus)?;
    let source: Vec<_> = ctx.parts.keys().collect();
    let lookup: Vec<_> = target
        .keys()
        .map(|name| jobs.iter().position(|j| j.name == name).unwrap())
        .collect();
    let [lo, hi] = selected.iter().fold(
        [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
        |[l, h], &s| {
            let [a, b] = target[s].bounds();
            [l.min(a), h.max(b)]
        },
    );
    let n = 512;
    let res = 2 * n;
    let columns = if old.is_some() { 3 } else { 2 };
    let mut sheet = Image {
        width: columns * n,
        height: 2 * n,
        rgba: vec![[33, 39, 48, 255]; 2 * columns * n * n],
    };
    let mut errors = [0f64; 2];
    let mut count = 0;
    for (row, front) in [Vec3::Z, -Vec3::Z].into_iter().enumerate() {
        let cam = Camera {
            axes: [Vec3::Y.cross(front), Vec3::Y, front],
            center: (hi + lo) * 0.5,
            origin: Vec2::splat(n as f32),
            distance: None,
            scale: (hi - lo).max_element() * 1.08 / res as f32,
        };
        let high = reference_raster::raster(ctx.parts, &cam, [0, 0, res, res], false)?;
        let low = reference_raster::raster(&target, &cam, [0, 0, res, res], false)?;
        let bg = Vec3::new(0.015, 0.02, 0.03);
        for slot in 0..n * n {
            let start = 2 * (slot / n * res + slot % n);
            let mut sum = [Vec3::ZERO; 3];
            let mut compare = [Vec3::ZERO; 3];
            let mut shared = 0;
            for i in [start, start + 1, start + res, start + res + 1] {
                let (Some(a), Some(b)) = (high[i], low[i]) else {
                    for s in &mut sum {
                        *s += bg;
                    }
                    continue;
                };
                let index = lookup[b.object as usize];
                let j = &jobs[index];
                let ob = observation(ctx, j, source[a.object as usize], [a, b], index, slot, &cam);
                let current = ob.read(pixels);
                let previous = old.map(|v| ob.previous(v));
                let shade = |light| {
                    [
                        ob.reference[light],
                        current.shade(ob.frame, 1., front, ob.light[light]),
                        previous.as_ref().map_or(Vec3::ZERO, |s| {
                            s.shade(ob.frame, 1., front, ob.light[light])
                        }),
                    ]
                };
                for (s, c) in sum.iter_mut().zip(shade(0)) {
                    *s += c;
                }
                if selected.contains(j.name) {
                    shared += 1;
                    for (s, c) in compare.iter_mut().zip(shade(1)) {
                        *s += c;
                    }
                }
            }
            if shared > 0 {
                count += 1;
                for k in 0..2 {
                    errors[k] += (error(compare[0], compare[k + 1]) / shared as f32) as f64;
                }
            }
            let dest = (row * n + slot / n) * sheet.width + slot % n;
            sheet.rgba[dest] = rgba(sum[0] * 0.25);
            sheet.rgba[dest + (columns - 1) * n] = rgba(sum[1] * 0.25);
            if old.is_some() {
                sheet.rgba[dest + n] = rgba(sum[2] * 0.25);
            }
        }
    }
    sheet.save(&ctx.stage.join("focus.png"))?;
    let mae = |k: usize| (count > 0).then(|| errors[k] / count as f64);
    report["focus"] = json!({"objects":ctx.opts.focus,"samples":count,"views":2,"samples_per_pixel":4,"error":mae(0),"baseline":old.and_then(|_|mae(1))});
    Ok(())
}
