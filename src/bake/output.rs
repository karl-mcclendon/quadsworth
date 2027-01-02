use super::*;
use raster::{Pixel, Tile};
use std::process::Command;
pub(super) const MAPS: [&str; 9] = [
    "base-color",
    "normal",
    "orm",
    "anisotropy",
    "finish",
    "detail-coverage",
    "curvature",
    "thickness",
    "material-id",
];
fn managed(dir: &Path) -> Result<()> {
    ensure!(
        dir.is_dir() && !dir.is_symlink(),
        "bake destination must be a directory"
    );
    if fs::read_dir(dir)?.next().is_none() {
        return Ok(());
    }
    ensure!(
        dir.join("atlas.json").is_file() && dir.join("report.json").is_file(),
        "use an empty or existing bake directory"
    );
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        let p = e.path();
        let name = e.file_name();
        let s = name.to_string_lossy();
        if s == ".cache" && e.file_type()?.is_dir() {
            for item in fs::read_dir(p)? {
                let item = item?;
                let f = item.file_name();
                ensure!(
                    item.file_type()?.is_file()
                        && blake3::Hash::from_hex(f.to_string_lossy().as_ref()).is_ok(),
                    "unexpected bake cache entry"
                );
            }
        } else {
            ensure!(
                e.file_type()?.is_file()
                    && (matches!(
                        s.as_ref(),
                        "focus.png"
                            | "appearance.png"
                            | "atlas.json"
                            | "bindings.json"
                            | "report.json"
                            | "model.glb"
                            | "model-ktx2.glb"
                    ) || MAPS
                        .iter()
                        .any(|m| s == format!("{m}.png") || s == format!("{m}.ktx2"))),
                "unexpected file in bake directory {s}"
            );
        }
    }
    Ok(())
}
pub(super) fn stage(dest: &Path) -> Result<PathBuf> {
    if dest.try_exists()? {
        managed(dest)?;
    }
    let path = dest.with_file_name(format!(".bake-{}", std::process::id()));
    ensure!(path != dest, "invalid destination");
    fs::create_dir_all(crate::parent(dest))?;
    fs::create_dir(&path)?;
    fs::create_dir(path.join(".cache"))?;
    Ok(path)
}
pub(super) fn publish(stage: &Path, dest: &Path) -> Result<()> {
    if !dest.try_exists()? {
        fs::rename(stage, dest)?;
        return Ok(());
    }
    managed(dest)?;
    let old = stage.with_extension("previous");
    ensure!(!old.try_exists()?, "backup directory exists");
    fs::rename(dest, &old)?;
    if let Err(e) = fs::rename(stage, dest) {
        fs::rename(&old, dest)?;
        return Err(e.into());
    }
    fs::remove_dir_all(old)?;
    Ok(())
}
fn encode(dir: &Path, name: &str, map: usize, levels: &[mip::Level]) -> Result<Vec<u8>> {
    let size = levels[0].size;
    let dds = format!("{name}.dds");
    mip::dds(&dir.join(&dds), levels, map)?;
    let mut cmd = Command::new("basisu");
    cmd.current_dir(dir).args([
        "-ktx2",
        "-uastc",
        "-uastc_level",
        "1",
        "-uastc_rdo_l",
        if name == "normal" { "0.8" } else { "1.5" },
    ]);
    if !matches!(name, "base-color" | "finish") {
        cmd.arg("-linear");
    }
    if name == "normal" {
        cmd.arg("-normal_map");
    }
    let file = format!("{name}.ktx2");
    let o = cmd
        .arg("-output_file")
        .arg(&file)
        .arg("-file")
        .arg(&dds)
        .output()
        .context("--ktx2 requires basisu on PATH")?;
    ensure!(
        o.status.success(),
        "basisu failed for {name}: {} {}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    fs::remove_file(dir.join(dds))?;
    let data = fs::read(dir.join(file))?;
    ensure!(
        data.len() > 80
            && data.starts_with(b"\xabKTX 20\xbb\r\n\x1a\n")
            && u32::from_le_bytes(data[40..44].try_into()?) == size.ilog2() + 1,
        "invalid KTX2 mip chain"
    );
    Ok(data)
}
pub(super) fn dilate(pixels: &mut [Pixel], size: usize, padding: usize) {
    let mut frontier = vec![];
    for (i, pixel) in pixels.iter().enumerate() {
        if pixel.id != [0; 3] {
            frontier.push(i);
        }
    }
    for _ in 0..padding {
        let mut next = vec![];
        for i in frontier {
            let x = i % size;
            let y = i / size;
            for v in y.saturating_sub(1)..=(y + 1).min(size - 1) {
                for u in x.saturating_sub(1)..=(x + 1).min(size - 1) {
                    let j = v * size + u;
                    if pixels[j].id == [0; 3] {
                        pixels[j] = pixels[i];
                        next.push(j);
                    }
                }
            }
        }
        frontier = next;
    }
}
pub(super) fn exposed(visible: &Projector, pos: glam::DVec3) -> bool {
    static DIRECTIONS: std::sync::LazyLock<Vec<glam::DVec3>> = std::sync::LazyLock::new(|| {
        let mut directions = vec![];
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    if x != 0 || y != 0 || z != 0 {
                        directions.push(glam::DVec3::new(x as f64, y as f64, z as f64).normalize());
                    }
                }
            }
        }
        directions
    });
    DIRECTIONS
        .iter()
        .any(|&d| visible.ray(pos + d * 0.001, d).is_none())
}
pub(super) fn deliver(
    ctx: &ContextData,
    jobs: &[Job],
    tiles: Vec<Tile>,
    report: &mut Value,
) -> Result<()> {
    let size = ctx.opts.size;
    let mut pixels = vec![Pixel::default(); size * size];
    let mut out = glb::Prepared::default();
    let mut bindings = preview::Bindings::default();
    let mut features = BTreeMap::<String, finish::Features>::new();
    let mut rows = vec![];
    let mut covered = 0;
    let mut overlap = 0;
    let mut rejected = 0;
    let mut exposed = 0;
    let mut open_misses = 0;
    let mut target = Mesh::default();
    for j in jobs {
        target.append(&j.original);
    }
    let visible = Projector::new(&target, "visibility")?;
    let mut overlaps = vec![];
    let mut missing = 0;
    let mut empty = 0;
    let mut reused = 0;
    let mut repairs = 0;
    let mut detail = 0;
    let mut light = 0.;
    let mut missed = 0;
    let mut charts = 0;
    let edges: Vec<_> = jobs
        .iter()
        .map(|j| seam::Edges::new(j, &mut charts))
        .collect();
    for ((j, tile), edge) in jobs.iter().zip(tiles).zip(&edges) {
        let stat = tile.stats;
        let count = tile.pixels.len();
        let surface = if ctx.opts.layout.is_some() {
            ctx.library.dominant(j, &tile.pixels)?
        } else {
            "baked"
        };
        let key = finish::Finish::new(ctx, j).append(ctx, j, surface, &mut out)?;
        features
            .entry(key.clone())
            .or_default()
            .include(&tile.pixels);
        let mut collisions = 0;
        let [low, high] = j.original.bounds();
        let radius = low.distance(high) * 0.025;
        let mut centers = Vec::<Vec3>::new();
        let mut open = 0;
        let mut first = None;
        let mut open_missed = 0;
        for mut p in tile.pixels {
            p.chart = edge.charts[p.face as usize];
            let dest = pixels
                .get_mut(p.index as usize)
                .context("out of bounds texel")?;
            if dest.id != [0; 3] {
                if Vec3::from(p.pos).distance(Vec3::from(dest.pos)) < 0.001 {
                    continue;
                }
                let point = Vec3::from(p.pos);
                if centers.iter().all(|c| c.distance(point) > radius) {
                    centers.push(point);
                    overlaps.push(json!({"objects":[j.name],"center_mm":p.pos,"radius_mm":radius,"seam":true}));
                }
                collisions += 1;
                continue;
            }
            if p.rejected != 0 {
                let pos = Vec3::from(p.pos).as_dvec3();
                if self::exposed(&visible, pos) {
                    open += 1;
                    open_missed += p.missed as usize;
                    first.get_or_insert(p.pos);
                }
            }
            *dest = p;
            covered += 1;
        }
        overlap += collisions;
        rejected += stat.rejected;
        exposed += open;
        open_misses += open_missed;
        missed += stat.missed;
        missing += stat.uncovered_faces + stat.zero_area;
        empty += usize::from(count == 0);
        reused += usize::from(tile.reused);
        repairs += stat.repaired;
        detail += stat.details;
        light += stat.light_error * count as f64;
        let mut row = serde_json::to_value(&stat)?;
        row.as_object_mut().unwrap().remove("field_key");
        row["object"] = json!(j.name);
        row["pixels"] = json!(count);
        row["exposed_rejections"] = json!(open);
        row["exposed_misses"] = json!(open_missed);
        row["overlaps"] = json!(collisions);
        row["cached"] = json!(tile.reused);
        row["bound"] = json!(j.offsets.is_some());
        if stat.rejected > 0 || stat.missed > 0 {
            row["repair"] = json!({"objects":[j.name],"center_mm":first.or(stat.worst_mm.map(|p|p.to_array())),"radius_mm":(stat.max_distance_mm*2.).max(1.),"cage_mm":stat.max_distance_mm*1.2+0.01,"normal_strength":0.65});
        }
        row["material"] = json!(key);
        rows.push(row);
        bindings.add(j, key, &out)?;
    }
    ensure!(covered > 0, "atlas has no coverage");
    let mut distances = vec![f32::INFINITY; size * size];
    for (j, edge) in jobs.iter().zip(&edges) {
        edge.border(j, &mut pixels, ctx.opts, &mut distances);
    }
    drop(distances);
    dilate(&mut pixels, size, ctx.opts.padding);
    report["objects"] = json!(rows);
    let review = appearance::Review::start(ctx, jobs, &edges, &mut pixels, report)?;
    let mut raw = 0;
    let mut jumps = 0;
    let mut before = 0;
    let mut unsampled = 0;
    let mut midpoint = 0;
    let mut flagged = 0;
    let mut pairs = 0;
    for ((j, edge), row) in jobs.iter().zip(&edges).zip(&mut rows) {
        let metrics = edge.solve(j, &mut pixels, ctx.opts, row);
        before += row["seams"]["before"]["persistent"].as_u64().unwrap();
        jumps += metrics.persistent;
        raw += metrics.raw_persistent;
        pairs += metrics.pairs;
        unsampled += metrics.unsampled;
        midpoint += metrics.midpoint_over_30;
        flagged += metrics.flagged_samples;
    }
    review.finish(ctx, jobs, &pixels, report)?;
    let levels = mip::chain(&pixels, size);
    let mut mip_stats = vec![];
    for (mip, level) in levels.iter().enumerate().take(4).skip(1) {
        let mut persistent = 0;
        let mut contaminated = 0;
        for ((j, edge), row) in jobs.iter().zip(&edges).zip(&mut rows) {
            let metric = edge.measure(j, &pixels, ctx.opts, level);
            persistent += metric.persistent;
            contaminated += metric.contaminated;
            row["seams"]["mips"][mip.to_string()] = json!(metric);
        }
        mip_stats.push(json!({"level":mip,"persistent":persistent,"foreign_samples":contaminated}));
    }
    report["mip_checks"] = json!(mip_stats);
    rows.sort_by_key(|v| {
        std::cmp::Reverse(
            v["exposed_rejections"].as_u64().unwrap()
                + v["uncovered_faces"].as_u64().unwrap()
                + v["seams"]["after"]["persistent"].as_u64().unwrap(),
        )
    });
    report["objects"] = json!(rows);
    report["overlap_rules"] = json!(overlaps);
    let maps = finish::bind(&mut out, &features, report);
    bindings.save(ctx.stage, &maps, &out)?;
    for (i, name) in MAPS.iter().enumerate() {
        if i < 5 && !maps.contains(&i) {
            continue;
        }
        let data = if i == 4 || (i == 2 && out.extensions.contains("KHR_materials_sheen")) {
            glb::Pixels::Rgba(levels[0].texels.iter().map(|t| t.rgba(i)).collect())
        } else if i < 4 {
            glb::Pixels::Rgb(levels[0].texels.iter().map(|t| t.channels[i]).collect())
        } else {
            glb::Pixels::Rgb(
                pixels
                    .iter()
                    .map(|p| match i {
                        5 => [p.detail; 3],
                        6 => [p.curvature; 3],
                        7 => [p.thickness; 3],
                        _ => p.id,
                    })
                    .collect(),
            )
        };
        let t = glb::Texture {
            pixels: data,
            srgb: i == 0 || i == 4,
            size,
            digest: Default::default(),
        };
        fs::write(ctx.stage.join(format!("{name}.png")), t.png()?)?;
        if maps.contains(&i) {
            out.textures.push(t);
        }
    }
    let bytes = if ctx.opts.output.is_some() {
        let path = ctx.stage.join("model.glb");
        glb::write_glb(&out.meshes, &path, &out)?;
        Some(fs::metadata(path)?.len())
    } else {
        None
    };
    let mut compressed = None;
    if ctx.opts.ktx2 {
        for map in maps {
            let name = MAPS[map];
            out.ktx2.push(encode(ctx.stage, name, map, &levels)?);
        }
        out.extensions.insert("KHR_texture_basisu");
        let ktx = ctx.stage.join("model-ktx2.glb");
        glb::write_glb(&out.meshes, &ktx, &out)?;
        compressed = Some(fs::metadata(ktx)?.len());
    }
    report["accepted"] =
        json!(overlap == 0 && missing == 0 && rejected == 0 && unsampled == 0 && jumps == 0);
    report["summary"] = json!({"covered":covered,"coverage":covered as f64/(size*size) as f64,"overlaps":overlap,"missed":missed,"rejected":rejected,"visibility_directions":26,"exposed_rejections":exposed,"exposed_misses":open_misses,"repaired":repairs,"uncovered_faces":missing,"empty_objects":empty,"charts":charts,"seam_pairs":pairs,"threshold_deg":ctx.opts.max_normal_error_deg,"persistent_before":before,"persistent_seams":jumps,"raw_persistent":raw,"flagged_samples":flagged,"midpoint_over_30":midpoint,"unsampled_seams":unsampled,"light_error":light/covered as f64,"detail_pixels":detail,"reused":reused,"objects":jobs.len(),"bytes":bytes,"ktx2_bytes":compressed});
    Ok(())
}
