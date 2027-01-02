# Volume sculpting, curvature and multi-view fitting

[The mount](../examples/shape.json) is an ordered recipe in millimeters.
Run it in the repository root. Split the first edit from the finishing
operations to inspect the fit before accepting it.

```sh
jq '.[0:1]' examples/shape.json > solid.json
jq '.[1:]' examples/shape.json > fit.json
quadsworth compose part.qw solid.json
quadsworth apply part.qw fit.json --dry-run --preview fitted.png
quadsworth apply part.qw fit.json
quadsworth audit part.qw
```

Inspect `deformations` in the dry run. Each transaction has
`shape_reports` with the starting and final measurements. Inspect the
original problem view, a grazing angle, the underside, and a view with
different lighting. Preserve a baseline and verify after assembly.

## Volume

`volume` creates a named solid from ordered `forms`. The first form must
use `mode: "add"`. Use `"cut"` for a recess, tunnel or undercut. A cut must
reach the exterior. The final solid must have one connected closed surface.
A form that changes no sample's occupancy is rejected.

Each form uses a world-space `center` and three positive `radii` for an
ellipsoid. Optional `rotation_deg` uses intrinsic XYZ Euler angles. An
optional world-space `end` sweeps that ellipsoid along a straight segment.
`blend` smooths the union or difference using an approximate distance field.
Zero gives a sharp transition at the sampling resolution. Linear RGB
`color` on a form overrides the volume color, including on cut walls.

Use several cells across the thinnest wall. Each radius must be at least
one `cell`. Limits are 256 forms, 24 million grid samples and 500 million
field evaluations. Build small features independently and fuse them with
`join` with `localized` enabled. To recess an existing detailed surface, build a cutter
and use `join` with `localized` and `subtract` enabled. Each cutter must cross along one
closed loop. Inspect any thin walls and check the result from inside the
opening.

## Blend

`blend` moves points on one `object` inside the ellipsoid given by `center`
and `radii`. The inner half has full strength. The outer half fades to
zero. `max_shift` bounds total movement in mm. Masks and optional
`protect` regions restrict motion. Each protected ellipsoid has a fixed
inner half and a smooth transition to its outer edge.

`max_curvature` limits the magnitude of a discrete mean curvature estimate.
`max_jump` limits the difference between adjacent estimates. Both are in
inverse mm. The estimator uses normal displacement to neighboring vertices
divided by their squared distances. Uneven sampling affects these values.

Each iteration tests smaller normal displacements until the mean squared
constraint excess decreases without turning faces. The solver stops at
convergence, a stalled step or the requested `passes` (1–512). Inspect
`limits_met`, the peak measurements and their world coordinates. Set
`require_limits` to true to reject a partial solution.

## Optimize

`optimize` fits one mesh to sparse orthographic targets in 2–16 different
view directions. Use 1–32 named controls with a `center`, `radii` and
`offset` vector. Each solved coefficient spans −1 to +1 times its offset.
Overlapping controls add. `mirror_x` reflects a control and its offset
across X = 0. Masks and `protect` work as for `blend`.

- `direction` points toward the camera. All probe positions are world
  coordinates. Specify at least one outline point and one shading sample.
- `outline` measures the outermost projected triangle crossing on the
  scanline through each target. `outline_axis` points outward and is
  projected into the camera plane. A side view along X can use +Z to
  measure the leading contour at each target height.
- At each `samples[].at`, `depth: true` fits the frontmost surface along
  the view direction to the target point. `shade` fits diffuse brightness
  in [0,1] from the interpolated normal and the view's `light` direction.
  `shadow: true` also tests obstruction by this mesh along the light ray.
  This score excludes material, indirect lighting and other objects.
- Loss sums per-view mean squared errors weighted by `outline_weight`
  (default 1), `depth_weight` (1) and `shade_weight` (4), plus positive
  `curvature_weight` times the mean squared curvature jump over the
  control region. Balance the weights against the object's scale.
- Coordinate search tries both signs and halves its step each pass (1–16).
  Missing starting targets are errors. Candidates losing a sample or
  inverting a triangle are rejected. A final self-crossing fails the edit.
  The optimizer may keep the original shape. Inspect the solved `weights`,
  total loss and each view's signed peak residual and location. A lower
  combined score can still leave individual targets worse.

Use registered references to derive targets. Keep the same camera and light
for comparison, and use separate rendered checks for color, material and
occlusion by the rest of the assembly.
