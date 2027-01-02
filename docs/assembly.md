# Place assemblies along a route

Use an `assembly` edit after a `route` edit. For example, add these two
parts at each of six stations on a route named `rail`.

```json
[
  {"assembly":{
    "name":"stud",
    "route":"rail",
    "count":6,
    "start_mm":5,
    "end_mm":5,
    "offset_mm":[0,0,1],
    "rotation_deg":0,
    "prototype":[
      {"sweep":{
        "name":"stem","path":[[0,0,-1,0.8,0.8],[0,0,1,0.8,0.8]],
        "segments":16,"steps":1,"up":[0,1,0],"color":[0.1,0.15,0.2]
      }},
      {"sphere":{
        "name":"cap","center":[0,0,1],"radius":1.2,
        "segments":16,"color":[0.55,0.43,0.31]
      }}
    ]
  }}
]
```

The prototype runs once in an isolated local coordinate system.
Use named `loft`, `sweep`, `stitch` and `sphere` edits, followed as needed
by `mirror`, `relief`, `transform`, `remap` or `tint`. These edits can refer only
to objects already created in the prototype. Groups, nested assemblies
and other operations are rejected.

## Orientation

The origin is the center of the route cross section. X follows its
width axis. Z points outward. Y is Z cross X, opposite the direction of
travel. Each copy rotates around local Z by `rotation_deg` before the
translation `offset_mm` along the original local axes. Both default to
zero. Use a Z offset of half the route thickness to place the prototype
origin on the outer face of a flat strip.

## Placement

Distances follow the sampled centerline in millimeters. Positions use
linear interpolation within a segment. Orientation uses spherical
interpolation between its endpoint frames. The closing segment counts
towards the length of a closed path.

Choose exactly one distribution.

- `count` spaces copies evenly between the usable endpoints. One copy
  goes at the midpoint. On a closed path without margins the first copy
  sits at the seam, and the final interval closes the loop.
- `spacing_mm` places the first copy at the usable start and advances by
  the exact pitch while within the interval. On a closed path without
  margins the seam receives one copy. The last gap may be shorter than
  the pitch.

Nonnegative `start_mm` and `end_mm` reserve distances at either end.
Both default to zero. Trimming either end of a closed path treats it as
an open interval with both endpoints available. Check neighboring parts
for overlap. Each assembly can generate up to 65,536 objects and
16 million vertices.

## Names and replay

Each name combines the assembly name, local part name and zero-based
station index padded to at least four digits. The first two caps above
are `stud_cap_0000` and `stud_cap_0001`. Use `stud_cap_*` to assign a
material across stations. Duplicate names fail the operation.

Routes and assemblies regenerate after base edits and clearances.
Keep edits to the local parts in the prototype and edit the route to
change placement.
