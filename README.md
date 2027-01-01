# Quadsworth

Quadsworth is a local 3D modeling tool built for AI agents. Describe a model
or share a reference image. Your agent builds the mesh, checks its dimensions
and opens the viewer for feedback. Mark a region to request a change.
Each project records a replayable history of edits.

[Explore Brick Vance in 3D](https://quadsworth.mcclendo.net/) ·
[Build](#build) · [Try the rocket](#first-model) ·
[Contributing](CONTRIBUTING.md) · [Apache-2.0](LICENSE)

![Rocket built from the example recipe](examples/rocket.png)

## Build

Use stable Rust with Cargo, rustfmt and Clippy. The CLI uses Rust 2024.
Geometry edits and GLB export run on the CPU. PNG previews use wgpu and WGSL.

```sh
./dev build --release --locked
./dev test --release --locked
export PATH="$PWD/target/release:$PATH"
```

The wrapper recognizes a project-local Rust toolchain in `.local/rust`.
Otherwise it uses Cargo on PATH. Image rendering and appearance
diagnostics require a GPU. Material swatches run on the CPU.

## First model

From the repository root, build a 24-part rocket, check its geometry
and export it with three materials.

```sh
quadsworth compose rocket.qw examples/rocket.json --grouped
quadsworth audit rocket.qw
quadsworth export rocket.qw rocket.glb --layout examples/materials.json
quadsworth render rocket.qw rocket.png --view three
```

Only the final command needs a GPU. The [recipe](examples/rocket.json)
is ready to use. To change the proportions or colors in the
[generator](examples/rocket.mjs), edit it and run
`node examples/rocket.mjs`. Compose a new project to compare the results.

## Local 3D viewer

Open a project or a self-contained triangle GLB. The viewer binds to
loopback and prints the session URL, port and process ID as JSON.
All browser assets ship in the executable. Use `--no-open` for a manual
browser launch. The server runs until Ctrl+C or `quadsworth view stop`.

```sh
quadsworth view rocket.qw --layout examples/materials.json
quadsworth view rocket.glb --no-open
quadsworth view trial.qw --compare rocket.qw
```

Each invocation starts a separate session. Use `--port N` on control
commands to choose between sessions. Keep one browser tab per session.
Use `--only 'shell*,trim'` to restrict the project parts. Comparison
shares the camera, visibility settings and material layout.

Drag to orbit, Shift-drag to pan, scroll to zoom and double-click to
focus. Home frames the model. O opens the object tree. Click a surface
to inspect or isolate its source object. M measures the straight-line
distance between two picks. Press R for **Mark Region** and drag outward
from a point on a project surface. Release to save it. Esc returns to
orbit. Open **Scene → Regions** to revisit or remove saved regions.
Bookmarks use a per-project local temporary cache.
Use `--no-cache` to disable their persistence.

The viewer starts with an 8192 × 8192 shadow map for the key light.
It watches the input models, source geometry and layout
dependencies. It keeps the last successful scene during rebuilds and
reuses unchanged material batches. Wait for `view status` to report
`ready: true` before capturing a revision. The viewer checks that the
GPU completed a frame for the latest revision. The Three.js viewer requires a
WebGPU-enabled browser. Use the native renderer for reproducible appearance
checks. Browser shading and shadows differ from native renders.

From another terminal, inspect or change the live view. Output files
must be new. The browser and control commands leave the model unchanged.

```sh
quadsworth view status
quadsworth view set '{"view":"three","mode":"clay","projection":"ortho"}'
quadsworth view selection
quadsworth view regions
quadsworth view region surface.json
quadsworth view camera studio.json
quadsworth view capture inspection.png
```

`regions` lists all saved regions and their cameras in the order shown
in Scene. Pass a new filename to export the list as JSON.
`region` exports the current surface selection with its topology,
triangle, barycentric coordinates and radius. A changed topology
invalidates the anchor. `camera` exports the orthographic framing as
the named view `inspection` in a studio lighting recipe. Use `capture`
for the actual viewport image, including perspective, on transparency.

`view set` accepts a JSON object. Use `view` for front, back, left,
right, top, bottom, three or fit. Use `mode` for studio, clay, albedo,
normals or wire. Use `projection` for ortho or perspective. Set
`camera` with `center_mm`, `direction` and `span_mm`. Pass an object name
as `select` or `isolate`, a saved region as `region`, or an array of
names as `hide`. An empty array restores visibility. Other controls
include `exposure`, `rotation` in degrees, `shadows` (0, 2048, 4096,
8192) and `compare` (0 or 1).

### Rebuilding the embedded browser dependency

Only maintainers changing the browser dependency need Node.js.

```sh
mkdir -p .local/viewer-build
cd .local/viewer-build
npm install --no-audit --no-fund --no-save --cache ./cache esbuild@0.25.12 three@0.180.0
node ../../scripts/bundle-viewer.mjs
```

## Measure against references

Register PNGs once in a shared `.qref` file. Each modeling agent can
compare an independent `.qw` revision against the same observations.
Comparison runs on the CPU. It leaves the model and calibration unchanged.

After building the rocket, try a deliberate silhouette change.

```sh
quadsworth reference add shapes.qref hero examples/rocket.png \
  --view three --center 0,3.5,7.9988 --height 123.6 --threshold 10
quadsworth compare rocket.qw shapes.qref '*' > before.json
quadsworth fork rocket.qw trial.qw
quadsworth sphere trial.qw antenna --center 0,55,0 --radius 3
quadsworth compare trial.qw shapes.qref '*' --baseline before.json
quadsworth compare trial.qw shapes.qref hero --rows 20 --runs --errors 1
```

### Reading the JSON

- `comparison` contains one view, or a map keyed by view name with
  `'*'`. A higher `silhouette_iou` means more overlap. It is the intersection
  divided by the union of foreground pixels, or null for an empty union.
  The counts separate missing and excess area. A negative
  `mismatch_delta_px` indicates fewer mismatched pixels than the baseline.
- `--baseline` takes a previous full JSON response for the same selection,
  calibration, source, mask and region. Use the same single or multi-view
  invocation. Check each view for regressions before accepting an edit.
- `errors` ranks connected differences by area. The rocket trial identifies
  the added antenna as excess. Where a patch borders both matched and
  background pixels, a sample identifies a visible object, vertex and
  position in mm. `delta_mm` estimates a correction in the image plane at
  the sampled depth. It follows a path from the model edge to the reference
  edge. Depth is unconstrained. A trim piece may hide the underlying surface.
  Test corrections on a fork. Use `--errors 0` for summary measurements.
- `--region X,Y,W,H` limits measurement to part of a registered crop.
  `--only` filters model objects. Use a matching region or foreground mask.
  `--rows N` and `--columns N` sample inclusive extents every N pixels.
  Add `--runs` to preserve separate intervals, including gaps between parts.
- For optional diagnostics use `--overlay blend.png --opacity 0.55` or
  `--heatmap difference.png` with one view. Orange shows missing geometry,
  cyan shows excess, gray shows overlap and dark gray marks exclusions.

### Camera and observations

Pixel coordinates refer to the original PNG, measured right and down
from its top left. A crop never resets those coordinates.

- Register another name for each view. Use `--crop X,Y,W,H` to isolate
  drawings on a sheet. Set `--origin U,V` to the pixel corresponding to
  `--center X,Y,Z`. Defaults are the crop midpoint and the world origin.
  Set `--scale` in mm per pixel or `--height` in mm across the crop.
  Default scale is 1. Add `--distance` in mm for perspective.
- `quadsworth reference fit shapes.qref hero pairs.json` updates the camera
  from an array of world and pixel pairs such as
  `[[[0,0,0],[100,150]],[[10,0,0],[110,150]]]`. Two pairs fit pan and
  scale at fixed orientation. Three or more noncollinear pairs also fit
  orientation. Camera center and perspective distance remain fixed.
  Use well-distributed points at different depths and check `rms_px`.
- `quadsworth reference mark shapes.qref hero tip 559,86 --object ship_nose`
  tracks an existing mesh landmark named `tip`. Use `--at` to select a
  different landmark or nearest vertex with `xyz:X,Y,Z`. The latter is
  resolved anew on each comparison. Marks report projected error separately
  from the outline score. Inspect saved observations with
  `quadsworth reference show shapes.qref hero`.
- Alpha defines the silhouette on transparent backgrounds. On flat opaque
  backgrounds, a flood fill from the border uses the median border color
  and a per-channel `--threshold` of 40 by default. Use a full-size white
  on black PNG with `--mask` for photographs or internal openings.
  Repeat `--ignore X,Y,W,H` for occlusion or incompatible poses.
- Image and mask content are checked on every comparison. Re-registering
  with `--replace` resets that view's camera and marks. Keep personal
  reference files, generated reports and previews outside public source.

## Internal features and hidden surfaces

A model can preserve its outline while an internal feature shifts or
an inner wall passes through another part. Check each case separately.

### Measure visible features

Using the rocket example, sample a guide on the upper window rim.

```sh
cat > rim.json <<'EOF'
{
  "rim": {
    "points": [[397,425],[409,378],[442,359],[475,378],[489,425]],
    "mode": "center", "objects": ["ship_rim"], "radius": 18, "spacing": 8
  }
}
EOF
quadsworth features rocket.qw shapes.qref hero rim.json > features.json
quadsworth features trial.qw shapes.qref hero rim.json \
  --baseline features.json --samples
```

Each named guide is a polyline in original image pixels. The agent
identifies corresponding features and selects a measurement for each.
The CLI searches perpendicular to the guide on a quarter-pixel grid.

| Mode | Signal |
| --- | --- |
| `center` | Center of the nearest complete visible interval of selected objects |
| `dark`, `light` | Local contrast against the two flanks |
| `edge` | Absolute luminance difference between the flanks |
| `valley`, `ridge` | Depth below or above the mean of both flanks on the same mesh |

- Set `radius` to the maximum search distance in pixels. The optional
  `objects` array accepts exact names and trailing wildcards. It is
  required for `center`. Other surfaces can still occlude the selection.
- `spacing` defaults to 3 pixels. `width` is the distance to either
  flank and defaults to 1.5 pixels. `minimum` sets a detection threshold
  for relief (default 0.05 mm) or contrast (default 0.025 on a 0 to 1
  scale). Search favors strong signals near the guide.
- By default the target is the guide. Set `snap` in pixels to search
  the source drawing for a dark stroke. The `light` and `edge` modes
  search for their corresponding signals. Samples inside ignored regions
  or lacking a source match are excluded.
- Read `features.summary` and `features.tracks`. Lower `loss_px` is better.
  This averages absolute offsets with a full search-radius penalty for
  each missing model match. `mae_px` covers matched samples only. Check
  coverage and per-guide regressions before accepting a lower aggregate.
  A negative `loss_delta_px` indicates improvement. Keep the guide file,
  view name and reference book identical when using a baseline.
- `--samples` reports target and model positions, object, nearby vertex,
  world point and a suggested in-plane correction. Misses can name the
  surface visible at the target. One drawing cannot establish hidden
  depth. Split distant guides if a crop exceeds 12 million subpixels.

### Measure layer order and crossings

```sh
quadsworth layers rocket.qw shapes.qref hero \
  --objects ship_rim --against ship_body --far --gap 0
quadsworth crossings rocket.qw --objects ship_rim --against ship_body
```

Both commands take disjoint comma-separated selections and accept
`--limit` for ranked object pairs. Both leave geometry unchanged.

- `layers` samples the selections independently at pixel centers.
  Positive separation means the source lies closer to the camera than
  the nearest target. By default it uses the nearest source. Use `--far`
  to check the rear of the source against the front of the target.
  Select one part when several overlap along a ray. This uses the
  registered crop or `--region` even where the drawing is excluded
  from scoring. Check `overlap_px` before interpreting zero violations.
  Statistics and gaps are in mm along the camera axis. Corrections follow
  the camera ray.
- `crossings` checks triangles in 3D independently of the camera.
  It reports transverse intersections, bounds and summed segment
  lengths in mm. Length measures the intersection curve. Use layer
  sampling to estimate penetration depth. Touching edges, coplanar
  overlap, full containment and intersections below the reported
  tolerance can escape this check. Some connections intentionally overlap.

## Independent projects

```sh
quadsworth new sample.qw --radius 45 --segments 256
quadsworth fork sample.qw variant.qw
quadsworth mark variant.qw tip front:512,512
quadsworth solve variant.qw --support 28,24,25 \
  '{"at":"tip","z":52}' --preview edit.png
quadsworth inspect sample.qw
quadsworth inspect variant.qw
quadsworth undo variant.qw
quadsworth redo variant.qw
```

Use `quadsworth new work.qw --from part.glb` to link an existing asset.
A project stores its source, edit log and cursor. Camera changes and vertex
marks are edits in that log. Forks have independent histories and
share the original GLB. Keep that asset unchanged. Paths within a project
directory are relative. Forking outside it may store an absolute path.

Use separate files for outputs, including `--preview`. Quadsworth checks
for collisions with project sources, material dependencies and registered
reference images before writing. Use regular files for outputs. On Unix,
these checks also compare file identities to detect hard links.

Run independent projects concurrently. Give each writer its own project
and output paths. A new edit after undo replaces that project's redo branch.
Bring accepted edits together by applying ordered JSON recipes to a fresh
fork. Inspect each stage before merging the next.

## Retopology

Start with a triangle budget. Save the report and use its source revision
when comparing plans. Every output is a new, independent editable project.

```sh
quadsworth retopo source.qw --target 60000 --dry-run > trial.json
quadsworth retopo source.qw game.qw --target 60000 --plan rules.json \
  --revision "$(jq -r .source_revision trial.json)" > game.json
quadsworth audit game.qw --no-cache
```

A plan selects object names or prefixes ending in `*`. A local sphere
selects intersecting faces in world millimeters. For example, an assembly
with a housing, a label and a flexible cable could use this plan.

```json
{
  "rules": [
    {"objects":["housing*"],"min_triangles":300},
    {"objects":["housing*"],"center_mm":[20,0,5],"radius_mm":8,"weight":8},
    {"objects":["label"],"protect":true},
    {"objects":["housing*"],"against":["cable"],"gap_mm":0.2},
    {"objects":["cable"],"grid":{"rows":18,"sides":8}}
  ]
}
```

- Larger weights make local collapses more expensive. Weights multiply.
  Floors apply per object up to its original triangle count. Protection
  fixes selected vertices. Open borders, marks and masked vertices stay fixed.
- The general solver ranks edge collapses across objects, checks connectivity
  and orientation, flips edges and projects relaxed vertices onto the source.
  A grid rule instead rebuilds a capped or looped sweep with at most the
  requested rows and sides. It retains the row order required by flow mapping.
  Keep grids separate from protection, masks, marks and weight rules.
- `against` rejects replacement triangles crossing a named source surface.
  Positive `gap_mm` also rejects closer replacements. Use whole objects
  for these guards. Check final contacts separately since both objects can
  move and existing overlaps can survive.
- `--contacts contacts.json` tries alternative allocations and then
  targets failed checks using crossing bounds and closest points. This
  second pass re-solves affected objects at fixed counts. It accepts
  fewer failures with no new failed relationships and passing mesh and
  camera checks. Inspect `contact_repair` for residuals and applied rules.
  Use `--strict` to require the total budget and all contacts before saving.
- Save `--lock-allocation` output with
  `jq '.locked_plan' trial.json > locked.json`. Reuse that plan with the
  same source and camera priorities. Raising a floor or changing a grid
  can exceed the budget. Check the actual counts and `budget_met`.

### Appearance and surface limits

Pass a JSON array with `--views views.json`. Use studio camera coordinates
and square images. Occlusion includes the whole scene. Weight 1 measures
only. Higher weights prioritize visible faces, especially silhouettes,
object boundaries and changes in vertex color or normal.

```json
[
  {
    "name":"detail",
    "camera":{"center_mm":[0,0,0],"span_mm":120,"direction":[0,0,1]},
    "size":512, "objects":["housing*"], "weight":4,
    "max_silhouette_px":2, "max_boundary_fraction":0.03,
    "min_feature_iou":0.9, "min_feature_pixels":16,
    "max_depth_rms_mm":0.5, "max_normal_rms_deg":12
  }
]
```

Limits are optional and block output on failure. Silhouette error is the
largest bidirectional pixel distance between visible masks. Boundary
fraction counts differing object IDs over their visible union. Depth and
normal RMS compare matching IDs. Feature IoU scores each object separately.
The pixel floor excludes small unions from this last metric only and
defaults to one pixel. A required IoU fails when no object qualifies.
Check shaded materials separately with the studio suite.

Distances use corresponding objects in both directions. RMS, p95 and p99
weight triangle center samples by area. Vertex and center samples give a
lower bound on maximum error. A fixed opposing triangle per source triangle
gives a conservative upper bound. `--max-error-mm` subdivides ambiguous
triangles and withholds output on either exceeded or unresolved limits.
Inspect `findings` and `regions` for local measurements and suggested rules.
`--limit` truncates ranked findings, leaving totals intact.

`--reject-self-intersections` blocks transverse crossings between
nonadjacent faces within an object, including those present in the source.
Coplanar overlaps, adjacent faces and inter-object collisions are outside
that test. Check `previously_clear_objects` for newly affected objects.

### Refining a reduced project

```sh
quadsworth refine source.qw game.qw finer.qw --objects housing --restore 8
quadsworth refine source.qw finer.qw patch.qw --objects housing \
  --center 20,0,5 --radius-mm 8 --add 20
quadsworth refine source.qw patch.qw bound.qw --objects housing --rebind --colors
```

Each output keeps the target history and adds one undoable edit. Restore
replays a shorter collapse history per unedited object, before final
smoothing and edge flips. Fixed grids have no collapse history. Local
refinement splits eligible interior edges within the budget and retains
existing vertex positions. Inspect `flow_invalidated` after changing topology.

Each vertex stores a source revision, triangle reference, barycentric
coordinates, signed offset and normal agreement through its object binding.
Rebind refreshes changed regions after vertex edits. Color transfer skips
low-confidence anchors. To intentionally change the source, pass
`--rebind --from-revision OLD_REVISION --objects '*'` with matching object
names. This refreshes the mappings while preserving target geometry.

Repeat contact, camera and error checks on each output. Verify coverage,
material layouts, marks and topology-dependent attachments separately.
A static pass records zero tested poses.

### Deformation-aware refinement

Use independent test bends on a reduced project to allocate a shared
triangle budget. A suite is a JSON array. Each entry describes one
smooth transition from a stationary region to a rotated region.

```json
[
  {
    "name":"flex", "objects":["sleeve*"],
    "pivot_mm":[0,0,0], "direction":[1,0,0], "axis":[0,0,1],
    "half_width_mm":40, "radius_mm":80, "angles_deg":[30,60,90],
    "weight":1, "max_rms_mm":0.5, "max_p95_mm":1, "max_flips":0
  }
]
```

```sh
quadsworth poses game.qw --suite bends.json > before.json
quadsworth refine source.qw game.qw fitted.qw --poses bends.json --add 800 \
  --strict --contacts contacts.json --views views.json > fitted.json
quadsworth poses fitted.qw --suite bends.json --strict
quadsworth poses fitted.qw --suite bends.json --snapshot flex \
  --angle-deg 60 --output flex.qw
```

The direction points toward the moving side. Rotation follows the
right-hand rule around the supplied axis through the pivot. A smoothstep
weight blends rest and rotated positions between minus and plus the
half-width along the direction. Radius limits scoring and eligible edges.
The snapshot contains only selected objects and applies the field across
each entire object. For independent branches of one mesh, set
`lateral_falloff_mm` to an inner and outer radius such as `[45,70]`.
The bend retains full strength inside the inner cylinder along the
direction through the pivot and fades smoothly to zero at the outer
cylinder. The snapshot is an independent inspection copy without a rig.

Each test compares the analytic bend at each rest triangle centroid
with the mean of its three bent vertices. The sphere and transition band
select centroids. RMS, p95 and area fractions use rest area weights.
Peak is the largest sampled error. Flips compare face orientation to
the analytic tangent plane. Compression and stretch count area ratios
below one half and above two respectively. Transverse self-intersections
are counted over each whole posed object. These tests exclude coplanar
overlap, collisions between objects and combined motions.

Optional limits are `max_rms_mm`, `max_p95_mm`, `max_peak_mm`,
`max_compressed_fraction`, `max_stretched_fraction`, `max_flips` and
`max_self_pairs` or `max_self_length_mm`. Compare total transverse
intersection length across resolutions since a finer mesh can split a
single intersection into more triangle pairs. Standalone measurement returns a report even on
failure. Add `--strict` for a nonzero exit on failed checks.

With `--poses`, refinement ranks interior edge splits by estimated
reduction in squared interpolation error weighted by rest area and bend
priority. Each bend averages its angles. Existing positions, normals
and colors stay fixed. New vertices bisect edges in the rest pose.
Use `--objects` or a local sphere to restrict edits while still testing
the entire suite. The tool withholds output on failed pose limits,
unmeasured objects, increased RMS or additional flips. Set explicit
limits for peak error, distortion and intersections if these are
acceptance criteria. View, contact and surface tests use the rest pose.
Validate final animation with the production rig and weights.

## Automatic checkpoints

Each command resumes from the closest matching checkpoint in
`.quadsworth/` beside the project. Forks in the same directory share
checkpoints. There is no active project, daemon or session to manage.

```sh
quadsworth inspect sample.qw --cache-info
quadsworth inspect sample.qw --no-cache
```

- `--cache-info` adds the cache status, restored edit count, number of
  edits replayed and whether a checkpoint was written to the JSON result.
- `--no-cache` skips both reads and writes. Use it to verify a clean replay.
- Keep the `.qw` and linked GLB together. Quadsworth checks the GLB contents
  on every run. A missing source still fails. Editing the history or changing
  the source invalidates affected checkpoints.
- Delete `.quadsworth/` at any time to reclaim space. Missing or damaged
  checkpoints rebuild automatically. The CLI also works without a writable
  cache. Each directory retains up to 512 MiB or 256 checkpoints, whichever
  limit it reaches first. Larger models still work through replay.

## Construction from curves

`compose` starts a new project without a seed object. Its first recipe
must create geometry. Use `apply` on an existing project. Pass `--grouped`
to either command to give each recipe one named undo step. The default
still counts individual edits. Groups cannot nest.

```sh
quadsworth compose assembly.qw outline.json handle.json --grouped
quadsworth inspect assembly.qw
quadsworth audit assembly.qw --only 'body_*'
printf '[[0,0,0],[0,12,0]]' | quadsworth project assembly.qw \
  --along 0,0,1 --points - --only 'body_*'
```

A recipe is a JSON array. Spatial values are millimeters and colors are
linear RGB in [0,1]. This example produces a capped shell and an open-ended
path with capped elliptical sections.

```json
[
  {"loft":{"name":"body_shell","color":[0.22,0.44,0.62],
    "rows":[[[10,18,0],[0,18,10],[-10,18,0],[0,18,-10]],
            [[15,0,0],[0,0,15],[-15,0,0],[0,0,-15]]],
    "closed":true,"caps":true,"steps":8,"around":12}},
  {"sweep":{"name":"loop","color":[0.5,0.23,0.1],
    "path":[[8,14,0,2,1],[20,12,0,2,1],[13,3,0,2,1]],
    "segments":16,"steps":12,"up":[0,0,1]}}
]
```

- `loft` interpolates a rectangular grid of XYZ controls. Each row
  defines a section. `steps` subdivides between rows and `around`
  subdivides within a row. Use `closed` for periodic rows, `caps` to fan
  the end rings to their centroids, and `flip` to reverse winding.
  Use convex end rings for caps. Open rows form surface patches.
- `sweep` interpolates a path with controls [x,y,z,radius,secondRadius].
  The initial second axis follows the projection of `up` onto the section.
  The frame follows the path, distributing twist across closed paths.
  `segments` sets ring resolution. Omit repeated endpoints on closed paths.
- `transform` takes `objects`, positive XYZ `scale` and XYZ `translate`.
  Scale is relative to the world origin and precedes translation.
  `tint` takes an `object` and a linear RGB `multiply` vector.
  Use `{"frame":null}` to resume automatic framing at that point in history.
- `project` samples a JSON file or stdin. It returns the outermost point
  in the requested direction on the entire line through each query,
  the object name and a signed offset. Misses are null.
- `audit` counts degenerate triangles, boundary edges, inconsistent edge
  directions, nonmanifold edges and closed objects with negative total
  signed volume. This does not test intersections or clearances.
- `--only` accepts exact names and trailing-star prefixes for `project`,
  `audit`, `render` and `export`. Quote wildcards in the shell.
- `export --layout file.json` assigns each object to the first matching
  material rule and combines those meshes without welding them. Unmatched
  objects fail the export. Rules have `name`, `include`, `roughness` and
  optional `metallic` and `double_sided`. See the
  [material layout](examples/materials.json).

## Build and validate assemblies

- [Shells](docs/shell.md) weld surface patches, drape them against
  obstacles and add thickness at exposed boundaries. Use a closed row
  for a continuous sleeve with two open ends.
- [Routes](docs/route.md) follow one or more named supports. A closed
  route joins the first and last sections without filling the opening.
- [Assemblies](docs/assembly.md) place local prototypes along a route
  by count or spacing using its orientation and distance.
- [Contact checks](docs/relations.md) express separation, required touch,
  compression or bounded overlap. Run `quadsworth contacts shape.qw
  --suite contacts.json --fail-on-violation` for a report and exit code 2
  on failure. A `relations` edit rejects subsequent changes that violate it.

Quadsworth replays base edits, including shell simulations, then applies
clearances. Routes and assemblies resolve in dependency order on those
surfaces each time, including after checkpoint restores. A route can
depend on another route or an instance. Missing supports, duplicate
output names and cycles reject the edit. Inspect `dependencies` in
`quadsworth inspect shape.qw` to see the order and output names.
Edit the route, prototype or support to change generated geometry.
Ordinary edits cannot target the derived outputs. Changing an obstacle
after a shell simulation requires replaying the shell after that change.

## Surface layers and coverage

Use `conform` for a solid layer on an existing surface. Use `distribute`
for repeated, oriented shapes on that layer. Both are recipe edits.
Save the following array as `plate.json` and run
`quadsworth new panel.qw --segments 64` followed by
`quadsworth apply panel.qw plate.json --grouped`.

```json
[
  {"conform":{
    "name":"plate","surface":"base","along":[0,0,-1],
    "rows":[[[-12,-10,60],[12,-10,60]],[[-12,10,60],[12,10,60]]],
    "steps":16,"around":16,"offset_mm":2,"thickness_mm":1.5,
    "taper_mm":5,"edge_offset_mm":1,"color":[0.2,0.1,0.1]
  }},
  {"distribute":{
    "name":"fin","surface":"plate","count":5,"steps":3,"segments":16,
    "paths":[
      [[-6,-7,55,0.25,1,0.5],[-6,7,55,0.25,1,0.5]],
      [[6,-7,55,0.25,1,0.5],[6,7,55,0.25,1,0.5]]
    ],
    "exclude":[{"center_mm":[0,-7,51.5],"radius_mm":1}],
    "colors":[[0.4,0.2,0.3]]
  }}
]
```

- `conform` interpolates the grid, then snaps each point to the nearest
  surface. Specify `along` for parallel rays from the grid, or
  `origin_mm` for radial rays through the grid. Rays use the first
  positive intersection. Misses reject the edit. `closed` wraps each
  row. `cap_start` closes the first ring of a wrapped grid.
- The outer face follows the interpolated surface normal at
  `offset_mm`. The back stays at `offset_mm - thickness_mm`. A positive
  `taper_mm` blends the outer offset toward `edge_offset_mm` along the
  grid edges. Default edge thickness is 5% when tapering. Check tight
  bends for self-intersections before export.
- `distribute` interpolates between matching paths. Each control is
  `[x,y,z,offset,half_width,half_depth]` in millimeters. The projected
  control positions set direction. The optional `density` array gives a
  positive relative weight per interval between paths. Colors cycle by
  candidate index. Spherical exclusions suppress roots while preserving
  remaining indices. Overlap is allowed. Replaying either edit samples
  the support as it exists at that step in history.

Use `coverage` to require one selection to conceal another. Save checks
alongside the project. For the panel above, capture a region on the base
and generate a five-view check.

```sh
quadsworth region panel.qw spot.json --object base --at 0,0,50 --radius 4
jq '{checks:[{name:"seal",region:.,under:["base"],cover:["plate"],
  direction:[0,0,1],up:[0,1,0],spacing_mm:1,tilt_deg:15,min_gap_mm:1}]}' \
  spot.json > checks.json
quadsworth coverage panel.qw --suite checks.json --fail-on-regression > initial.json
quadsworth coverage panel.qw --suite checks.json --baseline initial.json --fail-on-regression
```

For a viewer mark, use `quadsworth view regions` and copy an entry's
`region`, `camera.direction` and `camera.up` into the check. The region
tracks its mesh anchor and rejects changed topology. For a fixed region
use `center_mm` and `radius_mm`. Set `rect_mm` to
`[left,bottom,right,top]` in the image plane relative to the center
to sample a rectangle instead of the disk.

A positive `tilt_deg` adds four orthographic directions around the same
world-space samples. Each ray checks the frontmost point of each
selection independently. Missing source samples always fail.
Missing covers, covers behind the source and insufficient depth
separation count as violations. Use `keep_visible:true` to protect an
exposed region. The default allowance is zero violations per view.
A baseline additionally rejects any newly failing sample even within
`max_violations`. Changed check settings invalidate baseline comparisons.
`--fail-on-regression` prints the report and exits 2 on failure.

## Guide-based grooming

Author a groom as named regions of root-to-tip guides. This example grows a
tassel on a sphere. Save it as `fringe.json`.

```json
{
  "name": "trim",
  "seed": 31,
  "detail": "studio",
  "regions": [{
    "name": "edge",
    "surface": "base",
    "color": [0.2, 0.5, 0.6],
    "guides": [{
      "name": "outer",
      "path": [[11, 0, 0, 1, 0.4], [17, 0, 0, 1.8, 0.6], [24, 0, 0, 0.2, 0.1]],
      "outward": [0, 0, 1],
      "twist_deg": 15,
      "children": 2,
      "fibers": 12,
      "flyaway_mm": 0.9
    }]
  }],
  "simulation": {"steps": 24, "stiffness": 0.008}
}
```

```sh
quadsworth new trim.qw --radius 10 --segments 32
quadsworth groom trim.qw fringe.json --positions
jq '[{groom: .}]' fringe.json > trim.json
quadsworth apply trim.qw trim.json --grouped
quadsworth audit trim.qw --only 'trim_*'
quadsworth export trim.qw trim.glb --groom-detail game
```

- `groom` previews the bare spec without changing the project. It reports
  counts, root snap, guide displacement, segment length error and obstacle
  contact. Add `--positions` for settled controls or `--detail` for a cost
  estimate at another resolution. Use `-` to read JSON from stdin.
- Path entries are `[x, y, z, half_width, half_depth]` in millimeters.
  Both half dimensions must be positive. Place roots on either side of a
  part and set the next point to choose growth direction. A region's
  optional `surface` projects the first control onto the nearest triangle.
  `outward` defines depth and parallel transports down the path.
  Supply `normals` for explicit depth directions at every control.
- Each guide accepts a linear RGB `color` override, `ridges` (5),
  `children` (2), `fibers` (8), `clumping` (0.75, 1 draws tips together),
  `frizz_mm` (0.8), `flyaway_mm` (0) and `fiber_radius_mm` (0.145).
  Variation depends on the seed, region, guide and element names.
- Add `simulation` to settle the whole bundle before generating geometry.
  Roots stay fixed. Each guide resists bending away from its initial
  curvature and growth direction. Segment lengths are constrained.
  The same settled controls drive all three detail levels.
- `stiffness` sets the bending length in meters (0 to 1, default 0.1).
  At standard gravity, a longer bending length resists more weight.
  Double it for eight times the flexural rigidity at the same linear
  density. Set `stiffness` on an individual guide to override the bundle.
  Use `pins` on a guide to hold additional zero-based controls at their
  authored positions, for example `"pins": [2, 4]`. Each pin must be
  unique and after the root. A taut straight span between pins stays
  straight. Controls past the last pin can still bend.
- Default acceleration is [0, -9810, 0] in mm/s². `steps` limits the
  relaxation to 100 iterations by default (1 to 600). `damping` (0.35)
  dissipates velocity and `friction` (0.25) resists sliding at contacts.
  The solver stops early after four steps below 0.005 mm movement.
- Supply existing meshes in `obstacles` as for physical settling. Build
  them before the groom. Contact with meshes samples each free control
  and segment midpoint. Separate guides interact along tapered segments.
  `radius_scale` (1) multiplies half-depth for contact, tapering to zero
  at the root. Damping, friction and radius scale accept 0 to 1.
- Inspect `tip_delta_mm`, `max_length_error_mm`, and each guide's
  `settling` report. Check convergence, remaining overlap with other
  guides and midpoint penetration alongside `contact` at the controls.
  Verify the finished surfaces with `crossings`. Wide edges and fine
  fibers can extend beyond the solver radii. The result is static.
- `game` builds coarse masses, `stylized` adds secondary locks, and
  `studio` adds individual fibers. Export overrides rebuild all active
  grooms in memory. Use prefix selections like `trim_edge_*` to include
  generated `trim_edge_outer`, `_s1` and `_f1` variants at available levels.
  Later edits referencing omitted objects will fail.
- Use flow mapping with the V axis along growth. Set the surface recipe's
  `finish.fiber` to `{"secondary":0.72,"backlight":0.35,"shift_deg":6}`
  for two shifted highlights and a tinted rim in the native renderer and
  local viewer. Strengths are in 0..1, shift is in -45..45 degrees and
  metallic must be zero. GLB stores these controls in material extras.
  Set anisotropy, roughness, sheen and specular for external viewers that
  use the standard glTF material extensions.

## Procedural surfaces

Run an optical recipe independently or reference it from an export layout.
The CPU baker reads JSON and PNG files relative to the file that names
them. It does not modify the project or change the mechanical solver.

```sh
quadsworth material examples/materials/woven-nylon.json fabric.png --maps maps
quadsworth new sample.qw
quadsworth export sample.qw sample.glb --layout sample.json
```

Save this layout as `sample.json` in the checkout root.

```json
[
  {
    "name": "Fabric",
    "include": ["*"],
    "roughness": 0.6,
    "surface": "examples/materials/woven-nylon.json",
    "mapping": {"mode": "box", "rotation_deg": 15}
  }
]
```

Rules without `surface` retain constant roughness and metallic factors.
A surface supplies its own finish and modulates linear vertex colors.
The GLB shares embedded PNGs across rules using the same recipe. It
includes UVs, tangents, base color, normal and packed occlusion (R),
roughness (G) and metallic (B) maps. Sheen, anisotropy and specular
controls use optional glTF extensions. Applications without those
extensions use the core metallic-roughness shading. Keep the layout
and recipes to regenerate textures. Project import reads geometry and
vertex colors. Use the original project with `render --layout` to preview
these maps.

### Author a tile

Start with the [recipe library](examples/materials/). Set `tile_mm` to
the width and height of one repeat and `size` to a power of two from 16
to 2048. Use a fixed unsigned 32-bit `seed` for repeatable variation.
Under `finish`, set `roughness`, `metallic`, `specular`, `sheen`,
`sheen_roughness` and `anisotropy` in the range 0 to 1.

- Each entry in `layers` needs a `pattern` and positive `period_mm`.
  Choose `twill`, `plain`, `rib`, `grain`, `cells`, `scratches` or
  `noise`. Repeat counts snap to whole pattern cycles. Use a multiple of
  four threads for twill and two for plain weave. Layer `rotation_deg`
  uses quarter turns. Mapping rotation is continuous.
- `width_mm` controls thread diameter, rib width, scratch width or cell
  valley width. It cannot exceed the period. `irregularity` ranges from
  zero to one. Add signed contributions to `color` (linear grayscale),
  `height_mm`, `roughness`, `metallic` and `specular`. Height gradients
  generate tangent normals at the physical texel spacing.
- Optional `maps` accepts PNG paths keyed by `base_color` (sRGB), `normal`
  (tangent RGB), `height`, `roughness`, `metallic`, `occlusion` and
  `specular` (linear red channel). With a height image also supply
  `maps.height_mm` for the black-to-white elevation range. Images repeat
  and resample to the tile before procedural detail is added.
- Optional `wear` adjusts vertex tint. Use `edge_abrasion` on convex
  surfaces, `dirt` in recesses, `seam_fading` and `strain_fading` on
  mapped panels. For `contact_dirt` supply an `against` array of visible
  object names in the layout rule. Set the effect strengths from zero
  to one and the falloff distance with `range_mm`. Resolution depends
  on vertex density.

### Map and evaluate

`mapping.mode` supports `box` (default), `planar`, `cylindrical` and
`panel`. Use `axis` (`x`, `y` or `z`), `center_mm` and cylindrical
`radius_mm` to position projections. Adjust tile orientation and phase
with `rotation_deg` and `offset_mm`. Panel mode reconstructs flat
coordinates from the active tailoring operation through subdivision.
It requires matching topology and preserves independent coordinates
at sewn edges. GLB seams duplicate vertices while keeping their original
positions and smooth normals.

Inspect the export JSON under `surfaces`. Check `singular_triangles`,
`unexpected_seams` and the worst stretch metrics. Expected chart cuts
and tangent-only splits are counted separately. Box projection can
leave visible changes of grain direction on curved parts.

The swatch shows a detail view and a folded surface above three sampling
distances. Its JSON includes angle estimates, wrap discontinuities and
RMS luminance changes after a subpixel shift. These are synthetic
comparisons under fixed lighting. The evaluator broadens roughness using
the variance of filtered normals. A GLB viewer controls its own mip
filtering. The optional `--maps` directory includes the normalized height
image. Its endpoints are recorded in `height_range_mm`.

### Assign finishes within a mesh

Layout rules run in order. A matching rule claims only triangles inside
its optional `region`. Put the whole-object rule last to cover the
remainder. The following layout works on a default sphere with a pin.

```sh
quadsworth new sphere.qw --segments 48
quadsworth region sphere.qw cap.json --object base --at 0,0,50 --radius 12
```

Save as `finish.json` at the repository root.

```json
[
  {
    "name": "Cap", "include": ["base"], "roughness": 0.33,
    "surface": "examples/materials/brushed-brass.json",
    "region": {"pin": "cap.json", "radii_mm": [16, 9, 7]}
  },
  {
    "name": "Shell", "include": ["base"], "roughness": 0.56,
    "surface": "examples/materials/woven-nylon.json"
  }
]
```

The pin follows deformation and supplies a default spherical radius.
For a fixed ellipsoid, specify `center_mm` and `radii_mm` together.
Optional `color_min` and `color_max` are linear RGB triples. `mask_min`
uses the vertex mask. All conditions apply together at the triangle
centroid using the original mesh. Material boundaries follow triangle
edges. Full-mesh normals, tangent frames and source names survive splitting.
Provide enough source triangles for small regions. An empty or hidden
region on a selected object fails preparation.

### Follow seams and control density

Set `mapping` to `{"mode":"flow"}` on an original sweep or loft. U follows
the section perimeter and V follows the length in millimeters. End caps
use their own charts. This requires the original row-major grid and face
order. Reordered or remeshed surfaces can use other mappings.

`"seamless": true` fits an integer number of repeats around a wrap or
closed path and joins tangent frames across the cut. It requires rotation
in quarter turns. Inspect the density and stretch on tapered sections.

Panel mapping corrects local UV stretch when linear texel density differs
by a factor above `density_limit` in either direction. The default of 1.98
leaves a 1% margin below the standard material audit limit. Movement is
capped at 0.5 mm. Sewn seams and chart breaks are fixed. Set
`"relax_boundary": false` to lock unsewn edges as well.
Check `relaxation.outliers_after` for unresolved constraints. Corrections
affect texture coordinates only. The physical pattern stays unchanged.

### Bake object and contact wear

In a surface recipe, `wear.crease_weight` mixes the original smooth
curvature estimate with signed edge angles. Convex folds receive
`edge_abrasion` and concave folds receive `dirt`. Add `contact_dirt`
with `range_mm` to darken contact with objects selected by `against` in
the layout. Include neighbors in `--only`. Neighbor queries exclude the shaded
object even when a wildcard matches it.

Set `wear.ao` from 0 to 1 to bake local occlusion into vertex color.
The default is off. `ao_radius_mm` defaults to 10 and `ao_samples` to
16 (4–128). `ao_self` and `ao_against` enable the mesh and selected
neighbors respectively. Deterministic hemisphere rays use geometric
normals and finite distance. Bake quality depends on vertex density and
consistent winding. This tint travels with a GLB, including after a pose
change. Rebuild the asset when contacts change. Inspect `surfaces` in
the export report for wear and flow measurements.

### Audit before export

```sh
quadsworth material-audit sphere.qw --layout finish.json --fail-on-issues
quadsworth export sphere.qw sphere.glb --layout finish.json
```

The audit checks assignments without allocating a GPU or baking images.
It validates recipe parameters and decodes each distinct source PNG.
Malformed inputs stop the command with exit code 1.
Read `materials.issues` for unassigned triangles, unused rules, constant
finishes, catch-all matches, invalid mappings, seams, tangent failures
and distorted or undersampled surfaces. `materials.assignments` includes
the worst source triangle and its centroid in millimeters. Seam and
fallback tangent counts refer to the whole source mapping. Coverage
and density refer to each selected subset.

The defaults are `--max-anisotropy 12` and `--max-density-ratio 2`.
Density is the square root of texel area divided by world area. Compare
with each recipe's nominal density or set `--target-texels-mm` for
a shared target. Constant finishes and catch-all rules are allowed
in ordinary exports. The stricter audit flags them for review. With
`--fail-on-issues`, findings write JSON and exit with code 2.

## Inspect materials and lighting

Both `render` and `--preview` use physically based GPU lighting and shadow
maps. Supply the
same `--layout` as export to reuse its UVs, tangents, wear and baked
textures. Without a layout, the renderer uses vertex colors and a matte
finish. The preview uses the standard three-view sheet.

Using the sample project and layout above, render a sheet and inspect
one camera at a time.

```sh
quadsworth render sample.qw studio.png --layout sample.json \
  --lighting examples/lighting/studio.json --shadow-size 4096
quadsworth diagnose sample.qw --appearance --view three \
  --layout sample.json --shadow-size 4096 --probe 512,512 \
  --passes inspection > appearance.json
```

### Reproduce a lighting setup

Start with [studio](examples/lighting/studio.json),
[overcast](examples/lighting/overcast.json) or
[low-key](examples/lighting/low-key.json). Use linear RGB throughout.
A minimal custom recipe with a named orthographic view looks like this.

```json
{
  "lights": [
    {"direction": [-2, 3, 4], "color": [1, 0.9, 0.8], "intensity": 2.6}
  ],
  "sky": [0.25, 0.3, 0.35],
  "ground": [0.18, 0.15, 0.13],
  "views": {
    "detail": {"center_mm": [0, 0, 0], "span_mm": 32, "direction": [1, 0, 2]}
  }
}
```

- Define one to four directional lights. Directions point from the
  subject toward the source or camera in world coordinates. Lights
  accept `shadows` and filter `softness` from 0 to 3. `sky` and `ground`
  provide hemisphere lighting. Set `background` and `exposure` separately.
- Set `shadow_size` or `--shadow-size` to a power of two from 256 to 8192.
  Final renders and appearance diagnostics default to 8192 per side.
  Preview sheets use 2048. Each shadowed light uses
  64 MiB at 4096 or 256 MiB at 8192. `bias` and `normal_bias` scale with
  the shadow texel footprint. `--shadow-mode` accepts `corrected` (default),
  `raw` (flat depth test) or `off`.
- `--view` accepts a standard view or a name from `views`. A named camera
  may specify `up`. The built-in `portrait` uses the front direction and
  project framing until a recipe defines that view. Override framing with
  `--center` and `--span` in millimeters. Set `--size` to 64–2048 pixels
  per square view. Use `--only` to select geometry and shadow casters.
- `--channel` accepts `beauty`, `unshadowed`, `clay`, `albedo`, `normals`,
  `shadows`, `specular`, `roughness`, `metallic` or `shadow-risk`.
  PBR clay isolates neutral diffuse lighting without shadows or textures.
  Beauty uses anisotropic GGX, sheen, filtered normal variance and filmic
  tone mapping. Camera projection and ambient reflections can differ
  from an external GLB viewer.

### Interpret an appearance report

`diagnose --appearance` returns an `appearance` object. `--probe X,Y`
uses zero-based pixels from the top left. Probes and ranked peaks map
back to the original object, material, world position in millimeters,
normal, albedo, roughness, metalness and light response. Use `--limit`
to bound regions per metric. Run plain `diagnose` for geometric defects.

- Compare `shadow_control.raw_ridge_px` and `corrected_ridge_px` at
  identical samples. Inspect `ranked.shadow_sensitive` for patterns
  suppressed by slope correction. `shadow.risk_px` estimates exposure to
  a flat depth test even in corrected mode. Thin cast shadows also
  produce ridges. Check the unshadowed pass before attributing a defect.
- Compare local variation in albedo, unshadowed shading, clay and
  geometric normals. A feature confined to albedo suggests a surface
  pattern. A feature visible in clay and normals warrants a geometry check.
- `coverage` reports frame contact, including intentional crops.
  `highlights` separates output saturation from strong pre-tone-map energy.
  `motion` compares matching interior pixels after a subpixel translation.
  Compensated RMS includes resampling error. It estimates shimmer risk.
- `--passes` writes isolated PNGs to a new or empty directory. Diagnostic
  passes use single samples and transparent backgrounds to preserve IDs
  and exact pixel alignment. Presentation renders use 4× MSAA. Compare
  results from the same command and camera.

## Repeat an appearance review

Run a [review suite](examples/review.json) before editing. Save the JSON
as a baseline, then run the same checks on the edited file or a fork.

```sh
quadsworth new sample.qw --segments 48
quadsworth review sample.qw --suite examples/review.json > before.json
quadsworth review sample.qw --suite examples/review.json \
  --baseline before.json --fail-on-regression > after.json
```

Read `passed`, `violations` and `unusable` first. The report ranks
`regressions` and `improvements` by relative magnitude and gives signed
`deltas` in the original units. Locations include a suggested view when
a surface normal is available. Unusable samples and breached limits fail
the review, as do inverted solids, degenerate faces, nonmanifold edges
and inconsistent winding. Open surface boundaries are reported separately.

Against a baseline, each view allows up to 15% loss of visible pixels and
a 0.005 increase in compensated RMS. The increase allowed for saturated
pixels is the greater of 4 pixels and 0.2% of prior visible area. For
ridges with shadow risk it is the greater of 8 pixels and 1% of prior
visible area. Set the corresponding relative rule to override a limit.

Supply an inline `contacts` suite and an `openings` array to enforce fit
and hollow passages in the same report. Each opening describes an
infinite cylinder on one mesh. The axis must clear every triangle by
the stated radius. A connected cycle of mesh edges must wind around
the axis. This also handles tilted and curved rims.

```json
{
  "version": 1,
  "checks": [{"name":"plan","view":"top"}],
  "openings": [{"name":"bore","object":"rim","center_mm":[0,0,0],
                "axis":[0,1,0],"radius_mm":40}],
  "contacts": {"checks":[{"name":"fit","objects":["rim"],"against":["core"],
                "mode":"touch","max_mm":1}]}
}
```

With `--fail-on-regression`, failure writes the report
and exits with code 2. Invalid inputs exit with code 1.

- Set `only`, `layout`, `lighting`, `size`, `shadow_size` and `limit` at
  suite level. Reviews use 2048 per side unless the suite sets another
  size. File paths resolve relative to the suite. Each check needs
  a unique name and one view. Checks can override lighting and framing.
- Rules use dotted paths into the appearance report. Set `min`, `max`,
  `max_increase` or `max_decrease`. A check's rule replaces the suite
  rule for that metric. Relative limits are deferred until a baseline
  is supplied. Thresholds in the example are illustrative.
- Comparison requires matching check names, selection patterns, camera,
  region, lighting, resolution and shadow mode. Fix `center_mm` and
  `span_mm` when an edit would change automatic framing. Material and
  geometry changes are allowed. Use `--shadow-mode raw` for a separate
  control run. Add `--out passes` to save diagnostic images per check
  in a new or empty directory.

### Attribute material changes

Set `"intentional_material": true` on a check before a finish edit.
Use the same suite for the baseline and candidate. In `material_changes`,
`detail_attribution` identifies deliberate albedo, roughness or metallic
detail using revision and source geometry evidence. `classification`
also considers matched samples, geometric normals, clay, shadow signals,
highlight clipping, motion and rule breaches. Check `artifact_signals` and
`evidence` even when an edit is intentional. Small signal increases can
warrant inspection while remaining inside the chosen limits.

A split material retains the source identity for interior measurements.
Material revisions starting with `v2:` track the applied finishes, textures,
UVs, vertex colors and region assignments independently of file locations.
Review comparisons require current material revisions, geometry revisions
and geometry and shadow controls for each check. Regenerate incomplete
baselines before comparing.
Changing intent cannot waive a limit or make a missing sample pass.

### Track a surface through edits

```sh
quadsworth region sample.qw front.json --object base --at 0,0,50 --radius 6
```

The closest surface point becomes a vertex or triangle anchor. Save the
following suite beside `front.json` and use it with `review --suite`.

```json
{
  "version": 1,
  "regions": {"patch": "front.json"},
  "checks": [
    {"name": "detail", "view": "front", "region": "patch",
     "track": true, "span_mm": 18,
     "rules": [{"metric": "coverage.interior_px", "min": 64}]}
  ]
}
```

Measurements include only visible points on the named object inside the
3D radius. Surrounding objects can still cast shadows or occlude the
region. Tracking moves the camera center with the anchor. Omit `track`
to keep the original framing. A changed index topology requires a new
pin and baseline. Zero visible samples fail the check.

## Reuse a local renderer

On Unix, `render`, `diagnose --appearance` and `review` automatically
start a private renderer on first use. Requests run serially per user
and executable. The next job replaces a stale build or crashed process.
The renderer exits after 15 idle minutes. Nothing runs at login.

```sh
quadsworth daemon status
quadsworth daemon stop
quadsworth daemon start
quadsworth --no-daemon render sample.qw single.png
```

Project files remain authoritative. PBR requests reuse the GPU device,
unchanged mesh buffers, textures, shadow layers and recent captures.
Inspect `session` for model reuse, timings and cache totals. Per-view
work appears in `pbr.cache`, `appearance.render.cache` or
`renders.<check>.cache`. Times inside the renderer exclude CLI startup.

Use `--no-daemon` for a standalone request. `--no-cache` also bypasses
disk checkpoints. Connection failures and missing replies stop the command.
Check any generated files before retrying.

Set these optional variables before startup.

- `QUADSWORTH_IDLE_SECONDS` sets the idle timeout from 1 to 86400 seconds.
- `QUADSWORTH_GPU_MB` sets the estimated PBR resource cache budget in MiB
  (default 1024). Active jobs need additional memory. CPU caches retain
  up to eight models within an estimated 768 MiB and 256 MiB of captures.
- `QUADSWORTH_RUNTIME_DIR` selects a separate socket directory for tests
  or parallel sessions. Use a short private path owned by the current
  user with mode 0700.

## Recipe helper

The optional [Node recipe helper](tools/recipe.mjs) emits ordinary JSON
without dependencies. It accepts millimeters by default. Use `origin`,
`scale` and `yDown` to work in drawing coordinates. A loft helper row is
[y, centerX, centerZ, radiusX, radiusZ, exponent]. Rows run top to bottom.
The exponent defaults to 1. Use a smaller value for a rounded rectangle.

```js
import {model} from './tools/recipe.mjs'

const {loft, tube, save} = model('body')
loft('shell', '#5c8394', [[18,0,0,10,10],[0,0,0,15,15]])
tube('handle', '#c97842', [[8,14,0],[20,12,0],[13,3,0]], 1.5)
save('outline.json')
```

## Physical settling

Use `simulate` to evaluate a small physical model in isolation. A `settle`
edit runs the same solve inside a project and transfers the motion to
selected meshes, creates a sheet, or both. The project stores the inputs.
The exported GLB stores the static result. No runtime solver is required.

### A sheet on a rail

Save this as `panel.json`. The two pins support the rear edge. The capsule
is an invisible rail. These coordinates and all distances are in mm.

```json
{
  "points": [[-50,0,-30],[0,0,-30],[50,0,-30],
             [-50,0,0],[0,0,0],[50,0,0],
             [-50,0,30],[0,0,30],[50,0,30]],
  "triangles": [[0,3,1],[1,3,4],[1,4,2],[2,4,5],
                [3,6,4],[4,6,7],[4,7,5],[5,7,8]],
  "pins": [0,2],
  "contacts": {
    "colliders": [{"a":[-60,-28,0],"b":[60,-28,0],"radius":14}],
    "friction": 0.3
  },
  "surface": {"name":"sheet","color":[0.18,0.46,0.64]},
  "steps": 300,
  "relax": 25,
  "max_speed": 1,
  "max_penetration": 0.01
}
```

```sh
quadsworth simulate panel.json --positions
jq '[{settle: .}]' panel.json > sheet.json
quadsworth compose sheet.qw sheet.json
quadsworth export sheet.qw sheet.glb
```

For an existing mesh, use an editable proxy instead of a new surface.
The following commands sample five rings on a sphere. The first and
last rings stay fixed. Inspect the generated spec before applying it.

```sh
quadsworth new form.qw --radius 50 --segments 32
quadsworth proxy form.qw --objects base --axis y --start 25 --end -25 \
  --rings 5 --sides 12 --radius 35 --pin-rings 0,4 | \
  jq '. + {memory:0.9,bend:0.001,iterations:12,max_error:0.1}' > rings.json
quadsworth simulate rings.json
jq '[{settle: .}]' rings.json > fit.json
quadsworth apply form.qw fit.json --grouped --dry-run
quadsworth apply form.qw fit.json --grouped
```

The sampler takes the outermost intersection along rays from each
slice's bounding box center. Use interior planes through a single,
closed, approximately star-shaped section per object. Missing rays fail.
Concavities and disconnected shells can give an incorrect envelope.
Selected objects are sampled independently in name order. A ring starts
along the first remaining positive coordinate axis and turns toward
the second. For a Y slice that means +X toward +Z. Resample after changing
the source shape. Existing clearance rules affect sampled positions and
are evaluated again on the final geometry.

### Simulation inputs

Node, triangle and cluster indices start at zero. Supply a single spec
to `simulate` or pipe it into `simulate -`. Wrap it in an array of edits
for `apply`. All simulations use world space.

- `points` are starting positions. Optional `rest` sets the unstressed
  coordinates for edge lengths and fold angles. Triangles must share
  consistent winding. Each triangle adds edge constraints and each
  shared edge creates a bending hinge. Set `memory` from 0 for flat
  to 1 for the full rest angle. The default is 0.6.
- `density` defaults to 0.32 kg/m². Area is shared among vertices.
  Isolated points default to 0.001 kg. Supply `masses` in kg to override
  all nodes. `stretch` in s²/kg and `bend` in s²/(kg mm²) are compliances.
  Both default to 0.00001. Larger values allow more deformation. These
  are discrete constraint parameters. Recheck them after remeshing.
- `pins` fix nodes. `targets` such as `[{"node":2,"to":[1,3,4]}]`
  move fixed nodes over `ramp` steps, one third of the run by default.
  `links` such as `[{"a":0,"b":1,"length":0,"compliance":0}]`
  sew two nodes together. Omitted length uses the rest distance and
  omitted compliance uses stretch. Set `"cable":true` for tension only.
- `rigid` such as `[[1,2,3,4]]` fits a rotation and translation to
  each weighted cluster every iteration. Use three or more noncollinear
  points per cluster. Clusters are disjoint. Connect them to pins or
  one another with links. Give flexible straps their own nodes.
- `contacts.colliders` accepts capsules or spheres (omit `b`). Optional
  `motion` translates a collider over the ramp. Use `radii` for per-node
  thickness and `contacts.friction` for tangential resistance. Positive
  `contacts.self_distance` enables particle separation plus both radii.
  Linked neighbors and members of one rigid cluster skip mutual contact.
- `bindings` maps motion to meshes. Use
  `{"objects":["cover*"],"nodes":[0,1,2],"radius":35}` for smooth
  displacement within 35 mm. Omit nodes to use all of them. Use
  `{"objects":["mount*"],"rigid":0}` to preserve rigid shape. Each mesh
  may appear in only one binding per solve. The optional `surface`
  emits the triangles as a new single-sided mesh.
- Defaults are 120 steps, `dt` of 0.004 seconds, 5 constraint iterations
  per step, `gravity` of [0, −9810, 0] mm/s² and `damping` of 12 s⁻¹.
  Optional `relax` discards incoming velocity for the last N steps
  while gravity and constraints continue to act.

### Sew and fit flat panels

`tailor` previews a pattern against the current project without saving an edit.
Use the same JSON as a recipe to add the sewn surface. The
[canopy example](examples/canopy.json) joins two panels over a sphere.

```sh
quadsworth new form.qw --radius 50 --segments 24
quadsworth tailor form.qw examples/canopy.json --positions > fit.json
jq '[{tailor: .}]' examples/canopy.json > sew.json
quadsworth apply form.qw sew.json --grouped
quadsworth crossings form.qw --objects canopy --against base
```

Each panel supplies a unique name, flat 2D coordinates in mm, placed
3D coordinates in mm and triangles indexing both arrays. Supply a coarse
triangulation and place it near the desired shape. Area, mass and edge
lengths come from the flat pattern. The initial folds have zero rest angle.
`pins` use local indices. Set `color` or per-node `colors` in linear RGB.

- Each seam pairs two equal-length lists of distinct boundary indices.
  List both chains in the same physical direction. Adjacent triangles
  must traverse their shared edge in opposite directions. A panel may
  join to itself. Split closed loops into open chains.
- Joined nodes share a position. Placed positions and colors are averaged.
  Pins override placement and must agree. Seam edges use the mean rest
  length and compliance. Check `max_seam_mismatch_mm` and each panel's
  `max_strain` against its own pattern before adding trim.
- Per-panel `warp` (+V) and `weft` (+U) default to the solver stretch.
  The `bias` term weights mixed directions and defaults to their mean.
  For a unit edge (u, v), compliance is
  `weft × u⁴ + 2 × bias × u²v² + warp × v⁴`.
  This edge approximation depends on triangulation.
  Each panel may override density and bending compliance.
- Use `bending` to change local flexibility without changing the pattern,
  mass or in-plane stretch. For example,
  `[{"nodes":[0,1,2],"compliance":0.02}]` overrides `bend` at three
  panel nodes. Higher compliance makes the region easier to bend. A
  triangle averages its three node values. Each hinge averages its two
  triangles. Bending regions can overlap elastic regions. A node can have
  only one bending override.
- Add `elastic` regions to a panel to change rest length along a cut
  direction. For example, `[{"nodes":[0,1,2,3],"axis":[1,0],"scale":0.85,"compliance":0.0005}]`
  shortens the region by 15% along U. Provide at least two distinct
  panel nodes per region. Regions cannot share nodes on a panel. The
  axis defaults to U and is normalized. Scale must be in (0, 1].
  Compliance replaces the along-axis value in s²/kg, with squared
  direction cosine weighting on oblique edges. Each edge averages the
  endpoint metrics. The solver ramps from cut length to relaxed length
  over `solver.ramp` steps. Mass stays unchanged. Panel strain uses the
  relaxed length. The cut mismatch at a seam is measured before relaxation.
  An open band can gather fabric but cannot pull its two free ends together.
- Put time, contact, material and tolerance settings in `solver`.
  `subdivide` applies 0–3 Loop subdivision passes after simulation.
  Pinned nodes retain their positions. The refined surface is projected
  against mesh obstacles again. Check `surface_contacts` separately.
- `pinned_nodes` counts fixed nodes after seam welding. Every pin holds
  a world position throughout the solve. Omit pins for freely moving cloth.
  To evaluate fit with mesh obstacles, use `--positions` and read
  `clearance_mm` at original node indices. It gives the unsigned distance
  from each smoothed node to the nearest selected surface, including free
  space beyond contact range. A null entry means no obstacle was in scope.
  Use penetration diagnostics and crossings to check the side of contact.
- With `--positions`, `node_ids` maps panel indices to welded nodes in
  `positions_mm`. Those indices also address the original nodes within
  `smooth_mm`. Use the latter with `triangles` and `colors` for the
  final surface. Each `edge_splits` triple gives two parent indices and the
  new midpoint index in creation order. Propagate panel coordinates by
  averaging the two parents within each panel so each side of a seam keeps
  its own coordinates. Trim authored using this snapshot needs to be regenerated
  when the fit changes.

### Load and reinforce panel attachments

Add `attachments` to a panel. This example uses local indices on the
west panel of the canopy. The loads affect the solve. Model any visible
trim separately and bind it to the resulting surface.

```json
[
  {"name":"edge_tape","path":[0,2,4],"kg_per_m":0.02,"stretch":0.00002,"rest_scale":0.99},
  {"name":"corner_patch","patch":[0,1],"kg_per_m2":0.4,"bend":0.002},
  {"name":"clip","node":4,"mass_kg":0.006}
]
```

Names must be unique across the pattern. Give each attachment one of
the following supports. All supplied physical values must be positive.

- `node` adds a point mass in kg to the welded node.
- `path` follows existing panel edges. Line mass uses flat lengths in
  meters, split between endpoints. Close a loop by repeating its start.
- `patch` selects panel triangle indices. Area mass uses flat areas in
  square meters, shared equally between each triangle's corners.

Paths and patches can add mass, reinforcement or both. `bend` adds
bending stiffness on faces incident to the path or within the patch.
`stretch` adds a spring in parallel on each distinct welded edge.
Both values are compliances, so smaller values add more stiffness.
With `stretch`, `rest_scale` sets the added spring's rest length relative
to the flat cut (default 1). Without `stretch`, it multiplies the
existing rest length. Apply each reinforcement once, even on sewn seams.
Check the `attachments` report for mass, extent and rest length changes.

### Use project geometry for contact

Both `settle` and `tailor` accept top-level `obstacles` such as
`[{"objects":["form*"],"gap":2,"capture":12}]`. The solver indexes the
selected triangles once per solve. Use outward winding, or set `reverse`
to switch the active side. Optional `low` and `high` XYZ bounds limit
the query region. Objects stay fixed during the solve.

The clearance gap defaults to zero. Capture defaults to 12 mm and bounds
recovery on the wrong side of a surface. Start outside the obstacle or
within that band. Deep containment can go undetected. Use a project edit
with `--dry-run` for mesh contacts in `settle`. Standalone `simulate`
has no project geometry.

### Smooth contact surfaces

Use a separate obstacle group for low relief details that need less
clearance. Keep the groups disjoint. The following example is a fragment
of a `tailor` recipe.

```json
{
  "obstacles": [
    {"objects": ["form"], "gap": 3},
    {"objects": ["trim*"], "gap": 1, "proxy_smoothing": null}
  ],
  "subdivide": 2
}
```

`proxy_smoothing` filters a temporary copy of each obstacle with two
iterations at strength 0.3 by default. It holds
open boundaries fixed and reduces short ridges using differences
between neighboring Laplacians. The source mesh stays unchanged.
Both `settle` and `tailor` measure contacts against that copy. Inspect
`proxies` in the contact report for the maximum displacement per object.
Check real clearance and crossings against the original geometry.

`contact_relaxation` runs automatically on subdivided `tailor` surfaces
with mesh obstacles, using 12 iterations at strength 0.7. Each iteration
averages the collision
corrections across adjacent vertices and restores contact clearance.
Pins stay fixed. The report gives the affected vertex count and peak
change from the initial projection. This step leaves the original
simulation nodes and pattern dimensions intact.

Set either field to `null` to disable it. To tune a field, supply an object
such as `{"iterations":4,"strength":0.5}`. Use 1–100 iterations and a strength
greater than zero and at most one. Start low and measure the result
again after changing mesh density.

### Accepting a result

Inspect final speed, the worst edge and the worst contact. Optional
`max_speed` (mm/s), `max_error` (absolute distance error in mm) and
`max_penetration` (mm) reject the edit if exceeded. A slow solve can
still have incompatible constraints. A dry run includes these reports
under `deformations` → edit number → `simulations`.

Contacts are discrete particle tests. They can miss thin obstacles,
fast motion, triangle interiors or crossing edges. Large transfer
radii can smooth folds away. Check the output mesh with `crossings`,
`layers` and `audit`. Each clearance report gives the closest sample
before correction and after all rules, including the object, vertex,
world position and opposing mesh.

The solver uses [XPBD](https://mmacklin.com/xpbd.pdf) distance and
angle updates, [small time steps](https://mmacklin.com/smallsteps.pdf)
and rigid shape matching. [Cloth collision research](https://www.cs.ubc.ca/~rbridson/docs/cloth2002.pdf)
describes the additional continuous tests needed for collision guarantees.

## Joining closed surfaces

```sh
quadsworth new fixture.qw --radius 14 --segments 128
quadsworth sphere fixture.qw boss --center 16,0,0 --radius 8
quadsworth join fixture.qw shell base boss --cell 0.5 --blend 2 \
  --fair 12 --max-shift 0.4 --center 12,0,0 --radii 6,10,10 \
  --local-blend 4 --dry-run --preview seam.png
quadsworth join fixture.qw shell base boss --cell 0.5 --blend 2 \
  --fair 12 --max-shift 0.4 --center 12,0,0 --radii 6,10,10 \
  --local-blend 4
quadsworth audit fixture.qw --only shell
```

`join` replaces intersecting closed meshes with one connected surface.
Supply the output name followed by two or more exact input names. The
output can reuse an input name. One undo restores all operands.

```json
[{"join":{"name":"shell","objects":["base","boss"],"cell":0.5,"blend":2}}]
```

- `cell` controls sampling resolution in mm. Use several cells across the
  smallest feature you need to preserve. The combined bounding box and
  blend margin must fit within 24 million samples. Join local components
  before mirroring them or increase the cell size to reduce memory use.
- `blend` controls the smooth minimum of the signed distance fields in
  input order. Zero gives a sharp union at the grid resolution. The
  operation resamples the whole surface, blends linear vertex colors
  and mask weights, and smooths the extracted mesh. Vertex IDs change.
- Positive blends use a cubic smooth minimum with continuous second
  derivative at the band edges. The mesh samples it at `cell` resolution.
- Positive blends receive four curvature smoothing passes along the seam.
  Set `--fair N` to choose 0–512 passes.
  Mask weights attenuate this step. `--max-shift` caps cumulative fairing
  displacement from the extracted mesh in mm (default one cell).
- Pair `--center` and `--radii` to localize these controls. `--local-blend`
  sets the blend width in the inner half of that ellipsoid. The controls
  fade out to the original join at its boundary. Changing the blend
  width can move the surface farther than the fairing cap.
- Open surfaces, marked meshes and disconnected results are rejected.
  Make new vertex marks after joining. Review narrow slots and thin
  features, which can close or disappear. Keep pieces separate if they
  need distinct materials or sharp intersections.

## Rank geometry issues

```sh
quadsworth diagnose form.qw --objects canopy --against base \
  --max-gap 10 --max-strain 0.15 --limit 5
quadsworth diagnose fixture.qw --objects shell --radius 3 --pinch 65 \
  --angle 40 --curvature-jump 0.15 --low=10,-8,-8 --high=18,8,8
```

`diagnose` reads the current project and returns JSON under `diagnostics`.
Each metric ranks its own findings. `--limit` caps displayed results
per metric. A limit of zero retains totals. Check `vertices_checked`,
`panel_edges_checked` and `skipped_topology` before accepting an empty list.

- `pinch_deg` estimates valley depth by summing the steepest inward
  slope and an opposing slope at least 120° away in the tangent plane.
  Use consistent outward winding. Search follows connected vertices
  within `--radius` mm with normals facing the same hemisphere. Each
  search visits up to 256 vertices. Reduce the radius if many searches
  hit that cap. Intentional folds can qualify.
- `dihedral_deg` measures the largest angle between neighboring face
  normals at each vertex. Boundary and nonmanifold edges are skipped.
- Optional `--curvature-jump` ranks abrupt changes of normal curvature
  in inverse mm. It compares normal variation per unit length along
  nearly opposite edges in the tangent plane. Use this to find changes
  in bend even where individual face angles are small. Very short edges
  and noisy normals can amplify the estimate.
- `support_gap_mm` measures unsigned distance from each selected vertex
  to the nearest triangle across `--against`. Set `--max-gap` only where
  support is expected. Pinches, sharp edges and gaps group connected
  vertices and report peak position, index, count and bounds.
- `surface_strain` follows the subdivided edges of active `tailor` edits
  on the final mesh. It ranks panels by absolute fractional change from
  panel-local relaxed length. Positive signed strain means extension.
  Check `tailor` for strain before subdivision and later edits. Imported
  geometry has no pattern history.
- `--against` also checks transverse crossings between disjoint selections,
  ranked by intersection length per object pair. Touching, coplanar
  overlap and complete containment are excluded.

`--low` and `--high` bound sample vertices and panel edge midpoints in
world mm. Crossing segments are clipped to the box. Supports and local
neighborhoods can extend outside it.

## Persistent clearance

A rule keeps selected source vertices outside a target along a world
direction. The gap is in mm. For example, add a cover to the fixture
and keep its closest sample 0.6 mm above the shell.

```sh
quadsworth sphere fixture.qw cover --center 0,0,17 --radius 4
quadsworth clearance fixture.qw seat --objects cover --against shell \
  --along 0,0,1 --gap 0.6 --fit
quadsworth inspect fixture.qw
quadsworth release fixture.qw seat
quadsworth undo fixture.qw
```

```json
[
  {"clearance":{"name":"seat","objects":["cover"],"against":["shell"],
    "along":[0,0,1],"gap":0.6,"fit":true,"limit":4}},
  {"release":{"name":"seat"}}
]
```

- Reusing a name replaces its rule. `release` removes the rule and its
  displacement. `--dry-run` on `clearance` evaluates a proposed change.
- `objects` and `against` accept exact names or trailing-star prefixes.
  Use comma-separated names on the command line. At each source vertex
  the outermost target intersection along `along` defines the signed gap.
  A negative gap means the source is behind that surface. Misses do not
  contribute. A completely missed target fails the operation.
- Default movement is a rigid translation of the source set, only when
  necessary. `--fit` also pulls it back when the target recedes. Optional
  `--low` and `--high` XYZ bounds limit which vertices drive the fit.
- With positive `--radius`, nearby parts share a smooth displacement
  field in the plane perpendicular to the direction. The radius sets
  grid spacing and fade distance beyond the sample box in mm. Larger
  spacing distributes corrections over a wider area. This mode enforces
  a minimum and cannot be combined with `--fit`.
- `--limit` rejects excessive displacement in mm. Cycles, self-references
  and incompatible final gaps fail without saving the edit.
- Rules evaluate after geometry history, including on cache hits. Edits
  operate on the underlying geometry. Checkpoints store this geometry
  before clearance, preventing cumulative drift. Moving targets are
  resolved first. Independent rules run in declaration order.
- The `clearances` report shows sampled and hit counts, minimum signed
  gap before each rule and after all rules, and maximum movement.
  Verification uses a 0.001 mm tolerance. This is directional vertex
  sampling. It does not guarantee shortest Euclidean distance, triangle
  collision avoidance or clearance outside the selected regions.

## Work with objects

```sh
quadsworth sphere sample.qw insert --center 0,0,39 --radius 12
quadsworth pick sample.qw front:512,512 front:590,500
quadsworth pick sample.qw xyz:0,0,50 --object insert
quadsworth mark sample.qw tip front:512,512 --object insert
quadsworth render sample.qw detail.png --center 0,0,39 --span 36
quadsworth render sample.qw solo.png --only insert --lighting examples/lighting/studio.json
quadsworth export sample.qw assembly.glb
quadsworth export sample.qw insert.glb --only insert
```

- Units are millimeters in the CLI and meters in GLB. +X is right, +Y is
  up and +Z points toward the front camera.
- Each tile is 1024 × 1024. Coordinates start at the tile's upper left.
  A sheet shows `front`, `three`, then `profile`. Other views are `back`,
  `left`, `top` and `under`. Use `--view` for a single tile or `--channel clay`
  to suppress vertex colors.
- Pixel picks return the nearest visible surface and object name. The
  `xyz:` form finds the nearest vertex. For detail or solo renders, pass
  the reported frame as `--center` and `--span` to pick. Use `--object` to
  restrict the search.
- Edits and measurements target `base` by default. In a multi-object
  import use names from `inspect`. Use `--only a,b` for isolated previews
  and exports. Named marks follow vertices. Cutting removes marks on
  deleted vertices.
- `density` changes the starting sphere resolution and replays edits.
  GLB projects retain their imported topology until a geometry edit.

## Geometric constraints

Measure the current mesh, solve the related dimensions in one edit and
verify them with the same measurements. The following example starts on
a fresh sphere of radius 50 mm.

```sh
quadsworth new part.qw --segments 256
quadsworth mark part.qw tip xyz:0,0,50
quadsworth mark part.qw edge xyz:19,0,46
quadsworth mark part.qw rim xyz:35,0,35
quadsworth measure part.qw tip edge
quadsworth solve part.qw --support 40,32,35 --pin rim --mirror \
  '{"at":"tip","z":51}' \
  '{"at":"edge","relative_to":"tip","x":20,"z":-4}' \
  --dry-run --preview trial.png
```

- Remove `--dry-run` to save. The trial reports changed vertex count,
  largest displacement and largest error in mm per solve or profile edit.
  Trials can read existing checkpoints and leave the project and redo
  history intact. The same flag works on `apply`.
- `measure` reports the second vertex minus the first and the straight-line
  distance. Use `--object` and optionally `--to-object` to measure across
  meshes. Marks, pixels and `xyz:` resolve to vertices for these tools.
  A pixel pick alone reports the interpolated surface hit.
- Set any of `x`, `y`, `z` in mm. A relative constraint sets the signed
  difference between two final positions. Either endpoint can move.
  Repeat `--pin` to fix points on all axes. Omitted coordinates are free.
- `--support` specifies the three radii of an ellipsoid around each
  anchor. The solver interpolates a smooth displacement field with compact
  radial basis functions. `--mirror` reflects the field across X = 0.
  Masks attenuate motion. Fully masked vertices stay fixed.
- A solve accepts up to 256 constraints and pins combined. Inconsistent
  requirements or coordinate errors above 0.0001 mm fail the edit.
  Constraints apply at that history step. Later edits may move the same
  points.

## Cross-sections and profiles

```sh
quadsworth section part.qw --along 1,0,0 --normal 0,1,0 \
  --start -25 --end 25 --samples 11
quadsworth profile part.qw --along 1,0,0 --normal 0,1,0 \
  --knot -20,46 --knot 0,48 --knot 20,46 \
  --width 12 --depth 20 --blend 8 --tolerance 0.1 --dry-run
quadsworth apply part.qw examples/profile.json --preview channel.png
```

`section` returns pairs of distance along the section and surface height
above `--origin` (default 0,0,0). The two direction vectors must be
perpendicular. The highest intersection along the normal wins. Gaps
return `null`. Reverse the normal to sample the opposite side.

`profile` fits a cubic curve through ordered distance and height pairs.
It samples the visible surface at 513 stations and moves nearby vertices
along the normal. Width is the lateral half-width, depth limits the
affected layers and blend controls the fade beyond each end, all in mm.
A gap in the sampled span fails the edit. Optional `--tolerance` checks
the measured surface at every knot after fitting. Accuracy depends on
mesh resolution. Use [the channel recipe](examples/profile.json) on a
50 mm sphere with 256 segments.

`solve` and `profile` preserve connectivity and reject collapsed
or locally reversed triangles. They do not detect global self-intersections.
Use narrow support near thin shells or adjacent surfaces.

## Finishing and recipes

A brush uses `--at`, optional repeated `--via` points and `--to`. Targets can
be vertex marks, view pixels or `xyz:X,Y,Z`. Set `--radius` in mm.
`--mirror` reflects across X = 0. Brush reach uses 3D distance.
`--scale 2,0.5,1` doubles the reach along X and halves it along Y.
For smooth, `--iterations 10` runs ten passes with the same footprint.

| Brush | Control |
| --- | --- |
| inflate, crease | Signed `--amount` in mm |
| smooth, mask, unmask | `--amount` from 0 to 1 |
| tint | Linear RGB `--color R,G,B` and opacity `--amount` from 0 to 1 |

`clear` resets one object's mask. `apply` accepts one or more JSON arrays.
A batch is saved only after all edits and any requested preview succeed.
Undo and redo count individual edits. Each entry names one operation.

```json
[
  {"sphere":{"name":"cap","center":[8,0,42],"radius":6,"segments":96}},
  {"paint":{"object":"cap","center":[8,0,48],
    "stops":[[0,[0.8,0.4,0.1]],[6,[0.2,0.1,0.0]]]}},
  {"mirror":{"object":"cap","name":"copy"}},
  {"translate":{"object":"copy","delta":[0,1,0]}},
  {"stroke":{"brush":"smooth","at":"front:512,512","radius":25,"amount":0.5}}
]
```

Paint stops are radius and linear RGB pairs. Optional `striation` takes
frequency, amplitude and seed. `band` bounds its radial extent. Mirroring
copies the mesh with reversed triangle winding.

The `fit` operation cuts a smooth closed XY contour into a mesh facing +Z
and seats the edge against an undeformed sphere. Supply `object`, `target`,
`outline`, `blend` distance and a `profile` of distance and Z offset pairs.
An optional `lower_profile` varies the underside. `relax` controls smoothing.
Set `transition_mm` to scale the profile, border and relaxation transition
widths together (default 1 mm). The signed `seat_offset_mm` places the cut
edge along Z relative to the sphere. The default is flush (0 mm). Scale both
distances with the rest of the recipe when changing units or size.
`border` defines width, upper and lower colors. Mirrored fitting requires
a reflected target. The cut produces an open boundary, not a solid boolean.
Use sufficient mesh density and review the fit from multiple views.

## Import and export limits

Quadsworth reads static, embedded triangle GLBs. It flattens transforms
and imports positions, indices and base or vertex colors. GLB import
omits texture maps, UVs, skins, animations and editable hierarchies.
GLB export generates UVs and textures from layout surface rules.
Project files use schema version 3. Rebuild earlier projects from recipes.

## Contributing and licensing

Karl McClendon maintains Quadsworth. Use [GitHub Issues](https://github.com/karl-mcclendon/quadsworth/issues)
for bugs, feature requests and workflow feedback. Report vulnerabilities
[privately](SECURITY.md).

The maintainer accepts code changes selectively. [Discuss the approach](CONTRIBUTING.md#propose-a-change)
before starting work. Architectural changes are by invitation only.
Documentation fixes can go straight to a pull request.

All features are free. [Optional one-time tips](https://github.com/sponsors/karl-mcclendon?frequency=one-time&amount=20)
support development. The suggested amount is $20 and can be changed.

AI agents assisted with development and examples. [Apache-2.0](LICENSE)
covers the software, documentation and included examples. See
[Licensing](LICENSING.md) and the [publication checklist](docs/PUBLISHING.md).
