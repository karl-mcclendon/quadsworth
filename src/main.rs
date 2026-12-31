mod cache;
mod clearance;
mod fit;
mod glb;
mod join;
mod mesh;
mod probe;
mod render;
mod scene;
mod sculpt;
mod section;
mod solve;
mod surface;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use glam::Vec3;
use mesh::{Frame, Mesh, View, parse_vec};
use scene::{Edit, Objects, framing};
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    version,
    about = "Model and inspect 3D meshes with replayable edits in millimeters"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    #[arg(long, global = true, value_name = "SHEET.PNG")]
    preview: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Replay from source without reading or writing checkpoints"
    )]
    no_cache: bool,
    #[arg(
        long,
        global = true,
        help = "Include checkpoint and replay statistics in JSON"
    )]
    cache_info: bool,
}
#[derive(Args)]
struct Camera {
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
    center: Option<Vec3>,
    #[arg(long)]
    span: Option<f32>,
}
impl Camera {
    fn frame(&self, base: Frame) -> Result<Frame> {
        let frame = Frame {
            center: self.center.unwrap_or(base.center),
            span: self.span.unwrap_or(base.span),
        };
        ensure!(
            frame.span.is_finite() && frame.span > 0.,
            "span must be positive"
        );
        Ok(frame)
    }
}
#[derive(Subcommand)]
enum Command {
    #[command(about = "Build a new scene from one or more ordered recipe arrays")]
    Compose {
        file: PathBuf,
        #[arg(required=true,num_args=1..)]
        recipes: Vec<PathBuf>,
        #[arg(long, help = "Keep each recipe as one named undo step")]
        grouped: bool,
    },
    #[command(about = "Start from a sphere or a static GLB")]
    New {
        file: PathBuf,
        #[arg(long,conflicts_with_all=["segments","radius"])]
        from: Option<PathBuf>,
        #[arg(long, default_value_t = 128)]
        segments: u32,
        #[arg(long, default_value_t = 50.)]
        radius: f32,
    },
    #[command(about = "Save an independent project with the same history and linked source")]
    Fork { file: PathBuf, output: PathBuf },
    #[command(about = "Fuse intersecting closed solids into one smooth mesh")]
    Join {
        file: PathBuf,
        #[command(flatten)]
        join: join::Join,
        #[arg(long)]
        dry_run: bool,
    },
    #[command(about = "Maintain a named directional gap after subsequent edits")]
    Clearance {
        file: PathBuf,
        #[command(flatten)]
        rule: clearance::Clearance,
        #[arg(long)]
        dry_run: bool,
    },
    #[command(about = "Remove a named clearance rule and its displacement")]
    Release { file: PathBuf, name: String },
    #[command(about = "Check boundaries, winding and degenerate faces per mesh")]
    Audit {
        file: PathBuf,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    #[command(about = "Project world-space points onto the outermost surface in a direction")]
    Project {
        file: PathBuf,
        #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
        along: Vec3,
        #[arg(long, help = "JSON array of [x,y,z] points or - for stdin")]
        points: PathBuf,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    #[command(about = "Report object names, bounds, landmarks, camera and history")]
    Inspect { file: PathBuf },
    #[command(about = "Replay at a different initial sphere resolution")]
    Density { file: PathBuf, segments: u32 },
    #[command(about = "Measure landmarks, xyz:X,Y,Z or VIEW:X,Y points")]
    Pick {
        file: PathBuf,
        #[arg(required=true,num_args=1..)]
        at: Vec<String>,
        #[arg(long)]
        object: Option<String>,
        #[command(flatten)]
        camera: Camera,
    },
    #[command(about = "Attach a landmark to a surface vertex")]
    Mark {
        file: PathBuf,
        name: String,
        at: String,
        #[arg(long)]
        object: Option<String>,
    },
    #[command(about = "Measure a vector and distance between two anchor vertices")]
    Measure {
        file: PathBuf,
        from: String,
        to: String,
        #[arg(long)]
        object: Option<String>,
        #[arg(long)]
        to_object: Option<String>,
    },
    #[command(about = "Sample a visible cross-section as distance and height pairs in mm")]
    Section {
        file: PathBuf,
        #[command(flatten)]
        section: section::Section,
        #[arg(long, allow_hyphen_values = true)]
        start: f32,
        #[arg(long, allow_hyphen_values = true)]
        end: f32,
        #[arg(long, default_value_t = 33)]
        samples: usize,
    },
    #[command(about = "Fit a measured section to a target height curve")]
    Profile {
        file: PathBuf,
        #[command(flatten)]
        profile: section::Profile,
        #[arg(
            long,
            help = "Evaluate and optionally preview without saving the project"
        )]
        dry_run: bool,
    },
    #[command(about = "Solve absolute coordinates and relative spacing together")]
    Solve {
        file: PathBuf,
        #[command(flatten)]
        solve: solve::Solve,
        #[arg(
            long,
            help = "Evaluate and optionally preview without saving the project"
        )]
        dry_run: bool,
    },
    #[command(about = "Finish a surface with smoothing, relief, masks or color")]
    Stroke {
        file: PathBuf,
        #[command(flatten)]
        stroke: sculpt::Stroke,
    },
    #[command(about = "Add a named spherical primitive")]
    Sphere {
        file: PathBuf,
        name: String,
        #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
        center: Vec3,
        #[arg(long)]
        radius: f32,
        #[arg(long, default_value_t = 128)]
        segments: u32,
    },
    #[command(about = "Apply one or more JSON edit arrays as a single transaction")]
    Apply {
        file: PathBuf,
        #[arg(required=true,num_args=1..)]
        recipes: Vec<PathBuf>,
        #[arg(long, help = "Keep each recipe as one named undo step")]
        grouped: bool,
        #[arg(
            long,
            help = "Evaluate and optionally preview without saving the project"
        )]
        dry_run: bool,
    },
    #[command(about = "Remove the mask from one object")]
    Clear {
        file: PathBuf,
        #[arg(long)]
        object: Option<String>,
    },
    #[command(about = "Rewind the edit history")]
    Undo {
        file: PathBuf,
        #[arg(default_value_t = 1)]
        steps: usize,
    },
    #[command(about = "Restore edits")]
    Redo {
        file: PathBuf,
        #[arg(default_value_t = 1)]
        steps: usize,
    },
    #[command(about = "Render the scene or named objects to PNG")]
    Render {
        file: PathBuf,
        output: PathBuf,
        #[arg(long, value_enum, default_value = "sheet")]
        view: View,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[command(flatten)]
        camera: Camera,
        #[arg(long,default_value="-0.55,0.74,0.5",value_parser=parse_vec,allow_hyphen_values=true)]
        light: Vec3,
        #[arg(long)]
        clay: bool,
    },
    #[command(about = "Write static GLB meshes with normals and vertex colors")]
    Export {
        file: PathBuf,
        output: PathBuf,
        #[arg(
            long,
            help = "Group objects and assign PBR materials from a JSON layout"
        )]
        layout: Option<PathBuf>,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
}

fn save(p: &scene::Project, path: &Path) -> Result<()> {
    let data = serde_json::to_vec_pretty(p)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&tmp)?;
    let result = f
        .write_all(&data)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    Ok(result?)
}
fn extension(path: &Path, ext: &str) -> Result<()> {
    ensure!(
        path.extension().is_some_and(|x| x == ext),
        "expected .{ext} for {}",
        path.display()
    );
    Ok(())
}
fn based(path: &Path, dir: &Path) -> Result<PathBuf> {
    let p = path
        .canonicalize()
        .with_context(|| path.display().to_string())?;
    Ok(p.strip_prefix(dir.canonicalize()?).unwrap_or(&p).to_owned())
}
fn parent(file: &Path) -> &Path {
    file.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn merge(parts: &Objects) -> Mesh {
    let mut m = Mesh::default();
    for part in parts.values() {
        m.append(part);
    }
    m
}
fn main() -> Result<()> {
    use Command::*;
    let cli = Cli::parse();
    let file = match &cli.command {
        Compose { file, .. }
        | New { file, .. }
        | Fork { file, .. }
        | Join { file, .. }
        | Clearance { file, .. }
        | Release { file, .. }
        | Audit { file, .. }
        | Project { file, .. }
        | Inspect { file }
        | Density { file, .. }
        | Pick { file, .. }
        | Mark { file, .. }
        | Profile { file, .. }
        | Solve { file, .. }
        | Section { file, .. }
        | Measure { file, .. }
        | Stroke { file, .. }
        | Sphere { file, .. }
        | Apply { file, .. }
        | Clear { file, .. }
        | Undo { file, .. }
        | Redo { file, .. }
        | Render { file, .. }
        | Export { file, .. } => file.clone(),
    };
    extension(&file, "qw")?;
    let dir = parent(&file);
    let mut project = if matches!(cli.command, Compose { .. }) {
        ensure!(!file.try_exists()?, "project already exists");
        scene::Project {
            version: 2,
            source: None,
            primitive: None,
            marks: Default::default(),
            frame: None,
            cursor: 0,
            history: vec![],
        }
    } else if let New {
        segments,
        radius,
        from,
        ..
    } = &cli.command
    {
        ensure!(!file.try_exists()?, "project already exists");
        let source = from.as_ref().map(|p| based(p, dir)).transpose()?;
        let primitive = source.is_none().then_some(scene::Sphere {
            center: Vec3::ZERO,
            radius: *radius,
            segments: *segments,
            color: None,
        });
        scene::Project {
            version: 2,
            source,
            primitive,
            marks: Default::default(),
            frame: None,
            cursor: 0,
            history: vec![],
        }
    } else {
        let bytes = fs::read(&file).with_context(|| file.display().to_string())?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            v["version"] == 2,
            "unsupported project. Import a static GLB with new --from"
        );
        serde_json::from_value(v)?
    };
    ensure!(project.cursor <= project.history.len(), "invalid history");
    let dry_from = matches!(
        &cli.command,
        Join { dry_run: true, .. }
            | Clearance { dry_run: true, .. }
            | Solve { dry_run: true, .. }
            | Apply { dry_run: true, .. }
            | Profile { dry_run: true, .. }
    )
    .then_some(project.cursor);
    let write = match &cli.command {
        New { .. } => true,
        Sphere {
            name,
            center,
            radius,
            segments,
            ..
        } => {
            project.push(Edit::Sphere {
                name: name.clone(),
                center: *center,
                radius: *radius,
                segments: *segments,
                color: None,
            });
            true
        }
        Density { segments, .. } => {
            project.push(Edit::Density(*segments));
            true
        }
        Mark {
            name, at, object, ..
        } => {
            project.push(Edit::Mark {
                name: name.clone(),
                at: at.clone(),
                object: object.clone(),
            });
            true
        }
        Profile { profile, .. } => {
            project.push(Edit::Profile(profile.clone()));
            true
        }
        Join { join, .. } => {
            project.push(Edit::Join(join.clone()));
            true
        }
        Clearance { rule, .. } => {
            project.push(Edit::Clearance(rule.clone()));
            true
        }
        Release { name, .. } => {
            project.push(Edit::Release { name: name.clone() });
            true
        }
        Solve { solve, .. } => {
            project.push(Edit::Solve(solve.clone()));
            true
        }
        Stroke { stroke, .. } => {
            ensure!(
                stroke.amount.is_none_or(f32::is_finite),
                "amount must be finite"
            );
            project.push(Edit::Stroke(stroke.clone()));
            true
        }
        Clear { object, .. } => {
            project.push(Edit::Clear {
                object: object.clone(),
            });
            true
        }
        Compose {
            recipes, grouped, ..
        }
        | Apply {
            recipes, grouped, ..
        } => {
            for recipe in recipes {
                let batch: Vec<serde_json::Value> = serde_json::from_slice(
                    &fs::read(recipe).with_context(|| recipe.display().to_string())?,
                )?;
                ensure!(!batch.is_empty(), "empty recipe");
                let mut edits = Vec::new();
                for v in batch {
                    edits.push(if v.get("brush").is_some() {
                        Edit::Stroke(serde_json::from_value(v)?)
                    } else {
                        serde_json::from_value(v)?
                    });
                }
                if *grouped {
                    let name = recipe
                        .file_stem()
                        .context("missing recipe name")?
                        .to_string_lossy()
                        .into_owned();
                    project.push(Edit::Group { name, edits });
                } else {
                    for e in edits {
                        project.push(e);
                    }
                }
            }
            true
        }
        Undo { steps, .. } => {
            ensure!(
                *steps > 0 && *steps <= project.cursor,
                "not enough edits to undo"
            );
            project.cursor -= steps;
            true
        }
        Redo { steps, .. } => {
            ensure!(
                *steps > 0 && *steps <= project.history.len() - project.cursor,
                "not enough edits to redo"
            );
            project.cursor += steps;
            true
        }
        _ => false,
    };
    let mut cache = (!cli.no_cache).then(|| cache::Cache::new(dir));
    let (mut parts, stats) = project.build(dir, cache.as_mut(), dry_from)?;
    let gaps = clearance::evaluate(&project, &mut parts)?;
    let mut frame = project
        .camera(project.cursor)
        .unwrap_or_else(|| framing(&parts));
    if let Audit { only, .. } | Project { only, .. } | Render { only, .. } | Export { only, .. } =
        &cli.command
        && !only.is_empty()
    {
        let matches = glb::matches;
        for pattern in only {
            ensure!(
                parts.keys().any(|s| matches(s, pattern)),
                "unknown object {pattern}"
            );
        }
        parts.retain(|name, _| only.iter().any(|s| matches(name, s)));
        frame = framing(&parts);
    }
    let mut report = json!({"file":file,"vertices":parts.values().map(|m|m.p.len()).sum::<usize>(),"triangles":parts.values().map(|m|m.f.len()).sum::<usize>(),"edits":project.cursor,"redo":project.history.len()-project.cursor});
    if !gaps.is_empty() {
        report["clearances"] = json!(gaps);
    }
    match &cli.command {
        Audit { .. } => report["audit"] = probe::audit(&parts),
        Project { points, along, .. } => {
            let input: Vec<Vec3> = if points == Path::new("-") {
                serde_json::from_reader(std::io::stdin().lock())?
            } else {
                serde_json::from_slice(&fs::read(points)?)?
            };
            report["samples"] = probe::project(&parts, &input, *along)?;
        }
        Measure {
            from,
            to,
            object,
            to_object,
            ..
        } => {
            let resolve = |parts: &mut Objects, name: Option<&str>, at: &str| -> Result<Vec3> {
                let m = scene::select(parts, name)?;
                let i = m.anchors()(at)?;
                Ok(m.p[i])
            };
            let a = resolve(&mut parts, object.as_deref(), from)?;
            let b = resolve(&mut parts, to_object.as_deref().or(object.as_deref()), to)?;
            report["measurement"] =
                json!({"from_mm":a,"to_mm":b,"delta_mm":b-a,"distance_mm":a.distance(b)});
        }
        Section {
            section,
            start,
            end,
            samples,
            ..
        } => {
            let m = scene::select(&mut parts, section.object.as_deref())?;
            report["section_mm"] = json!(section.sample(m, *start, *end, *samples)?);
        }
        Inspect { .. } => {
            for (i, edit) in project.history.iter().enumerate() {
                if let Edit::Group { name, edits } = edit {
                    report["groups"][(i + 1).to_string()] =
                        json!({"name":name,"steps":edits.len(),"active":i<project.cursor});
                }
            }
            report["frame"] = json!(frame);
            for (name, m) in &parts {
                let mut info = json!({"vertices":m.p.len(),"triangles":m.f.len(),"bounds_mm":m.bounds(),"masked_vertices":m.mask.iter().filter(|&&v|v>0.).count()});
                for (label, &idx) in &m.marks {
                    let p = m.p[idx as usize];
                    info["landmarks"][label] =
                        json!({"mm":p,"front":View::Front.project(p,frame).truncate().round()});
                }
                report["objects"][name] = info;
            }
        }
        Pick {
            at, object, camera, ..
        } => {
            let camera = camera.frame(frame)?;
            let mut candidates = Vec::new();
            for (name, m) in &mut parts {
                if object.as_ref().is_none_or(|s| s == name) {
                    m.frame = Some(camera);
                    let n = m.normals();
                    candidates.push((name, m, n));
                }
            }
            ensure!(!candidates.is_empty(), "unknown object");
            for point in at {
                let (view, world) = match point.split_once(':') {
                    Some(("xyz", xyz)) => (None, Some(parse_vec(xyz)?)),
                    Some((v, _)) => {
                        let view = View::from_str(v, false).map_err(anyhow::Error::msg)?;
                        ensure!(view != View::Sheet, "select a single view");
                        (Some(view), None)
                    }
                    None => (None, None),
                };
                let mut best = None;
                for (name, m, n) in &candidates {
                    let hit = match m.resolve(point, n) {
                        Ok(h) => h,
                        Err(err) if candidates.len() == 1 => return Err(err),
                        Err(_) => continue,
                    };
                    let depth = if let Some(v) = view {
                        v.axes()[2].dot(hit.point)
                    } else if let Some(pos) = world {
                        -pos.distance_squared(hit.point)
                    } else {
                        ensure!(best.is_none(), "ambiguous landmark, select --object");
                        0.
                    };
                    if best.as_ref().is_none_or(|(prev, _, _)| depth > *prev) {
                        best = Some((depth, name, hit));
                    }
                }
                let (_, name, hit) = best.with_context(|| format!("no surface hit at {point}"))?;
                let mut info = json!(hit);
                info["object"] = json!(name);
                report["hits"][point] = info.clone();
                if at.len() == 1 {
                    report["hit"] = info;
                }
            }
        }
        Fork { output, .. } => {
            extension(output, "qw")?;
            ensure!(!output.try_exists()?, "project already exists");
            if let Some(path) = &project.source {
                project.source = Some(based(&dir.join(path), parent(output))?);
            }
            save(&project, output)?;
            if let Some(cache) = &cache
                && gaps.is_empty()
            {
                cache.fork(parent(output), &parts);
            }
            report["fork"] = json!(output);
        }
        Render {
            view,
            output,
            camera,
            light,
            clay,
            ..
        } => {
            extension(output, "png")?;
            report["frame"] = json!(camera.frame(frame)?);
            render::render(
                &merge(&parts),
                *view,
                output,
                camera.frame(frame)?,
                *light,
                *clay,
            )?;
            report["render"] = json!(output);
        }
        Export { output, layout, .. } => {
            extension(output, "glb")?;
            if let Some(src) = &project.source
                && output.exists()
            {
                ensure!(
                    dir.join(src).canonicalize()? != output.canonicalize()?,
                    "refusing to overwrite source"
                );
            }
            if let Some(config) = layout {
                ensure!(
                    !output.exists() || output.canonicalize()? != config.canonicalize()?,
                    "refusing to overwrite layout"
                );
                let (grouped, materials) = glb::arrange(&parts, config)?;
                glb::export(&grouped, output, Some(&materials))?;
                report["meshes"] = json!(grouped.len());
            } else {
                glb::export(&parts, output, None)?;
            }
            report["export"] = json!(output);
        }
        _ => (),
    }
    if let Some(path) = cli.preview {
        extension(&path, "png")?;
        render::render(
            &merge(&parts),
            View::Sheet,
            &path,
            frame,
            Vec3::new(-0.55, 0.74, 0.5),
            false,
        )?;
        report["preview"] = json!(path);
    }
    if dry_from.is_some() {
        report["dry_run"] = json!(true);
        report["deformations"] = json!(stats);
    } else if write {
        save(&project, &file)?;
    }
    if cli.cache_info {
        report["cache"] = match cache {
            Some(c) => c.report(project.cursor),
            None => {
                json!({"status":"disabled","restored":null,"replayed":project.cursor,"stored":false})
            }
        };
    }
    println!("{report}");
    Ok(())
}
