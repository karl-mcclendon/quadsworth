# Quadsworth

Quadsworth is a general-purpose 3D modeling CLI.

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
