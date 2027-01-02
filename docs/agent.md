# Agent protocol

Use `quadsworth describe` to match a geometric goal to available inputs.
The same index is available through `quadsworth docs capabilities`.
`edits_by_intent` groups edits by outcome. `measurements` maps each quantity
to input requirements, evidence fields and the relevant command or metric.
`consumers` identifies where a result or constraint can be reused.

Use `quadsworth describe <edit>` for an edit schema and
`quadsworth describe --metric <metric>` for a single goal schema shared by
`verify`, `require` and `search`. Use `describe contacts`, `describe coverage`,
`describe review` and `describe layout` for the corresponding input files.
`docs recipes` covers the repository's JavaScript helpers.

The input to `apply` or `compose` is
an ordered array of edits. Each argument can be a path, inline JSON or
`-` for standard input. Use stdin at most once.

## Edit one revision

This example uses a 10 mm sphere and a target surface depth. Save the
array as `raise.json`.

```json
[
  {
    "field": {
      "selection": {"object":"base","center_mm":[0,0,10],"radius_mm":5},
      "max_shift_mm": 0.2,
      "grid": {"u":[1,0,0],"v":[0,1,0],"samples":[[0.1,0.1],[0.1,0.1]]}
    }
  },
  {
    "search": {
      "selection": {"object":"base","center_mm":[0,0,10],"radius_mm":5},
      "max_shift_mm": 0.4,
      "candidates": 9,
      "require_improvement": true,
      "goals": [{
        "name":"depth",
        "measure":{"depth_error_mm":{
          "objects":["base"],"points_mm":[[0,0,10.5]],"direction":[0,0,1]
        }},
        "max":0.001
      }]
    }
  },
  {
    "require": {
      "name":"depth tolerance",
      "measure":{"depth_error_mm":{
        "objects":["base"],"points_mm":[[0,0,10.5]],"direction":[0,0,1]
      }},
      "max":0.08,
      "hard":true
    }
  }
]
```

```sh
quadsworth new sample.qw --radius 10 --segments 48
rev=$(quadsworth inspect sample.qw | jq -r .revision)
quadsworth query sample.qw --if-revision "$rev" \
  '{"selection":{"object":"base","center_mm":[0,0,10],"radius_mm":5}}'
quadsworth apply sample.qw raise.json --grouped \
  --if-revision "$rev" --dry-run > preview.json
jq '{candidate_revision,unmet,requirements}' preview.json
```

Inspect the result before committing. A successful preview can have
unmet optimization targets. Inspect `deformations` for per-step shape
reports and `requirements` for the final state. Use `--preview sheet.png`
for a rendered preview.

```sh
quadsworth apply sample.qw raise.json --grouped --if-revision "$rev" > saved.json
saved=$(jq -r .revision saved.json)
test "$saved" = "$(jq -r .candidate_revision preview.json)"
quadsworth verify sample.qw --if-revision "$saved" --details
```

Writers serialize per project. A stale `--if-revision` returns a
`revision_conflict` with the expected and actual hashes. Inspect the
changed model and repeat the preview before retrying. Keep recipe contents
and grouping identical between preview and commit. Each recipe submitted
with `--grouped` is one undo step. Groups cannot nest. Recipe parse errors
include the input and JSON path on stderr.

## Reuse a selection

Use `describe query` for the request schema. A selection can be a world
sphere, a named landmark with a radius, or a surface anchor. For example,
use `{"object":"base","landmark":"tip","radius_mm":5}` after marking
`tip`. Use `{"unmark":{"object":"base","name":"tip"}}` to release it
before a topology change that discards landmarks.

Pass a finding's selection or a viewer region into `query`. Save
`query.selection`, `query.center_mm` and `query.normal`. The selection
can be used directly by `field` and `search`. Use `expand_mm` on the query
to adjust its radius. After a topology change, supply the original anchor
and a `reproject` object with the saved center as `from_mm`, the saved
`normal`, a `max_distance_mm` and a `min_normal_dot`. Inspect
`query.reprojection` before adopting the returned anchor.

Wrap a point selection in `connected` to measure influence along mesh
edges. Add `boundaries` beside `connected` to block propagation. Spatial
boundaries also stop edges that pass through them. Supply separate
selections for mirrored patches. Use `protect` on `field`, `search`,
`solve`, `relief` and `fit_curves` to hold selected vertices fixed.

Use `query` with `capture` to project an arc-length sampled path onto the
inspected mesh. Limit the projection with `max_distance_mm`. Use the
returned `selection` to protect the attachment and its `band` as the
input to `drift_mm` or `normal_drift_deg`. For a whole patch, set
`capture_vertices` on a selection query and save `query.band`. Both
metrics measure peak change in world space. Use denser independent
samples for validation. Recapture after topology changes.

## Measure sections and fit curves

`section` reports the full intersection with the plane through `origin`
spanned by `along` and `normal`. Each contour lists ordered coordinates,
signed turns and signed curvature. The range and sample count control
the scans and visible heights. Scan intervals run from low to high
along `normal`. Avoid tangencies and coplanar cuts for wall and gap
measurements. Check `ambiguous` before using an interval.

Use a `section` goal to constrain individual intervals, floor depth
relative to a chosen rim, lateral return between two heights, or
deviation from a target contour. The deviation samples both polylines
against the opposite segments. Check the contour index and sample
spacing against the smallest feature.

Use the same constraint in `fit_curves.constraints` and a `curve_error`
goal with an outer maximum of zero. This constraint bounds the gap
between two surfaces at 101 stations.

```json
{
  "surface": {"object": "upper"},
  "against": {"object": "lower"},
  "direction": [0, 0, 1],
  "path": {"points_mm": [[-10, 0, 0], [10, 0, 0]], "samples": 101},
  "quantity": "height_mm",
  "min": 0,
  "max": 0.05
}
```

Layer zero is the highest hit along the direction. Filter hits with a
surface selection or choose different layers on the same object.
Omit `against` for offsets from the supplied path. Use scalar limits or
one value per measurement. For a taper, combine height bounds with a
slope range and an `end_slope` tolerance. Signed curvature measures the
height graph over path distance. Use several paths to constrain a patch.

Each fit moves one object along a shared projection axis. The solver
projects limit violations onto triangle vertices, spreads displacements
over adjacent free vertices and remeasures the result. Movement is
bounded by `max_shift_mm` times the selection weight. Inspect `unmet`,
the worst station and the longest run outside tolerance. Set
`require_limits` to reject partial fits. Sample again between stations
and check neighboring geometry independently.

## Generate and refine

- `parametric` builds a sampled surface or swept curve from expressions.
  Use normalized `u` and `v`, `tau`, named parameters, numbers, `add`,
  `mul`, `sin` and `cos`. A surface with
  `"xyz":["u","v",{"mul":["u","v"]}]` samples a bilinear patch.
- `field` sums a Catmull–Rom grid and Gaussian lobes. Grid columns follow
  `u`, rows follow `v`. Each axis spans minus to plus the selection radius.
  Lobes specify `center_mm`, `radii_mm` and `amplitude`. Displacement
  follows surface normals or a supplied `direction`. Supplying `color`
  uses the field as a blend weight in [0,1]. Set `max_shift_mm` to zero
  for color. Inspect clamped and tinted vertex counts.
- Both `field` and `search` respect masks and a `protect` array of
  selections on the object. `mirror_x` reflects the active area. Specify
  protected regions on both sides where needed.
- `search` evaluates up to 128 candidates. Each round tries smoothing,
  both normal directions and both signs of up to 16 supplied directions.
  Step size halves between rounds. The original geometry bounds total
  movement. The best feasible geometry can remain unchanged unless
  `require_improvement` is true. Inspect `trials`, `winner` and the
  before and after measurements in the shape report.
- Only the goals in a search score its trials. Hard failures disqualify
  candidates. Loss sums weighted squared distances outside the limits.
  Set weights for the units involved. Search checks the edited mesh for
  self-intersections. Specify crossing goals for neighboring objects.
  `shadow_fraction` measures blocked light rays across a projected disk.
  Use identical sampling, light and view settings to compare revisions.
  Check the shaded result separately.

## Enforce and verify

`require` stores a named goal in history. Hard requirements block a write
when the final model violates them. Soft requirements remain visible.
Use `{"drop_goal":{"name":"depth tolerance"}}` to remove a requirement.
Account for deferred operations such as routes and clearances when
comparing intermediate measurements with final requirements.

`verify` checks topology, self-intersections and active goals. Use
`self_intersections` to count crossing triangle pairs on selected objects.
The detector tests transverse intersections between triangles without
shared vertices. Touching, coplanar overlap and containment are outside
its scope. Mesh deformation rejects new or extended crossings and allows
existing defects to shrink. Check separate objects with `crossing_pairs`.

Verification automatically reads
`sample.qw/verify.json` if present. Use `--suite plan.json` to select a
different plan. Paths are relative to the plan. Keep this external file
with the asset and add it explicitly to forks that need the same checks.

```json
{
  "closed": true,
  "checks": [{
    "name":"triangle budget",
    "measure":{"triangles":{"objects":["*"]}},
    "max":5000
  }]
}
```

See `describe verify` for the full schema. Add `materials` for a layout,
`contacts` for a relations file, named `reviews` and a `coverage` task
with suite and optional baseline paths, or `reference` with `book`,
`baseline` and `max_iou_drop`. A failed check returns status 2. Inspect
`failures` and use `--details` for evidence including unmeasured checks.

## Moving to format 5

Use `apply` with edit arrays for `sphere`, `stroke`, `mark`, `clear`,
`density`, `join`, `clearance`, `release`, `profile` and `solve`.
Use `transform` with unit scale for translation. Convert older projects
explicitly with `quadsworth migrate old.qw new.qw`. Replace retired
inflate and crease strokes manually before migration.
