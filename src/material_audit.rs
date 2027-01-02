use super::{Layout, Objects, assignment};
use crate::{scene::Project, uv};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(clap::Args)]
pub struct AuditOptions {
    #[arg(long, default_value_t = 12.)]
    pub max_anisotropy: f64,
    #[arg(long, default_value_t = uv::MAX_DENSITY_RATIO)]
    pub max_density_ratio: f64,
    #[arg(long)]
    pub target_texels_mm: Option<f64>,
    #[arg(long)]
    pub fail_on_issues: bool,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            max_anisotropy: 12.,
            max_density_ratio: uv::MAX_DENSITY_RATIO,
            target_texels_mm: None,
            fail_on_issues: false,
        }
    }
}
#[derive(Default)]
struct Stats {
    area: f64,
    texels: f64,
    low: f64,
    high: f64,
    stretch: f64,
    worst: Option<usize>,
    invalid: usize,
    distorted: usize,
    off: usize,
    affected: f64,
}
impl Stats {
    fn measure(
        mapped: &uv::Mapped,
        faces: Option<&[usize]>,
        size: usize,
        tile: glam::Vec2,
        opts: &AuditOptions,
    ) -> Self {
        let mut s = Self {
            low: f64::INFINITY,
            ..Self::default()
        };
        let reference = opts
            .target_texels_mm
            .unwrap_or(size as f64 / ((tile.x as f64) * (tile.y as f64)).sqrt());
        let mut worst_ratio = 0.;
        for i in 0..faces.map_or(mapped.mesh.f.len(), <[usize]>::len) {
            let index = faces.map_or(i, |ids| ids[i]);
            let tri = mapped.mesh.f[index];
            let [a, b, c] = tri.map(|v| mapped.mesh.p[v as usize].as_dvec3());
            let [p, q, r] = tri.map(|v| mapped.uv[v as usize].as_dvec2());
            let u = q - p;
            let v = r - p;
            let area = (b - a).cross(c - a).length();
            let det = u.perp_dot(v).abs();
            let texels = det * (size as f64).powi(2);
            s.area += area;
            s.texels += texels;
            if area == 0. || det <= 1e-10 * u.length() * v.length() {
                s.invalid += 1;
                s.affected += area;
                s.worst = Some(index);
                continue;
            }
            let density = (texels / area).sqrt();
            s.low = s.low.min(density);
            s.high = s.high.max(density);
            let ratio = (density / reference).max(reference / density);
            let l = (b - a).length();
            let x = u * tile.as_dvec2() / l;
            let y = (v * tile.as_dvec2() * l - x * (b - a).dot(c - a)) / area;
            let trace = x.length_squared() + y.length_squared();
            let product = det * tile.x as f64 * tile.y as f64 / area;
            let stretch =
                (trace + (trace * trace - 4. * product * product).max(0.).sqrt()) / (2. * product);
            s.stretch = s.stretch.max(stretch);
            let risk = (stretch / opts.max_anisotropy).max(ratio / opts.max_density_ratio);
            if risk > worst_ratio && s.invalid == 0 {
                worst_ratio = risk;
                s.worst = Some(index);
            }
            if ratio > opts.max_density_ratio {
                s.off += 1
            }
            if stretch > opts.max_anisotropy {
                s.distorted += 1
            }
            if risk > 1. {
                s.affected += area
            }
        }
        s
    }
}

pub fn audit(
    parts: &Objects,
    project: &Project,
    path: &Path,
    opts: &AuditOptions,
) -> Result<Value> {
    ensure!(
        opts.max_anisotropy.is_finite()
            && opts.max_anisotropy >= 1.
            && opts.max_density_ratio.is_finite()
            && opts.max_density_ratio >= 1.
            && opts
                .target_texels_mm
                .is_none_or(|t| t.is_finite() && t > 0.),
        "invalid material audit thresholds"
    );
    let layout = Layout::read(path)?;
    layout.validate(parts)?;
    let names: BTreeSet<_> = layout.layers.iter().map(|l| &l.name).collect();
    let mut decoded = BTreeSet::new();
    for (file, recipe) in &layout.recipes {
        for path in recipe.images(file) {
            if decoded.insert(
                path.canonicalize()
                    .with_context(|| path.display().to_string())?,
            ) {
                crate::reference_image::Image::read(&path)
                    .with_context(|| path.display().to_string())?;
            }
        }
    }
    let mut issues = Vec::new();
    let mut rows = Vec::new();
    let mut used = BTreeSet::new();
    let mut totals = BTreeMap::new();
    let mut missing = 0;
    let mut fallback = 0;
    let mut constants = 0;
    let mut textured = 0;
    let mut split = 0;
    let mut failed = 0;
    let mut invalid = 0;
    let mut distorted = 0;
    let mut density = 0;
    for (name, m) in parts {
        let plan = assignment::plan(parts, name, &layout.layers)?;
        if plan.missing > 0 {
            issues.push(json!({"kind":"unassigned","object":name,"triangles":plan.missing}));
            missing += plan.missing;
        }
        if plan.batches.len() > 1 {
            split += 1;
        }
        for batch in plan.batches {
            let layer = batch.layer;
            used.insert(&layer.name);
            let count = batch.faces.as_ref().map_or(m.f.len(), Vec::len);
            *totals.entry(&layer.name).or_insert(0usize) += count;
            let mut row = json!({"object":name,"material":layer.name,"triangles":count,"recipe":layer.surface});
            if layer.include.iter().any(|p| p == "*")
                && !layer
                    .include
                    .iter()
                    .any(|p| p != "*" && super::matches(name, p))
            {
                fallback += count;
                issues.push(json!({"kind":"catch_all","object":name,"material":layer.name,"triangles":count}));
            }
            let Some(file) = &layer.surface else {
                constants += count;
                issues.push(json!({"kind":"constant","object":name,"material":layer.name,"triangles":count}));
                rows.push(row);
                continue;
            };
            let recipe = &layout.recipes[&layout.files[file]];
            let (tile, size) = recipe.dimensions();
            let wear = recipe.wear();
            if wear.ao > 0. && !wear.ao_self {
                ensure!(
                    parts.keys().any(|other| other != name
                        && layer
                            .against
                            .iter()
                            .any(|pattern| crate::scene::matches(other, pattern))),
                    "ambient occlusion without self requires a different object in against for {name}"
                );
            }
            let mapping = layer.mapping.unwrap_or_default();
            row["mode"] = json!(mapping.mode);
            let mapped = assignment::panel(project, name, m, mapping.mode)
                .and_then(|panel| uv::map(m, &mapping, panel.as_ref(), tile));
            let mapped = match mapped {
                Ok(v) => v,
                Err(e) => {
                    failed += count;
                    issues.push(json!({"kind":"mapping","material":layer.name,"object":name,"triangles":count,"error":format!("{e:#}")}));
                    rows.push(row);
                    continue;
                }
            };
            textured += count;
            let stats = Stats::measure(&mapped, batch.faces.as_deref(), size, tile, opts);
            invalid += stats.invalid;
            distorted += stats.distorted;
            density += stats.off;
            let seams = mapped.report["unexpected_seams"]
                .as_u64()
                .context("missing UV seam count")?;
            let tangents = mapped.report["fallback_tangents"]
                .as_u64()
                .context("missing tangent count")?;
            let mut detail = json!({"area_mm2":stats.area*0.5,"texels_mm":(stats.area>0.).then(||(stats.texels/stats.area).sqrt()),
        "min_texels_mm":stats.low,"max_texels_mm":stats.high,"max_anisotropy":stats.stretch,
        "invalid_triangles":stats.invalid,"distorted_triangles":stats.distorted,"density_outliers":stats.off,
        "affected_mm2":stats.affected*0.5,"worst_triangle":stats.worst,"source_unexpected_seams":seams,"source_fallback_tangents":tangents});
            if let Some(i) = stats.worst {
                let [a, b, c] = m.f[i].map(|v| m.p[v as usize]);
                detail["world_mm"] = json!((a + b + c) / 3.);
            }
            row["mapping"] = detail;
            if !mapped.report["relaxation"].is_null() {
                row["relaxation"] = mapped.report["relaxation"].clone();
            }
            if !mapped.report["flow"].is_null() {
                row["flow"] = mapped.report["flow"].clone();
            }
            if stats.invalid + stats.distorted + stats.off > 0 || seams + tangents > 0 {
                let mut issue = row.clone();
                issue["kind"] = json!("uv");
                issues.push(issue);
            }
            rows.push(row);
        }
    }
    let unused = names.difference(&used).collect::<Vec<_>>();
    for n in &unused {
        issues.push(json!({"kind":"unused","material":n}));
    }
    Ok(
        json!({"passed":issues.is_empty(),"objects":parts.len(),"split_objects":split,
 "triangles":missing+textured+constants+failed,"textured_triangles":textured,"unassigned_triangles":missing,"constant_triangles":constants,
 "catch_all_triangles":fallback,"failed_mapping_triangles":failed,"invalid_triangles":invalid,"distorted_triangles":distorted,"density_outliers":density,
 "thresholds":{"max_anisotropy":opts.max_anisotropy,"max_density_ratio":opts.max_density_ratio,"target_texels_mm":opts.target_texels_mm},
 "unused":unused,"material_triangles":totals,"issues":issues,"assignments":rows}),
    )
}
