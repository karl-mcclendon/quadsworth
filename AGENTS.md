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
- Model through the public CLI. Give each segment to a modeling agent with
  an isolated working file and an explicit input revision. The agent owns
  the recipe and renders. It reports missing capabilities to the reviewer.
- The reviewer checks the geometry, inspects multiple views, adds reusable
  operations when needed and returns the segment for another pass. Keep
  modeling changes separate from tool changes.
- Preserve source assets. Verify a clean replay, undo and redo, export, and
  close and full views before accepting a segment.
- Use the project-local toolchain via `./dev`. Delegate output-heavy
  builds and tests to Terra. Avoid global changes.
