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
  [karl-mcclendon/quadsworth](https://github.com/karl-mcclendon/quadsworth)
  with `main` as the default branch.
- Check Issues, the [contribution policy](../CONTRIBUTING.md), the optional
  sponsorship link and [private reporting](../SECURITY.md).
- Verify secret scanning, push protection and immutable releases. Confirm
  the Rust workflow succeeds on the pushed commit.

## Website

[GitHub Pages](https://quadsworth.mcclendo.net/) deploys
`website/` from `main` through the [Pages workflow](../.github/workflows/pages.yml).
Keep the Pages environment limited to `main` and HTTPS enforced. The CNAME for
`quadsworth.mcclendo.net` points to `karl-mcclendon.github.io`. Retain the
GitHub Pages verification TXT record for this subdomain. Keep asset links
relative.

Preview with `python3 -m http.server 8000 --bind 127.0.0.1 --directory website`.
Verify the four build stages, rotation, display modes, downloads and the
static preview with JavaScript disabled. The viewer reads Quadsworth's
per-part GLB export and follows the order of the example recipe.
If parts change, check stage boundaries in `website/viewer.js` and totals
in `website/index.html`. Refresh the assets from the repository root
after building the release CLI and adding it to PATH.

```sh
work=$(mktemp -d)
quadsworth compose "$work/rocket.qw" examples/rocket.json
quadsworth export "$work/rocket.qw" website/rocket.glb
cp examples/rocket.json examples/rocket.png website/
```
