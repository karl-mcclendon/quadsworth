# Quadsworth

Quadsworth is a general-purpose 3D modeling CLI.

## Agent-first modeling tools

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
- Keep the high-resolution source intact. Retopology creates a separate
  editable project. Rebaking must preserve edits to the target mesh.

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
- Measure dimensions and sections before editing. Prefer simultaneous
  constraints and target profiles for shape. Use brushes for surface
  finishing, masks and color. Verify target dimensions after finishing.
- Share one calibrated reference book across modeling forks. Save an
  all-view JSON baseline before editing. Use ranked errors and intervals
  to locate deviations. Check every comparable view against that baseline
  and verify hidden surfaces and clearances separately. Keep private
  references, reports and derived assets out of public source.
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
- Preserve source assets. Verify a clean replay, undo and redo, export, and
  close and full views before accepting a segment.
- Use the project-local toolchain via `./dev`. Delegate output-heavy
  builds and tests to Terra. Avoid global changes.
