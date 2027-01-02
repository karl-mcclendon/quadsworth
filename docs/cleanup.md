# Editing a reduced mesh

Use the high-resolution project as the surface reference. Work on a separate
editable target. Inspect only relevant objects on a large project.

```sh
quadsworth cleanup source.qw game.qw --objects sleeve,rail > inspection.json
quadsworth cleanup source.qw game.qw --plan edit.json > trial.json
quadsworth cleanup source.qw game.qw revised.qw --plan edit.json --target 12000 --strict
```

An inspection ranks objects by inward shading corners. Compare the source
and target Euler characteristics, boundary loops, render vertex counts,
self-intersections and wall probes. Probe lengths measure the next hit
along an inward face normal in the same object. These are sampled chord
lengths and can include a cavity. Check the hit and sample counts.
A finding's `region` can go directly into a relaxation or patch edit.
Inspect `strip` for detected ordered loops, paired layers and row coordinates.

A plan contains an ordered array of edits. Copy the inspection's
`source_revision` and `target_revision` into the plan to reject stale work.
The output records both revisions, the plan and resolved geometry in one
undoable edit. The report exposes previous active recipes under `history`.
Try alternatives against the same revision. An omitted output runs the
same checks without saving.

```json
{
  "edits": [
    {
      "object": "sleeve",
      "strip": {"rows": 32, "thickness_mm": 1.2},
      "fit": {"supports": ["core"], "gap_mm": 0.4, "max_move_mm": 8},
      "finish": {"crease_deg": 50, "area_weight": 0.35}
    },
    {
      "object": "rail",
      "strip": {"rows": 48, "section": [1.5, 5.5, 9.5, 13.5]},
      "finish": {"crease_deg": 65, "area_weight": 0.5}
    }
  ]
}
```

## Reconstruction

- A full `strip` takes positions from the source. It requires an ordered
  periodic sweep or an ordered, thickened cylindrical sheet. It detects
  both by connectivity. A paired sheet defaults to four rails across its
  outside, rim, inside and opposite rim. A sweep retains all section points
  unless given an increasing list of fractional section indices.
- The closed strip costs twice the row count times the section point count
  in triangles. Rows prioritize deviations from straight segments.
  `uniform: true` samples at equal intervals in source row coordinates.
- For a local strip edit, supply `span: [4, 12]` on an already structured
  **target**. The given row count replaces the eight intervals between the
  fixed rows. Omit `section` to maintain connectivity. Increasing or
  reducing the interval count inserts or dissolves loops.
- `offset_mm` moves the first half of a paired section outward.
  `thickness_mm` sets the distance to the second half in reverse order.
  Paired wall diagonals align across the thickness. Keep the two layers in
  matching order. Inspect contacts after any change.
- `fit` moves wall pairs together toward the specified supports on the input
  target. It checks samples inside the triangles as well as vertices.
  `max_move_mm` limits the displacement and search range. It can leave
  gaps or crossings. Use a contact suite for acceptance.
- `patch` replaces a disk on an unstructured target. It selects the
  connected triangle centroids inside the region nearest its center.
  The single boundary must have an even edge count. The boundary vertex
  nearest `corner_mm` starts the first side in face winding order.
  Opposite sides have equal edge counts. Rows equal half the perimeter
  edge count minus `columns`. Interior samples use transfinite interpolation
  projected onto aligned source faces. Folded grids, projection failures
  and removal of masked or marked vertices stop the edit.
- `remove_triangles` takes an even number from the specified object using
  constrained collapses. It can break strip order. Use a separate donor
  if the strip will need further row edits.

```json
{
  "edits": [
    {
      "object": "housing",
      "patch": {
        "region": {"center_mm": [0, 0, 8], "radius_mm": 10},
        "corner_mm": [-6, -6, 8],
        "columns": 5,
        "max_snap_mm": 2
      }
    },
    {
      "object": "housing",
      "relax": {
        "region": {"center_mm": [0, 0, 8], "radius_mm": 7},
        "iterations": 3,
        "strength": 0.4,
        "max_move_mm": 1,
        "offset_mm": 0
      }
    }
  ]
}
```

Relaxation redistributes vertices in the tangent plane, then projects to
oriented source triangles within the movement limit. Open borders, marks
and masks stay fixed. Edits within one operation run in reconstruction,
fit, reduction, relaxation and shading order.

## Shading and projection

`finish` defines connected smoothing groups by dihedral angle. Corner angles
weight normals, with an additional area exponent from 0 to 1. Optional
`center_mm` and `radius_mm` limit the finish to a sphere. A new finish
replaces the object's previous rule. Splits occur on render vertices.
The editable mesh stays welded. Repack the atlas when `repack` is true.

In a bake plan use `sources` and `details` to isolate contributing objects.
Local rules accept `face_blend` from 0 for shading directions to 1 for
triangle normals, or a fixed world-space `direction`. These control
projection independently of the exported tangent frame.
`detail_angle_deg` sets a stricter maximum transfer angle up to 81 degrees.
Grazing hits search the same detail and material nearby for a compatible
normal while retaining the original color and surface channels. Compare
`details`, `detail_reoriented`, `detail_conflicts` and exposed rejections.

## Acceptance

`--target` requires an exact triangle count. `--max-error-mm` limits sampled
target-to-source distance on edited objects. This one-way sample can miss extrema. `--strict` rejects increases in self-crossings,
inward corners and boundary edges, failed `--contacts` or `--poses` suites,
and pose regressions. Supply those suites explicitly. Check changes to
silhouettes, reference alignment, attachments, seams and the baked result
before accepting a candidate.
