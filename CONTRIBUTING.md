# Contributing to Quadsworth

Unremarkable Games maintains Quadsworth and sets its roadmap. The maintainer
reviews code contributions selectively.

## Share feedback

Use [GitHub Issues](https://github.com/unremarkablegames/quadsworth/issues)
for bug reports, feature requests and compatibility feedback. Report suspected
vulnerabilities [privately](SECURITY.md).

For a bug, include the commit, operating system, commands and expected and
actual results. Use a small generated mesh when possible. For rendering
problems, include the GPU and driver. For a feature request, describe what
you wanted to model and where the current tools fell short.

## Propose a change

Discuss bug fixes and new features in an issue and agree on the approach
with the maintainer before writing code. Architectural changes are by
invitation only. Documentation corrections can go directly to a pull request.

For a new example, describe the technique it demonstrates first. Keep
subject-specific geometry and artistic choices in example files. A new
modeling operation should also work on an unrelated shape.

## Verify a change

Follow the [build instructions](README.md#build) and run `make check` from
the repository root. Keep each pull request focused on one outcome. Link the
discussion, describe what changed, include verification steps and note any
gaps. Add a regression test for a bug fix when practical.

For geometry edits, compare dimensions and renders from multiple views.
Verify undo, redo, export and a clean replay with `--no-cache`. Include a
minimal CLI example so reviewers can reproduce the result.

## Contribution terms

Submit only material you have the right to contribute under the
[project terms](LICENSING.md). Identify third-party sources and their
licenses. Describe any AI-generated material and how you reviewed it.
Keep private projects, reference images, proprietary assets and personal
paths out of reports and submissions.
