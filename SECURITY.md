# Quadsworth security

## Report a vulnerability

[Report a vulnerability privately on GitHub](https://github.com/unremarkablegames/quadsworth/security/advisories/new).
Include the commit, operating system, impact and minimal reproduction.
Keep details, files and proposed fixes out of public issues and pull requests.

## Working with shared projects

Inspect a project before opening it. A `.qw` file can reference a GLB
via a relative or absolute path. Review that path and use a separate
working directory with copies of the files you intend to process.
Complex projects and dense meshes can consume substantial memory, disk
space and processing time.

Review scripts before running them. When delegating work to an agent,
limit its access to the necessary files and use a separate fork per writer.
Check output paths before exporting or rendering.

## Sharing diagnostics

Reproduce problems with a small generated primitive when possible.
Check project history, linked asset paths, logs, previews and exported
meshes for private data before sharing them. Exclude local checkpoints,
credentials and third-party assets you lack permission to distribute.
