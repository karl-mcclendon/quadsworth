# Quadsworth

Quadsworth is a 3D modeling CLI for artists and AI agents. Build meshes
from curves, fit surfaces to measurements and keep parts separated as
you edit. Every project records a replayable history. Commands return
JSON, so an agent can measure the result before making another edit.

[Explore the rocket in 3D](https://quadsworth.mcclendo.net/) ·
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
A project stores a primitive or source path, optional camera and vertex
marks, an edit log and its cursor. Forks have independent histories and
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

For `panel` mapping, `"density_limit": 1.9` requests local UV correction
where linear texel density exceeds that factor in either direction.
Movement is capped at 0.5 mm. Sewn seams and chart breaks are fixed.
Set `"relax_boundary": true` to allow adjustments on unsewn edges.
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

Use `render --pbr` to light the original project on the GPU. Supply the
same `--layout` as export to reuse its UVs, tangents, wear and baked
textures. Without a layout, the renderer uses vertex colors and a matte
finish. The fast `--preview` path and plain `render` keep the original
single-light controls. Supplying a layout, lighting recipe, channel,
size or shadow option selects PBR automatically.

Using the sample project and layout above, render a sheet and inspect
one camera at a time.

```sh
quadsworth render sample.qw studio.png --pbr --layout sample.json \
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
  Default studio depth maps are 2048 per side. Each shadowed light uses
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
a surface normal is available. Only failed rules and unusable measurements
fail the review. With `--fail-on-regression`, failure writes the report
and exits with code 2. Invalid inputs exit with code 1.

- Set `only`, `layout`, `lighting`, `size`, `shadow_size` and `limit` at
  suite level. File paths resolve relative to the suite. Each check needs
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
When comparing to older revisions, material change is unknown. Numeric
checks and regression limits still apply.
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
quadsworth --no-daemon render sample.qw single.png --pbr
```

Project files remain authoritative. PBR requests reuse the GPU device,
unchanged mesh buffers, textures, shadow layers and recent captures.
Plain renders reuse the preview pipeline and last matching PNG.
Inspect `session` for model reuse, timings and cache totals. Per-view
work appears in `pbr.cache`, `appearance.render.cache` or
`renders.<check>.cache`. Times inside the renderer exclude CLI startup.

Use `--no-daemon` for a standalone request. `--no-cache` also bypasses
disk checkpoints. If no connection can be established, the CLI runs
standalone. Once submission starts, a missing reply stops the command.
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
  --c2 --fair 12 --max-shift 0.4 --center 12,0,0 --radii 6,10,10 \
  --local-blend 4 --dry-run --preview seam.png
quadsworth join fixture.qw shell base boss --cell 0.5 --blend 2 \
  --c2 --fair 12 --max-shift 0.4 --center 12,0,0 --radii 6,10,10 \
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
- `--c2` uses a cubic smooth minimum with continuous second derivative
  at the band edges. This applies to the field. The mesh still samples it
  at `cell` resolution. The cubic blend fills less volume at equal width.
- `--fair N` applies up to 512 curvature smoothing passes along the seam.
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
quadsworth render sample.qw solo.png --only insert --light -1,0.4,0.2
quadsworth export sample.qw assembly.glb
quadsworth export sample.qw insert.glb --only insert
```

- Units are millimeters in the CLI and meters in GLB. +X is right, +Y is
  up and +Z points toward the front camera.
- Each tile is 1024 × 1024. Coordinates start at the tile's upper left.
  A sheet shows `front`, `three`, then `profile`. Other views are `back`,
  `left`, `top` and `under`. Use `--view` for a single tile or `--clay` to
  suppress vertex colors.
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

## Finishing and recipe compatibility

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

The interactive `stroke` command retires grab, clay, flatten and pinch.
Existing projects and JSON recipes can still replay them.

`clear` resets one object's mask. `apply` accepts one or more JSON arrays.
A batch is saved only after all edits and any requested preview succeed.
Undo and redo count individual edits. An array can contain ordinary stroke
records or operations such as the following.

```json
[
  {"sphere":{"name":"cap","center":[8,0,42],"radius":6,"segments":96}},
  {"paint":{"object":"cap","center":[8,0,48],
    "stops":[[0,[0.8,0.4,0.1]],[6,[0.2,0.1,0.0]]]}},
  {"mirror":{"object":"cap","name":"copy"}},
  {"translate":{"object":"copy","delta":[0,1,0]}},
  {"brush":"smooth","at":"front:512,512","radius":25,"amount":0.5}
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
edge along Z relative to the sphere. It defaults to −0.02 times
`transition_mm`. Use zero for a flush edge. Scale both distances with the
rest of the recipe when changing units or size.
`border` defines width, upper and lower colors. Mirrored fitting requires
a reflected target. The cut produces an open boundary, not a solid boolean.
Use sufficient mesh density and review the fit from multiple views.

## Import and export limits

Version 2 reads static, embedded triangle GLBs. It flattens transforms
and imports positions, indices and base or vertex colors. GLB import
omits texture maps, UVs, skins, animations and editable hierarchies.
GLB export generates UVs and textures from layout surface rules.
Use a static GLB export to transfer a version 1 project.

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
