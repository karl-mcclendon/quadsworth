# Sculpt and verify local features

Use a continuous surface for a raised edge, recess or branching fold. Start
with enough vertices across the narrowest guide to resolve the shape. An
edit displaces existing vertices and preserves triangle indices, selections
and vertex colors. It does not remesh, weld other objects or prevent
self-intersection.

## Shape a surface

Save this recipe as `dial.json` and run `quadsworth compose dial.qw dial.json`.
The first guide forms a curved rib and the second cuts a shallow depression.

```json
[
  {
    "sphere": {
      "name": "dial", "segments": 256, "radius": 30, "center": [0, 0, 0]
    }
  },
  {
    "relief": {
      "object": "dial",
      "direction": [0, 0, 1],
      "guides": [
        {
          "name": "rim", "depth_mm": 10,
          "points": [[4, -8, 29, 3, 1], [6, 0, 29, 4, 2], [4, 8, 29, 3, 1]]
        },
        {"name": "groove", "points": [[-6, 0, 29, 5, -2]]}
      ]
    }
  }
]
```

- Each control is `[x, y, z, radius, signed_height]` in world millimeters.
  Positive heights move along the normalized direction. A single control
  creates a spot. Two or more trace a cubic path. Set `closed` to true for
  a loop with at least three controls, omitting the duplicate endpoint.
- Radius is measured perpendicular to the direction. The influence fades
  smoothly to zero at that radius. Nearby curve samples blend by projected
  arc length and proximity. Curve heights are approximate. Separate guides
  add their contributions on the same input surface.
- Only front-facing vertices move. The effect fades near grazing angles
  and respects vertex masks. Use `depth_mm` to limit the effect on stacked
  surfaces. Full influence extends to half this axial distance on either
  side of the guide, then falls to zero at the specified distance.
- A guide that affects no vertices fails the edit. Check the direction,
  resolution, mask and depth range. Use `diagnose` to check local bends
  and verify intersections separately.

## Review in isolation

Register a reference with a known camera. For this example use a 128 px
square front image at 0.5625 mm per pixel centered at (64, 64).

```sh
quadsworth reference add ref.qref front drawing.png --origin 64,64 --scale 0.5625
quadsworth review dial.qw --suite local.json --out first > before.json
quadsworth review revised.qw --suite local.json --out second \
  --baseline before.json --fail-on-regression > after.json
```

Save the following review suite as `local.json` beside the reference book.

```json
{
  "version": 1,
  "only": ["dial"],
  "isolate": {
    "target": "dial", "direction": [0, 0, 1],
    "center_mm": [0, 0, 29], "span_mm": 36,
    "angle_deg": 52, "min_visible_px": 100
  },
  "landmarks": {
    "face": {
      "book": "ref.qref", "view": "front",
      "objects": ["dial"], "radius_px": 1,
      "points": {"groove": [54, 64], "rim": [74, 64]},
      "relations": {
        "step": {"from": "groove", "to": "rim",
                 "min_mm": 2, "max_mm": 5, "same_object": true}
      }
    }
  }
}
```

The suite selects geometry with `only`. Include nearby supports to check
attachment, then run a separate assembled review for occlusion. The
`isolate` field generates three checks and writes `isolated-clay.png` under
`--out`. Read left to right as negative yaw, direct and positive yaw.
Optional `up` sets the rotation axis after projection onto the image
plane. Each view must show at least `min_visible_px` target pixels. The
defaults are 52 degrees and 32 pixels. Additional named checks can run
in the same suite.

Landmarks use original image pixels and the registered camera, independent
of the clay cameras. The artist supplies the names, locations and depth
limits. An image alone does not establish physical depth. More than half
the samples in each disc must hit the selected surface. Hidden, excluded
and absent samples count against coverage. Each visible landmark reports
median camera depth, a world position and a reusable surface region.

The signed depth difference is the depth at `to` minus depth at `from`.
Positive values are closer to the camera. `correction_mm` gives the signed
adjustment to the second depth with the first held fixed. Optional
`same_object` requires both measurements to hit the same named mesh.
Check the ranked failures and the clay sheet together. Missing landmarks,
out-of-range relationships and insufficient visibility fail the review.
Keep camera, selection, book and landmark definitions fixed across comparisons.
