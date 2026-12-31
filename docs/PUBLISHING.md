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

Run `python3 scripts/prepare-website.py` before serving the site and
after changes to the shared viewer. It copies the same renderer, Three.js
bundle and license used by the local viewer into the static site.
Preview with `python3 -m http.server 8000 --bind 127.0.0.1 --directory website`.
Run `python3 scripts/check-website.py` and `node scripts/check-studio.mjs`.
Check the setup prompt, detail panels, rotation, display modes, full-body
view and model download on desktop and mobile. With JavaScript disabled,
the portrait and selectable prompt should remain visible.

The interactive viewer loads the full, self-contained GLB on demand.
Use `gzip -n -c model.glb > website/brick.glb.gz` on the approved export.
Keep the editable source, reference images and working files private.
Verify both camera projections and all five display modes against the local
viewer. Check the displayed download size when replacing the asset.

Capture `brick-studio.webp` from the default website portrait in Studio mode
on a square transparent canvas. Refresh it when the GLB, lighting or camera
changes. Reload and click without dragging. The framing and shading should
stay consistent as the live model replaces the image.
