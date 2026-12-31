# Shells

The `shell` edit welds matching boundaries, optionally drapes the joined
surface, and builds thickness along the resulting normals. Coordinates,
offsets, thickness, and welding tolerances are in millimeters.

## Hollow sleeve

Use closed rows to wrap around an axis. Thickness joins the inner and
outer skins around each exposed boundary, leaving the bore open.

```json
[
  {
    "shell": {
      "name": "sleeve",
      "color": [0.16, 0.32, 0.51],
      "thickness_mm": 1.5,
      "patches": [
        {
          "closed": true,
          "around": 8,
          "rows": [
            [[20, 0, 0], [0, 20, 0], [-20, 0, 0], [0, -20, 0]],
            [[18, 0, 35], [0, 18, 35], [-18, 0, 35], [0, -18, 35]]
          ]
        }
      ]
    }
  }
]
```

## Patch layout

Each patch supplies either rectangular `rows` using loft winding, or
`points` and zero-based `triangles`. Use `flip` to reverse winding.
For open grids the default normal follows the row direction crossed
with the column direction. A closed grid swaps the order.
Rows support `steps` along the patch and `around` across it, both 1–256
with default 1. Use `closed: true` to wrap columns without duplicating
the first point.

Shared edges need matching vertex counts, positions and opposite winding.
A boundary vertex within `weld_mm` (default 0.001) of a previous patch's
boundary inherits the first position. Use zero for exact matching. The
operation rejects ambiguous matches, invalid indices, degenerate faces,
duplicate faces and nonmanifold fans. Check for unintended open seams
with `audit` on a zero-thickness copy before adding rims. Limits are
4,096 patches, one million sampled vertices and two million triangles
before thickening.

## Drape and clearance

Omit `solver` for static geometry. Supplying it enables stretch, bending
and gravity on the welded surface. Each patch can provide `pins` as
local sampled vertex indices before welding. Grid indices run across
columns first. Pinning either side fixes a shared vertex.

```json
[
  {
    "shell": {
      "name": "flap",
      "patches": [
        {
          "rows": [
            [[0, 0, 0], [20, 0, 0]],
            [[0, 0, 20], [20, 0, 20]]
          ],
          "flip": true,
          "steps": 6,
          "around": 6,
          "pins": [0, 1, 2, 3, 4, 5, 6]
        }
      ],
      "solver": {
        "steps": 150,
        "dt": 0.002,
        "iterations": 12,
        "relax": 12,
        "damping": 36,
        "max_error": 0.1,
        "max_speed": 1
      },
      "offset_mm": 0.5,
      "thickness_mm": 1
    }
  }
]
```

The solver accepts settle's `gravity`, `dt`, `steps`, `iterations`, `ramp`,
`relax`, `damping`, `density`, `stretch`, `bend`, `memory`, `contacts`, `obstacles`,
`max_error`, `max_penetration` and `max_speed`. Mesh obstacles reference existing scene
objects, for example `"obstacles": [{"objects": ["support"], "gap": 2}]`.

Use `apply --dry-run` to inspect the simulation report before saving.
Inspect `max_strain`, `max_error_mm` and `max_speed_mm_s`. Set tolerances
for the feature size and expected motion. For unstable narrow triangles,
try a smaller time step or increase bending compliance with `bend`.

The solver checks clearance on the welded sheet. Then `offset_mm` moves
the outer surface along the normals and `thickness_mm` extends inward.
Both default to zero. Allow for the inner skin in the solver gap and
check final clearance with `contacts` and `crossings`. Large offsets and tight bends
can produce self-intersections.
