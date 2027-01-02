# Quadsworth

Quadsworth is a general-purpose 3D modeling CLI.

## Agent reference

[Topic index](docs/agents/index.md) · `quadsworth docs` · `quadsworth docs <topic>`

- Absolute rule for `docs/agents/` and `quadsworth docs` output. No narration.
  No explanations. No examples. Nothing obvious. Data only.
- One JSON object per topic. Machine keys, literals, formulas, constraints,
  failure codes. No prose, sample payloads, duplicated schemas or help text.
- Link every topic once in the index. Keep topic IDs stable within a build.
  Check the installed command against the source data.

## Agent-first modeling tools

An agent should describe the desired geometry through surfaces, curves,
spatial relationships and tolerances.

Use the [design prototype](docs/design.md) to compare editable recipes
with bounded controls on one input. Keep calibrated observations separate
from hard limits. Show matched, unlabeled alternatives for visual decisions.
Record the user's choice, tie or rejection against those exact revisions.

The agent is the human-facing interface. Design Quadsworth for the agent.

The agent interprets user intent, chooses a modeling strategy, evaluates
results and explains tradeoffs. Quadsworth provides composable geometry
operations, numerical solvers and structured measurements. Design each
operation so the agent can use its output directly in the next step.

- Read `describe` and `describe <edit>` for the current protocol. Use
  `apply` with the inspected revision for preview and commit. Check
  `unmet` and `requirements`, then run `verify` on the saved revision.
- Pass a finding's `selection` to `query`, `field`, or `search`. Reproject
  explicitly after topology changes. Record persistent acceptance
  criteria with `require`.
- The modeling agent owns cleanup, including after automated retopology.
  Design the public CLI around the outcomes the agent must achieve.
  Keep individual edge and vertex operations internal unless they solve
  a demonstrated agent workflow.
- Return ranked, localized findings with measurements and reusable region
  selectors. An agent must be able to feed a finding into a repair without
  picking geometry on screen or enumerating vertex IDs.
- Let the agent specify geometric goals, budgets, constraints and protected
  regions. Support evaluating alternative repairs on the same input revision.
  Report tradeoffs, unmet constraints and invalidated data explicitly.
- Verify repairs against the original failure and check for regressions
  outside the edited region. For deformation issues, compare representative
  poses. Flag untested poses and missing measurements.
- Keep the sculpt, editable retopology variants and their bakes in one
  native .qw project. Any variant can become the working model. Rebaking
  must preserve edits to the target mesh.
- Open the native project for modeling and review. Use GLB for export
  and explicit export validation.

## Behavior and data upgrades

- New behavior replaces old behavior. Remove superseded code in the same
  change. Do not add compatibility flags, legacy aliases, fallback paths,
  or replay modes to preserve previous results.
- Read and write only the current format in normal operation. Reject
  unsupported formats with a clear error. Never silently upgrade a file
  on load or infer an old format after parsing fails.
- Version the data format only when its structure or interpretation changes.
  Model edits and changes to rendering or simulation alone do not require
  a format bump.
- Keep all data upgrades in `src/migrations.rs`. Create it when the first
  upgrade is needed. Keep old schemas, conversion steps, dispatch, and
  migration tests together in that file. Run upgrades explicitly and
  validate the result with the current reader before replacing any data.
- Write one forward step per format change. Chain steps in version order.
  Once active assets have moved forward, delete obsolete steps and their
  tests. Removing them must require no edits to normal readers or tools.

## Modeling and verification

- Keep all subject-specific geometry, proportions, names, landmarks,
  materials, cameras and artistic choices in assets and editable recipes.
- Never hardcode a subject into Rust, shaders, CLI commands or defaults.
  Use generic geometry, selections and constraints. Verify new operations
  on unrelated shapes.
- Share frames, profiles and derived cross sections through
  [recipe geometry](docs/design.md#geometry-in-recipes). Use `stitch` for
  connected patches and `remap` for linked station changes. Keep indexing,
  seam matching, winding, smoothing and normals out of asset generators.
- Measure dimensions and sections before editing. Prefer simultaneous
  constraints and target profiles for shape. Use brushes for surface
  finishing, masks and color. Verify target dimensions after finishing.
- Share one calibrated reference book across modeling forks. Save an
  all-view JSON baseline before editing. Use ranked errors and intervals
  to locate deviations. Check every comparable view against that baseline
  and verify hidden surfaces and clearances separately. Keep private
  references, reports and derived assets out of public source.
- For undercuts or cavities, construct a solid and cut the recess. Inspect
  the opening and inner wall from oblique angles. Use bounded curvature
  blending and multi-view fitting with protected features, inspect the
  measured residuals, then verify shading at the original camera and
  lights. See docs/shape.md.
- For attachments with a single crossing loop, use `join` with `localized`
  enabled to preserve surrounding detail. Verify the root from both sides, check
  remote facets and repeat the original feature measurements.
- For connected folds, ridges and recesses, use a continuous surface and
  relief guides. Before accepting a local feature, run an isolated review
  with named landmark depth limits, inspect the three-angle clay sheet,
  then check the assembled model. See docs/relief.md.
- Track internal details with fixed feature guides. Count missing samples.
  Verify layer order and rear-surface gaps separately from transverse
  crossings. Record the selections and any intentional contacts.
- Model through the public CLI. Give each segment to a modeling agent with
  an isolated working file and an explicit input revision. The agent owns
  the recipe and renders. It reports missing capabilities to the reviewer.
- The reviewer checks the geometry, inspects multiple views, adds reusable
  operations when needed and returns the segment for another pass. Keep
  modeling changes separate from tool changes.
- For appearance edits, save a review suite baseline before changes.
  Pin critical surfaces, compare with `--fail-on-regression`, and check
  unusable samples. Keep the suite, pins and reports with the asset.
- Run `material-audit` with the export selection before accepting material
  changes. Check density, distortion and coverage. Mark intentional
  material edits on the relevant review checks. Inspect artifact signals
  separately from added texture detail.
- Verify a clean replay, undo and redo, export, and close and full views
  before accepting a segment.
- Use the project-local toolchain via `./dev`. Delegate output-heavy
  builds and tests to Terra. Avoid global changes.
