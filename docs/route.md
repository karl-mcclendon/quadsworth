# Surface routes

A `route` follows the outer envelope of named supports. Use it for a band,
a cord, or a path that carries an assembly. Distances use millimeters.

This recipe wraps a closed band around a sphere. Supply each anchor once.
The last section connects directly to the first section using shared vertices.

```json
[
  {"sphere":{"name":"core","center":[0,0,0],"radius":50,"segments":64,
             "color":[0.16,0.27,0.42]}},
  {"route":{
    "name":"rim","supports":["core"],"steps":16,"smooth":2,"closed":true,
    "anchors":[
      {"point_mm":[50,0,0],"outward":[1,0,0]},
      {"point_mm":[0,0,50],"outward":[0,0,1]},
      {"point_mm":[-50,0,0],"outward":[-1,0,0]},
      {"point_mm":[0,0,-50],"outward":[0,0,-1]}
    ],
    "offset_mm":0.25,"width_mm":9,"thickness_mm":2,"color":[0.61,0.31,0.1]
  }}
]
```

## Projection and fit

- List exact object names in `supports`. Each anchor defines a line through
  `point_mm` in the direction `outward`. The result uses the furthest hit
  along that direction across all supports. An anchor may start inside or
  outside the mesh. Omit unrelated surfaces that could hide the intended hit.
- `steps` sets subdivisions per anchor interval, from 1 to 256. Positions
  follow a cubic curve. Direction vectors interpolate between normalized
  endpoints. Use intermediate directions around bends. Adjacent opposite
  directions and coincident anchors are invalid. A missed center sample
  rejects the operation with the sample and anchor index.
- `smooth` applies 0 to 128 averaging passes to positions and normals,
  followed by smoothing of outward lifts. Open endpoints stay fixed during
  smoothing. The default is 0. Closed routes use periodic neighbors throughout.
- `offset_mm` sets the gap below the inner face, default 0. An anchor may
  add a local `offset_mm`, interpolated linearly. Negative values allow
  embedding. Nine rays across each section estimate the required lift.
  Neighboring high points can lift a low section during smoothing. This is
  sampled support. Use `crossings` to check the finished mesh for narrow
  features, tight turns and contact between sample stations.

## Sections and attachments

Choose `width_mm` and `thickness_mm` for a rectangular band with rounded
edges or `radius_mm` for a circular cord. `segments` defaults to 16 and
accepts 8 to 256. Bands require a multiple of four. The default open path
needs at least two anchors and has capped ends. A closed path requires
three or more anchors.

The assembly origin is the section center, halfway through its thickness.
Local +Z points outward. Local +X follows the width, computed as outward
cross travel, and local +Y points against travel. Arrange support edits
before their dependent routes and assemblies. Quadsworth rebuilds derived
geometry from the supports when they change.
