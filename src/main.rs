mod agent;
mod appearance;
mod assembly;
mod bake;
mod binding;
mod cache;
mod clearance;
mod collider;
mod construct;
mod contact;
mod contours;
mod coverage;
mod covering;
mod crossings;
mod curves;
mod daemon;
mod dependencies;
mod diagnostics;
mod distributed;
mod docs;
mod features;
mod field;
mod fit;
mod glb;
mod goals;
mod gpu_material;
mod groom;
mod join;
mod layers;
mod material;
mod mesh;
mod migrations;
mod normals;
mod output;
mod parametric;
mod pbr;
mod probe;
mod project;
mod proxy;
mod quality;
mod reference;
mod reference_camera;
mod reference_errors;
mod reference_image;
mod reference_raster;
mod regions;
mod regression;
mod relations;
mod relief;
mod remap;
mod retopo;
mod review;
mod rig;
mod route;
mod scene;
mod sculpt;
mod section;
mod selection;
mod session;
mod settle;
mod shape;
mod shell;
mod solve;
mod stitch;
mod studio;
mod subdivision;
mod surface;
mod swatch;
#[cfg(test)]
mod tests;
mod uv;
mod verify;
mod viewer;
mod wear;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use glam::Vec3;
use mesh::{Frame, View, parse_vec};
use scene::{Edit, Objects};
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
    #[arg(
        long,
        global = true,
        help = "Require this exact input revision for a model edit or query"
    )]
    if_revision: Option<String>,
    #[command(subcommand)]
    command: Command,
    #[arg(
        long,
        global = true,
        help = "Run locally without a persistent renderer"
    )]
    no_daemon: bool,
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
#[derive(Args, Default)]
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
            frame.center.is_finite() && frame.span.is_finite() && frame.span > 0.,
            "camera center must be finite and span must be positive"
        );
        Ok(frame)
    }
}
#[derive(Args)]
struct SelectionPair {
    #[arg(long, value_delimiter = ',', required = true)]
    objects: Vec<String>,
    #[arg(long, value_delimiter = ',', required = true)]
    against: Vec<String>,
    #[arg(long, default_value_t = 10)]
    limit: usize,
}
#[derive(Subcommand)]
enum Command {
    #[command(about = "Run project requirements, geometry checks and a verification plan")]
    Verify {
        file: PathBuf,
        #[arg(long)]
        suite: Option<PathBuf>,
        #[arg(
            long,
            help = "Include full per-object measurements and render evidence"
        )]
        details: bool,
    },
    #[command(about = "Resolve or explicitly reproject a reusable surface selection")]
    Query { file: PathBuf, spec: PathBuf },
    #[command(about = "Discover operations by goal or return an edit or measurement schema")]
    Describe {
        edit: Option<String>,
        #[arg(
            long,
            conflicts_with = "edit",
            help = "Restrict the goal schema to one metric"
        )]
        metric: Option<String>,
    },
    #[command(about = "Embedded agent topic index or JSON reference")]
    Docs { topic: Option<String> },
    #[command(about = "Upgrade an older project into a new project directory")]
    Migrate { input: PathBuf, output: PathBuf },
    #[command(about = "Rebuild triangle topology as an editable project variant")]
    Retopo(retopo::Options),
    #[command(about = "Inspect or rebuild constrained patches on an editable game mesh")]
    Cleanup(retopo::cleanup::Options),
    #[command(about = "Unwrap an editable target and bake a source project onto it")]
    Bake(bake::Options),
    #[command(about = "Repair projection and seam errors under a fixed triangle budget")]
    BakeRepair(bake::Repair),
    #[command(about = "Classify small details and move eligible geometry into a bake plan")]
    Details(bake::details::Options),
    #[command(
        about = "Restore detail, subdivide a local patch or refresh surface transfer on an editable target"
    )]
    Refine(retopo::Refine),
    #[command(about = "Measure interpolation error and distortion across test bends")]
    Poses(retopo::poses::Options),
    #[command(about = "Bind a native skeleton, inspect weights or measure deformed geometry")]
    Rig(rig::Options),
    #[command(about = "Open a local interactive 3D viewer or inspect a live session")]
    #[command(name = "view")]
    Viewer(viewer::Options),
    #[command(about = "Manage the automatically started local rendering process")]
    Daemon {
        #[arg(value_enum)]
        action: daemon::Action,
    },
    #[command(about = "Pin a persistent surface region from a world-space point in millimeters")]
    Region {
        file: PathBuf,
        output: PathBuf,
        #[arg(long)]
        object: String,
        #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
        at: Vec3,
        #[arg(long)]
        radius: f32,
    },
    #[command(about = "Run a reproducible appearance suite and compare it to an earlier report")]
    Review {
        file: PathBuf,
        #[arg(long)]
        suite: PathBuf,
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, value_enum)]
        shadow_mode: Option<pbr::ShadowMode>,
        #[arg(long)]
        fail_on_regression: bool,
    },
    #[command(about = "Rank surface pinches, sharp bends, panel strain, gaps and crossings")]
    Diagnose {
        file: PathBuf,
        #[command(flatten)]
        options: diagnostics::Options,
        #[arg(
            long,
            help = "Inspect lighting, material response and subpixel variation"
        )]
        appearance: bool,
        #[arg(long, requires = "appearance")]
        view: Option<String>,
        #[arg(long, requires = "appearance", value_delimiter = ',')]
        only: Vec<String>,
        #[command(flatten)]
        camera: Camera,
        #[command(flatten)]
        optics: pbr::Options,
        #[arg(
            long,
            requires = "appearance",
            help = "Save isolated channels in an empty directory"
        )]
        passes: Option<PathBuf>,
        #[arg(
            long,
            requires = "appearance",
            value_delimiter = ',',
            value_name = "X,Y"
        )]
        probe: Option<Vec<usize>>,
    },
    #[command(about = "Preview a guide groom and measure settling without editing the project")]
    Groom {
        file: PathBuf,
        spec: PathBuf,
        #[arg(long)]
        positions: bool,
        #[arg(long)]
        detail: Option<groom::Detail>,
    },
    #[command(about = "Preview sewn panels and measure fit without editing the project")]
    Tailor {
        file: PathBuf,
        spec: PathBuf,
        #[arg(long)]
        positions: bool,
    },
    #[command(about = "Sample axial rings from closed cross sections as a simulation spec")]
    Proxy {
        file: PathBuf,
        #[command(flatten)]
        rings: proxy::Rings,
    },
    #[command(about = "Bake and evaluate a scaled surface recipe")]
    Material {
        recipe: PathBuf,
        output: PathBuf,
        #[arg(long)]
        maps: Option<PathBuf>,
    },
    #[command(about = "Simulate a physical proxy from JSON without loading a project")]
    Simulate {
        spec: PathBuf,
        #[arg(long, help = "Include final node positions in mm")]
        positions: bool,
    },
    #[command(about = "Measure visible curves and surface relief against image guides")]
    Features {
        file: PathBuf,
        #[command(flatten)]
        view: reference::Registration,
        tracks: PathBuf,
        #[arg(long)]
        samples: bool,
        #[arg(long)]
        baseline: Option<PathBuf>,
    },
    #[command(about = "Measure layer separation in a calibrated view")]
    Layers {
        file: PathBuf,
        #[command(flatten)]
        view: reference::Registration,
        #[arg(long,value_parser=reference::rect)]
        region: Option<[usize; 4]>,
        #[arg(
            long,
            help = "Measure from the farthest source surface to the nearest target surface"
        )]
        far: bool,
        #[command(flatten)]
        pair: SelectionPair,
        #[arg(long, default_value_t = 0.)]
        gap: f32,
    },
    #[command(about = "Locate transverse triangle crossings between two object selections")]
    Crossings {
        file: PathBuf,
        #[command(flatten)]
        pair: SelectionPair,
    },
    #[command(about = "Register, calibrate and annotate image references")]
    Reference {
        #[command(subcommand)]
        action: reference::Action,
    },
    #[command(about = "Measure a model against a registered image")]
    Compare {
        file: PathBuf,
        #[command(flatten)]
        options: reference::Compare,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    #[command(about = "Build a new scene from one or more ordered recipe arrays")]
    Compose {
        file: PathBuf,
        #[arg(required=true,num_args=1..,help="Recipe paths, inline JSON arrays, or - for stdin")]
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
    #[command(about = "Audit material coverage, surface mapping and texel density")]
    MaterialAudit {
        file: PathBuf,
        #[arg(long)]
        layout: PathBuf,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[command(flatten)]
        options: glb::AuditOptions,
    },
    #[command(about = "Check boundaries, winding and degenerate faces per mesh")]
    Audit {
        file: PathBuf,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    #[command(about = "Measure clearance, touch, compression and permitted overlaps")]
    Contacts {
        file: PathBuf,
        #[arg(long)]
        suite: PathBuf,
        #[arg(long)]
        fail_on_violation: bool,
    },
    #[command(about = "Verify surface coverage and exposed areas across tracked views")]
    Coverage {
        file: PathBuf,
        #[arg(long)]
        suite: PathBuf,
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[arg(long)]
        fail_on_regression: bool,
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
    #[command(
        about = "Measure ordered plane contours, material intervals and visible heights in mm"
    )]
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
    #[command(about = "Apply one or more JSON edit arrays as a single transaction")]
    Apply {
        file: PathBuf,
        #[arg(required=true,num_args=1..,help="Recipe paths, inline JSON arrays, or - for stdin")]
        recipes: Vec<PathBuf>,
        #[arg(long, help = "Keep each recipe as one named undo step")]
        grouped: bool,
        #[arg(
            long,
            help = "Evaluate and optionally preview without saving the project"
        )]
        dry_run: bool,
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
        #[arg(
            long,
            default_value = "sheet",
            help = "Standard view or named lighting camera"
        )]
        view: String,
        #[command(flatten)]
        optics: pbr::Options,
        #[arg(long, value_enum, default_value = "beauty")]
        channel: pbr::Channel,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[command(flatten)]
        camera: Camera,
    },
    #[command(about = "Write static GLB meshes with normals and vertex colors")]
    Export {
        file: PathBuf,
        #[arg(
            long,
            help = "Regenerate all procedural grooms at this detail for export only"
        )]
        groom_detail: Option<groom::Detail>,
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

fn save(p: &impl serde::Serialize, path: &Path) -> Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(p)?)
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&tmp)?;
    let result = f
        .write_all(data)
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
fn main() {
    if let Err(e) = run() {
        agent::failure(&e);
        std::process::exit(1)
    }
}
fn run() -> Result<()> {
    use Command::*;
    let cli = Cli::parse();
    ensure!(
        cli.if_revision.is_none()
            || matches!(
                cli.command,
                Command::Apply { .. }
                    | Command::Undo { .. }
                    | Command::Redo { .. }
                    | Command::Inspect { .. }
                    | Command::Query { .. }
                    | Command::Verify { .. }
                    | Command::Rig(_)
                    | Command::Fork { .. }
            ),
        "--if-revision is for existing project transactions, inspect or fork"
    );
    if matches!(
        &cli.command,
        Daemon { .. }
            | Review { .. }
            | Region { .. }
            | Render { .. }
            | Diagnose {
                appearance: true,
                ..
            }
    ) {
        let result = if matches!(&cli.command, Region { .. }) {
            session::Session::default().execute(&cli, false)?
        } else {
            daemon::run(&cli)?
        };
        if !result.is_null() {
            println!("{result}");
        }
        if matches!(
            cli.command,
            Review {
                fail_on_regression: true,
                ..
            }
        ) && result["passed"] == false
        {
            std::process::exit(2);
        }
        return Ok(());
    }
    let file = match &cli.command {
        Verify {
            file,
            suite,
            details,
        } => {
            ensure!(cli.preview.is_none(), "verify returns JSON only");
            let mut out = verify::run(
                file,
                suite.as_deref(),
                cli.if_revision.as_deref(),
                cli.no_cache,
            )?;
            if !details {
                verify::compact(&mut out);
            }
            println!("{out}");
            if out["passed"] != true {
                std::process::exit(2);
            }
            return Ok(());
        }
        Docs { topic } => {
            println!("{}", docs::read(topic.as_deref())?);
            return Ok(());
        }
        Describe { edit, metric } => {
            let schema = match metric {
                Some(name) => agent::describe_metric(name)?,
                None => agent::describe(edit.as_deref())?,
            };
            println!("{schema}");
            return Ok(());
        }
        Migrate { input, output } => {
            ensure!(cli.preview.is_none(), "use render on the migrated project");
            migrations::migrate(input, output)?;
            println!(
                "{}",
                json!({"file":output, "version":scene::Project::VERSION})
            );
            return Ok(());
        }
        Rig(opts) => {
            ensure!(cli.preview.is_none(), "use view for rig inspection");
            return opts.run(cli.no_cache, cli.if_revision.as_deref());
        }
        Poses(opts) => {
            ensure!(cli.preview.is_none(), "use render on a pose snapshot");
            return opts.run(cli.no_cache);
        }
        Cleanup(opts) => return opts.run(cli.no_cache),
        Refine(opts) => {
            ensure!(cli.preview.is_none(), "use render on the new project");
            return opts.run(cli.no_cache);
        }
        BakeRepair(opts) => {
            ensure!(cli.preview.is_none(), "open the baked target with view");
            return opts.run(cli.no_cache);
        }
        Bake(opts) => {
            ensure!(cli.preview.is_none(), "open the baked target with view");
            return opts.run(cli.no_cache);
        }
        Details(opts) => {
            ensure!(cli.preview.is_none(), "render the new target separately");
            return opts.run(cli.no_cache);
        }
        Retopo(opts) => {
            ensure!(cli.preview.is_none(), "use render on the new project");
            return opts.run(cli.no_cache);
        }
        Viewer(opts) => return opts.run(cli.no_cache),
        Daemon { .. } | Region { .. } | Review { .. } | Render { .. } => unreachable!(),
        Material {
            recipe,
            output,
            maps,
        } => {
            extension(output, "png")?;
            println!("{}", material::preview(recipe, output, maps.as_deref())?);
            return Ok(());
        }
        Simulate { spec, positions } => {
            let input: settle::Settle = agent::read(spec)?;
            println!("{}", input.simulate(*positions)?);
            return Ok(());
        }
        Reference { action } => {
            println!("{}", action.run()?);
            return Ok(());
        }
        Query { file, .. }
        | Diagnose { file, .. }
        | Groom { file, .. }
        | Tailor { file, .. }
        | Proxy { file, .. }
        | Coverage { file, .. }
        | Contacts { file, .. }
        | Layers { file, .. }
        | Crossings { file, .. }
        | Features { file, .. }
        | Compare { file, .. }
        | Compose { file, .. }
        | New { file, .. }
        | Fork { file, .. }
        | MaterialAudit { file, .. }
        | Audit { file, .. }
        | Project { file, .. }
        | Inspect { file }
        | Pick { file, .. }
        | Section { file, .. }
        | Measure { file, .. }
        | Apply { file, .. }
        | Undo { file, .. }
        | Redo { file, .. }
        | Export { file, .. } => file.clone(),
    };
    extension(&file, "qw")?;
    let dir = parent(&file);
    let writing = matches!(
        &cli.command,
        Undo { .. } | Redo { .. } | Apply { dry_run: false, .. }
    );
    let _guard = writing.then(|| project::lock(&file)).transpose()?;
    let mut input_revision = None;
    let mut project = if matches!(cli.command, Compose { .. }) {
        ensure!(!file.try_exists()?, "project already exists");
        scene::Project {
            version: scene::Project::VERSION,
            source: None,
            primitive: None,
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
            version: scene::Project::VERSION,
            source,
            primitive,
            cursor: 0,
            history: vec![],
        }
    } else {
        let bytes = project::bytes(&file)?;
        let p = scene::Project::read(&bytes)?;
        input_revision = Some(project::revision(&bytes, &p, &file)?);
        p
    };
    if let Some(expected) = &cli.if_revision {
        agent::require_revision(expected, input_revision.as_deref())?;
    }
    let initial_cursor = project.cursor;
    let mut plan = output::Plan::default();
    plan.inputs.push(file.clone());
    plan.inputs.push(project::manifest(&file));
    plan.inputs
        .extend(project.source.as_ref().map(|p| dir.join(p)));
    if let Some(p) = &cli.preview {
        extension(p, "png")?;
        plan.outputs.push(p.clone());
    }
    match &cli.command {
        Export { output, layout, .. } => {
            extension(output, "glb")?;
            plan.outputs.push(output.clone());
            if cli.preview.is_some()
                && let Some(path) = layout
            {
                plan.inputs.extend(glb::layout_inputs(path)?);
            }
        }
        Compare { options, .. } => options.preflight(&mut plan)?,
        Features {
            view,
            tracks,
            baseline,
            ..
        } if cli.preview.is_some() => {
            view.protect(&mut plan)?;
            plan.inputs.push(tracks.clone());
            plan.inputs.extend(baseline.clone());
        }
        Layers { view, .. } if cli.preview.is_some() => view.protect(&mut plan)?,
        Apply { recipes, .. } | Compose { recipes, .. } => plan.inputs.extend(
            recipes
                .iter()
                .filter(|p| !agent::literal(p) && p.as_path() != Path::new("-"))
                .cloned(),
        ),
        MaterialAudit { layout, .. } if cli.preview.is_some() => {
            plan.inputs.extend(glb::layout_inputs(layout)?)
        }
        Contacts { suite, .. } => {
            ensure!(cli.preview.is_none(), "contacts emits JSON only");
            plan.inputs.push(suite.clone());
        }
        Coverage {
            suite, baseline, ..
        } => {
            ensure!(cli.preview.is_none(), "coverage emits JSON only");
            plan.inputs.push(suite.clone());
            plan.inputs.extend(baseline.clone());
        }
        Query { spec: points, .. } | Project { points, .. }
            if !agent::literal(points) && points != Path::new("-") =>
        {
            plan.inputs.push(points.clone())
        }
        Fork { output, .. } => plan.outputs.push(output.clone()),
        _ => (),
    }
    plan.check()?;
    let dry_from = matches!(&cli.command, Apply { dry_run: true, .. }).then_some(project.cursor);
    let write = match &cli.command {
        New { .. } => true,
        Compose {
            recipes, grouped, ..
        }
        | Apply {
            recipes, grouped, ..
        } => {
            ensure!(
                recipes
                    .iter()
                    .filter(|p| p.as_path() == Path::new("-"))
                    .count()
                    <= 1,
                "stdin may be read only once"
            );
            for recipe in recipes {
                let edits: Vec<Edit> = agent::read(recipe)?;
                ensure!(!edits.is_empty(), "empty recipe");
                if *grouped {
                    let name = if agent::literal(recipe) {
                        "inline".to_owned()
                    } else {
                        recipe
                            .file_stem()
                            .context("missing recipe name")?
                            .to_string_lossy()
                            .into_owned()
                    };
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
    let new = matches!(cli.command, New { .. } | Compose { .. })
        .then(|| project::New::prepare(&file))
        .transpose()?;
    let mut cache =
        (!cli.no_cache).then(|| cache::Cache::new(new.as_ref().map_or(&file, |n| &n.stage)));
    if let Export {
        groom_detail: Some(detail),
        ..
    } = &cli.command
    {
        let mut found = false;
        for edit in &mut project.history[..project.cursor] {
            let steps = match edit {
                Edit::Group { edits, .. } => edits.as_mut_slice(),
                e => std::slice::from_mut(e),
            };
            for step in steps {
                if let Edit::Groom(g) = step {
                    g.detail = *detail;
                    found = true;
                }
            }
        }
        ensure!(found, "no active procedural groom to export");
    }
    let record = (write && project.cursor > initial_cursor && !matches!(cli.command, Redo { .. }))
        .then_some(initial_cursor);
    let (mut parts, stats) = project.build(dir, cache.as_mut(), record, dry_from.is_none())?;
    let gaps = clearance::evaluate(&project, &mut parts)?;
    let dependencies = dependencies::resolve(&project, &mut parts)?;
    if let Contacts {
        suite,
        fail_on_violation,
        ..
    } = &cli.command
    {
        let rules: relations::Relations = agent::read(suite)?;
        let result = rules.evaluate(&parts)?;
        println!("{result}");
        if *fail_on_violation && result["passed"] == false {
            std::process::exit(2);
        }
        return Ok(());
    }
    if let Coverage {
        suite,
        baseline,
        fail_on_regression,
        ..
    } = &cli.command
    {
        let result = coverage::run(&parts, suite, baseline.as_deref())?;
        println!("{result}");
        if *fail_on_regression && result["passed"] == false {
            std::process::exit(2);
        }
        return Ok(());
    }
    if let Groom {
        spec,
        positions,
        detail,
        ..
    } = &cli.command
    {
        let mut input: groom::Groom = agent::read(spec)?;
        if let Some(d) = detail {
            input.detail = *d;
        }
        println!("{}", input.preview(&parts, *positions)?);
        return Ok(());
    }
    if let Tailor {
        spec, positions, ..
    } = &cli.command
    {
        let input: settle::pattern::Pattern = agent::read(spec)?;
        println!("{}", input.preview(&parts, *positions)?);
        return Ok(());
    }
    if let Proxy { rings, .. } = &cli.command {
        println!("{}", rings.run(&parts)?);
        return Ok(());
    }
    let active_goals = goals::active(&project)?;
    let evaluation = if active_goals.is_empty() {
        None
    } else {
        Some(goals::evaluate(&parts, active_goals)?)
    };
    let only = match &cli.command {
        Compare { only, .. }
        | MaterialAudit { only, .. }
        | Audit { only, .. }
        | Project { only, .. }
        | Diagnose { only, .. }
        | Export { only, .. } => only.as_slice(),
        _ => &[],
    };
    let frame = project.visible_frame(&mut parts, only)?;
    let mut report = json!({"file":file,"vertices":parts.values().map(|m|m.p.len()).sum::<usize>(),"triangles":parts.values().map(|m|m.f.len()).sum::<usize>(),"edits":project.cursor,"redo":project.history.len()-project.cursor});
    if !gaps.is_empty() {
        report["clearances"] = json!(gaps);
    }
    match &cli.command {
        Diagnose {
            options,
            camera,
            optics,
            ..
        } => {
            ensure!(
                !optics.active() && camera.span.is_none() && camera.center.is_none(),
                "render controls require --appearance"
            );
            report["diagnostics"] = options.run(&parts, &project)?;
        }
        Query { spec, .. } => {
            let q: selection::Query = agent::read(spec)?;
            report["query"] = q.run(&parts)?;
        }
        Compare { options, only, .. } => report["comparison"] = options.run(&parts, only)?,
        Features {
            view,
            tracks,
            samples,
            baseline,
            ..
        } => {
            report["features"] =
                features::features(&parts, view, tracks, *samples, baseline.as_deref())?
        }
        Layers {
            view,
            region,
            far,
            pair,
            gap,
            ..
        } => {
            let (camera, rect, _, _) = view.calibrated(*region)?;
            report["layers"] = layers::layers(
                &parts,
                &camera,
                rect,
                (&pair.objects, &pair.against),
                *far,
                *gap,
                pair.limit,
            )?;
        }
        Crossings { pair, .. } => {
            report["crossings"] =
                crossings::crossings(&parts, &pair.objects, &pair.against, pair.limit)?
        }
        MaterialAudit {
            layout, options, ..
        } => {
            let result = glb::audit(&parts, &project, layout, options)?;
            let fail = options.fail_on_issues && result["passed"] == false;
            report["materials"] = result;
            if fail {
                println!("{report}");
                std::process::exit(2);
            }
        }
        Audit { .. } => report["audit"] = probe::audit(&parts),
        Project { points, along, .. } => {
            let input: Vec<Vec3> = agent::read(points)?;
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
            let heights = section.sample(m, *start, *end, *samples)?;
            report["section"] = contours::report(section, m, &heights)?;
            report["section_mm"] = json!(heights);
        }
        Inspect { .. } => {
            for (i, edit) in project.history.iter().enumerate() {
                if let Edit::Group { name, edits } = edit {
                    report["groups"][(i + 1).to_string()] =
                        json!({"name":name,"steps":edits.len(),"active":i<project.cursor});
                }
            }
            report["dependencies"] = dependencies;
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
            let fork = project::New::prepare(output)?;
            if let Some(cache) = &cache {
                let _ = cache.fork(&fork.stage);
            }
            fork.finish(&project)?;
            report["fork"] = json!(output);
        }
        Export { output, layout, .. } => {
            if let Some(config) = layout {
                let info = glb::arranged_export(&parts, &project, config, output)?;
                report
                    .as_object_mut()
                    .unwrap()
                    .extend(info.as_object().unwrap().clone());
            } else {
                glb::export(&parts, output)?;
            }
            report["export"] = json!(output);
        }
        _ => (),
    }
    if let Some(path) = cli.preview {
        pbr::preview(&parts, &project, frame, &file, &path)?;
        report["preview"] = json!(path);
    }
    if let Some(score) = evaluation {
        report["requirements"] = score.report;
        if !score.valid && write && dry_from.is_none() {
            agent::reject(&report["requirements"])?;
        }
    }
    if let Some(base) = &input_revision {
        report["revision"] = json!(base);
    }
    if record.is_some() {
        report["deformations"] = json!(stats);
        report["unmet"] = agent::unmet(&report["deformations"]);
    }
    if write {
        if let Some(base) = &input_revision {
            let current = project::revision(&project::bytes(&file)?, &project, &file)?;
            agent::require_revision(base, Some(&current))?;
            report["input_revision"] = json!(base);
        }
        let candidate = project::revision(&serde_json::to_vec(&project)?, &project, &file)?;
        report[if dry_from.is_some() {
            "candidate_revision"
        } else {
            "revision"
        }] = json!(candidate);
    }
    if dry_from.is_some() {
        report["dry_run"] = json!(true);
    } else if let Some(new) = new {
        new.finish(&project)?;
    } else if write {
        project::update(&project, &file)?;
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
