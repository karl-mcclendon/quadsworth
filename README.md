# Quadsworth

Quadsworth is a 3D modeling CLI for artists and AI agents. Build meshes
from curves, fit surfaces to measurements and keep parts separated as
you edit. Every project records a replayable history. Commands return
JSON, so an agent can measure the result before making another edit.

[Explore the rocket in 3D](https://www.unremarkablegames.com/quadsworth/) ·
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
Otherwise it uses Cargo on PATH. Only previews require a GPU.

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

## Joining closed surfaces

```sh
quadsworth new fixture.qw --radius 14 --segments 128
quadsworth sphere fixture.qw boss --center 16,0,0 --radius 8
quadsworth join fixture.qw shell base boss --cell 0.5 --blend 2 \
  --dry-run --preview seam.png
quadsworth join fixture.qw shell base boss --cell 0.5 --blend 2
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
- Open surfaces, marked meshes and disconnected results are rejected.
  Make new vertex marks after joining. Review narrow slots and thin
  features, which can close or disappear. Keep pieces separate if they
  need distinct materials or sharp intersections.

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
`border` defines width, upper and lower colors. Mirrored fitting requires
a reflected target. The cut produces an open boundary, not a solid boolean.
Use sufficient mesh density and review the fit from multiple views.

## Import and export limits

Version 2 reads static, embedded triangle GLBs. It flattens transforms
and imports positions, indices and base or vertex colors. Texture maps,
UVs, skins, animations and editable hierarchies are outside this format.
Use a static GLB export to transfer a version 1 project.

## Contributing and licensing

Unremarkable Games maintains Quadsworth. Use [GitHub Issues](https://github.com/unremarkablegames/quadsworth/issues)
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
