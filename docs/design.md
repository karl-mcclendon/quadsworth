# Design studies

Use the [Node module](../tools/design.mjs) to vary the inputs of complete
recipes and compare different constructions under the same measurements.
Build the project with `./dev build --release --locked`. The prototype uses
Node 20 or later, the local release CLI and no npm packages.

## Geometry in recipes

Define a frame once for construction and measurement. Use a profile for
cross sections and any details that follow them. For example, this canopy
has two surfaces that share a ridge. Changing one curve updates both.

Save the program in the repository root, run it with Node and run
`quadsworth compose canopy.qw canopy.json`.

```js
import { model } from './tools/recipe.mjs'

const m = model('canopy')
const a = [0, 0, 0], b = [10, 0, 4], c = [20, 0, 0]
const d = [0, 18, 0], e = [10, 18, 4], f = [20, 18, 0]
const curves = {
  left: [a, d], right: [c, f], ridge: [b, [10, 9, 6], e],
  frontL: [a, b], rearL: [d, e],
  frontR: [b, c], rearR: [e, f]
}
const top = m.stitch('top', '#42604b', [
  { name: 'west', sides: ['frontL', 'rearL', 'left', 'ridge'] },
  { name: 'east', sides: ['frontR', 'rearR', 'ridge', 'right'] }
], { curves, edge_mm: 1, weld_mm: 0.001, closed: false })
m.remap([top], [0, 1, 0], [[0, 0], [9, 9], [18, 21]], { max_shift_mm: 3 })
m.save()
```

### Coordinates and sections

Import the geometry functions from `tools/recipe.mjs`. Pass the chosen
frame to `model(prefix, {frame})`.

- `referenceFrame(book[view].camera)` accepts an orthographic reference.
  Coordinates are image x, image y and depth in pixel units toward the
  camera. Perspective requires a depth for each sample.
- `frame({scale, origin, offset, axes, yDown})` maps the local origin
  to the parent offset. Each axis is a basis vector in parent space.
  Scale is parent units per local unit. `local(options)` composes frames.
  `pt` transforms positions, `place` preserves extra values after xyz,
  `vector` maps directions and `distance` converts lengths to mm.
- `body(name, color, rows, options)` and
  `layer(name, color, on, center, halfSize, options)` produce `construct`
  surfaces. Supply local sections, center, half extents and layer
  `offset`. Native fields ending in `_mm` stay in mm. Append
  `guide(knots, {side: -1})` to reflect local x and reverse the path,
  preserving the side of an asymmetric relief profile.
- `wall(object, at, normal, along, stat)` builds a section measure.
  Positions and directions are local. Statistics use mm.
  `thickness(name, object, at, normal, width, tolerance_mm, along)`
  produces a hard requirement with a local target width.
- `profile(rows, {method})` returns a function of the first column.
  Stations increase strictly. Interpolation is linear by default.
  `cubic` uses nonuniform Hermite interpolation. Values clamp to the
  endpoint rows unless `extrapolate` is true.
- `ellipse(rx, ry, {center, exponent})` exposes `point(angle)`,
  `x(y, sign)` and `y(x, sign)`. Angles use radians. The inverse methods
  default to the positive side and clamp to the section extents.
  `sample(n, fn, {from, to})` includes both endpoints.
  `ring(n, fn)` samples one turn without repeating the first point.

### Native surface assembly

`stitch` accepts either four curve names per patch or rectangular `rows`
of sampled points. For curves, give the first row, last row, first column
and last column in that order. The CLI infers direction, synchronizes
opposite edges, retains polyline knots and fills a Coons patch.
`edge_mm` limits the spacing along the input curves. Check interior
approximation error separately.

For sampled surfaces, provide xyz or `{point, color, weight}` per station.
Adjacent edges need matching stations. Optional `start` and `end` points
cap the first and last rows. Only perimeter samples and cap points can
merge. The first sample supplies position and attributes.
An ambiguous match, disconnected patch, nonmanifold seam or open boundary
with `closed: true` fails the edit.

The CLI orients the network, triangulates it and computes normals.
`iterations` and `strength` control simultaneous fairing. Zero weight
pins a point. Free boundaries stay fixed. Check the measured seam gap,
boundary count and maximum motion. Run `verify` to test intersections.

`remap` moves one or more objects along a common axis using increasing
source and target stations. Displacements interpolate linearly between
stations and stay constant past each end. Give identical source and target
values to hold a station fixed. The recipe API converts the local origin
and stations to mm. A move beyond `max_shift_mm` rejects the edit.
Both operations support assembly prototypes and native replay.

## Fit a family

Save this program in the project root as `study.mjs`. Run `node study.mjs`.
Each study needs a fresh output directory. Run only trusted programs.
The resulting native projects replay without Node.

```js
import { explore } from './tools/design.mjs'

const form = ratio => ({
  fixed: { ratio },
  controls: { radius: [11, 6, 19, 1] },
  derive: p => ({ depth: p.radius * p.ratio }),
  make({ radius, depth }) {
    const ring = (y, s) =>
      [y, 0, 0, s * radius, s * depth, s * depth]
    const surface = {
      name: 'shell', color: [0.1, 0.34, 0.31],
      edge_mm: 1.2, tolerance_mm: 0.08,
      sections: [ring(-9, 0.2), ring(-6, 1), ring(6, 1), ring(9, 0.2)]
    }
    return [{ construct: { name: 'body', surfaces: [surface] } }]
  }
})

const width = {
  section: {
    plane: {
      object: 'shell', origin: [0, 0, 0],
      along: [0, 1, 0], normal: [1, 0, 0]
    },
    stat: { wall_mm: { index: 0, at_mm: 0 } }
  }
}

const study = explore({
  out: 'study', source: import.meta.url, input: 'empty',
  alternatives: { round: form(1), shallow: form(0.6) },
  metrics: [{
    id: 'width', unit: 'mm', kind: 'require', measure: width,
    target: 28, tolerance: 0.1
  }]
})
console.log(study.alternatives.round.valid)
```

## Inputs and evidence

- `input` identifies the design brief or calibrated reference. For an edit,
  also pass `base: { file, revision }` with the exact inspected project.
  The prototype forks each trial, previews it, checks the commit revision
  and checks that the original revision still matches.
- `make` returns an ordered array of CLI edits. Keep it deterministic.
  Alternatives may use entirely different recipes. Name the measured
  regions consistently. Reuse one parameter across all linked parts.
- Each free control takes `[initial, lower, upper, probeStep]`. Use
  `fixed` for constants and `derive` for dependent values. With no free
  controls a branch evaluates a fixed recipe.
- Every metric needs a unique stable ID, unit and native `measure`.
  Inspect the schema with `quadsworth describe require`. Report order may
  change after any edit. Use IDs for lookups.
- `require` accepts a target with positive tolerance or inclusive bounds
  (`min`, `max`). Successful recipes embed those hard limits.
- `observe` needs a target, positive uncertainty as `tolerance`, and a
  `source` identifying the observation. Its normalized error guides fitting.
  A mismatch is reported separately from hard validity.
- `monitor` records collateral changes without an objective. Missing data
  blocks comparison. Use a separate study for intentionally absent metrics.
- Closure is required by default. Set `closed: false` for open surfaces.
  Native self-intersection checks operate within objects. Add contact,
  clearance and crossing metrics between objects.

## Inspect the result

`study.json` stores parameters, derived values, failed builds, measurements,
probe effects and the best trial in each branch. Each probe reports the
measurement IDs that moved and those that changed by at least the metric
scale. The `unobserved` list identifies controls whose probes never moved a
target or requirement by that much. It excludes monitors when determining
observability. Zero response can reflect occlusion or quantization.
Try another measurement or a different construction.

The search uses bounded finite differences, damped least squares and smaller
trial steps. The default is two rounds, configurable from 1 through 20.
It favors complete valid trials over scalar error. A failed branch may still
have files for inspection. Use its `valid` flag before promoting it.

Each branch contains `recipe.json`, `recipe.qw`, trial evidence and a
verification suite. The audit includes observation deviations. Keep the
source snapshot with its imports and external inputs. Native replay uses
the resolved recipe. For edits, the recipe contains only the added steps.

## Visual review

Run these calls separately. Render only after both alternatives pass.
Provide explicit matching framing or a named camera from a lighting file.

```js
import { comparePair } from './tools/design.mjs'

comparePair({
  out: 'study', pair: ['round', 'shallow'], scope: 'Side profile',
  views: [{
    name: 'angle', view: 'three', center: [0, 0, 0], span: 47
  }]
})
```

Show the randomized images in `study/review/` without scores or construction
names. Ask the user which direction to pursue. Record their response with
`decide(out, choice, note)` from the same module. A displayed label selects
a branch. Use `tie` for no preference and `reject` to reconsider the design.
An unanswered question remains open. The single decision file includes
the compared revisions, image digests, scope and reason. Verify the chosen
assembly again after refinement or export.

Run `node --test tests/design.mjs` for CPU integration checks.
