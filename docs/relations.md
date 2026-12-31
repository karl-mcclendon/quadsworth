# Contact checks

Run `quadsworth contacts scene.qw --suite contacts.json --fail-on-violation` to check a finished model. Supply the same suite as a `relations` edit to check it on rebuild after derived meshes have resolved. The checks measure geometry without moving it.

```json
{
  "checks": [
    {"name":"clearance","objects":["shaft"],"against":["cover"],"mode":"separate","min_mm":0.4},
    {"name":"seat","objects":["feet*"],"against":["floor"],"mode":"touch","max_mm":0.2},
    {"name":"gasket","objects":["ring"],"against":["lid"],"mode":"compress","min_mm":-0.8,"max_mm":-0.1},
    {"name":"inserts","objects":["rivet*"],"against":["mount"],"mode":"overlap","min_mm":-2,"max_crossings":200}
  ]
}
```

Use unique check names and disjoint sets of exact names or trailing `*` prefix matches. A missing pattern fails the check. Each object is measured against the full target set. The smallest signed gap must fall in the inclusive interval. A minimum therefore applies to every pair while a maximum requires at least one nearby target. Use separate checks when multiple specific contacts are required.

| Mode | Minimum (mm) | Maximum (mm) | Additional condition |
| --- | --- | --- | --- |
| separate | 0 by default | unbounded by default | Disallows transverse crossings |
| touch | 0 by default | 0.5 by default | A negative minimum explicitly permits shallow intrusion |
| compress | required, negative | 0 by default | Set a negative maximum to require measured intrusion |
| overlap | required, negative | 0 by default | Requires measured intrusion or transverse crossing |

`max_crossings` limits transverse triangle pairs per source across all targets. Triangle counts depend on tessellation. Complete enclosure in either direction fails unless `allow_containment` is true and the interval also passes. Coincident solids fail. Separate and touch with a nonnegative minimum reject crossings even when the measured gap is zero.

## Reading results

Each check reports the selected source count, missing patterns, per-object results and a worst violation. A positive `delta_mm` requests more separation and a negative value requests a smaller gap. `point_mm` and `target_mm` identify the witness on each surface. See `crossing_pairs` for intersecting target names, sample positions and bounds. A topological violation can have zero distance delta.

The evaluator checks both directions using vertex-to-triangle proximity, interior edge-to-edge distances and transverse intersections. A closed target uses ray parity to sign distances at vertices and triangle centroids, independent of winding. An open target has no defined inside. Grazing contact and coplanar sheets do not count as transverse crossings. Distance tolerance is 0.00001 mm.

Negative gaps estimate the deepest sampled surface intrusion. They do not give the displacement needed to resolve a collision. A narrow intersection can fall between samples and register a crossing without negative depth. Use a negative maximum to require sampled depth and a crossing limit to constrain such cases. Audit for nonmanifold and self-intersecting inputs before using enclosure results.
