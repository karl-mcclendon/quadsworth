# Publishing Quadsworth

## Before pushing

- Confirm the destination with `git remote -v`. Check `git var GIT_AUTHOR_IDENT`
  and `git var GIT_COMMITTER_IDENT` for the intended public identity.
- Stage the intended files and run `python3 scripts/check-public-source.py --list`.
  Review the staged changes and all outgoing commits. Inspect binary assets
  and images manually. Verify rights and attribution under the
  [project terms](../LICENSING.md).
- Run `make ci` on the revision to publish. Check the command examples from
  a clean checkout. Inspect PNG previews separately on a GPU.
- Keep build outputs, private working copies, toolchains and caches local.

## GitHub

- Use the public repository at
  [unremarkablegames/quadsworth](https://github.com/unremarkablegames/quadsworth)
  with `main` as the default branch.
- Check Issues, the [contribution policy](../CONTRIBUTING.md), the optional
  sponsorship link and [private reporting](../SECURITY.md).
- Verify secret scanning, push protection and immutable releases. Confirm
  the Rust workflow succeeds on the pushed commit.
