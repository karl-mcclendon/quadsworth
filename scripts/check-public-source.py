import gzip
import os
import re
import subprocess
import sys
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args])


os.chdir(Path(__file__).resolve().parents[1])
if sys.argv[1:] not in ([], ["--list"]):
    sys.exit("Usage: python3 scripts/check-public-source.py [--list]")

allowed = set("""
.github/ISSUE_TEMPLATE/bug_report.yml .github/ISSUE_TEMPLATE/feature_request.yml
.github/FUNDING.yml .github/pull_request_template.md .github/workflows/ci.yml
.gitignore AGENTS.md CONTRIBUTING.md Cargo.lock Cargo.toml LICENSE LICENSING.md
Makefile README.md SECURITY.md build.rs dev docs/PUBLISHING.md docs/assembly.md docs/relations.md docs/shell.md docs/route.md
docs/agent.md docs/cleanup.md docs/relief.md docs/shape.md
examples/canopy.json examples/review.json examples/shape.json
examples/lighting/low-key.json examples/lighting/overcast.json examples/lighting/studio.json
examples/materials/brushed-brass.json examples/materials/ribbed-knit.json
examples/materials/stretch-fabric.json examples/materials/worn-leather.json
examples/materials/woven-nylon.json
examples/materials.json examples/profile.json examples/profile.png
examples/rocket.json examples/rocket.mjs examples/rocket.png
scripts/check-public-source.py tools/recipe.mjs scripts/bundle-viewer.mjs
src/viewer/three.js.gz src/viewer/THREE-LICENSE src/viewer/index.html
src/viewer/viewer.js src/viewer/rig.js src/viewer/studio.js src/viewer/viewer.css
.github/workflows/pages.yml website/LICENSE website/icon.svg scripts/check-website.py scripts/prepare-website.py scripts/check-studio.mjs
website/index.html website/site.css website/viewer.js website/brick.glb.gz
website/brick-studio.webp website/hero.webp website/hip.webp website/glove.webp
""".split())
suspect = re.compile(
    rb"/(?:Users|home|Volumes|private/var/folders)/[a-z0-9_.-]|[a-z]:\\Users\\"
    rb"|-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----"
    rb"|(?:github_pat_|gh[oprsu]_|sk-)[a-z0-9_-]{20,}|(?:AKIA|ASIA)[A-Z0-9]{16}"
    rb'|(?:api[_-]?key|access[_-]?token|client[_-]?secret|password)"?\s*[:=]\s*"?[a-z0-9_./+-]{8,}',
    re.I,
)
seen = set()
for entry in git("ls-files", "-s", "-z").split(b"\0"):
    if not entry:
        continue
    info, name = entry.decode().split("\t", 1)
    mode, oid, stage = info.split()
    if mode not in ("100644", "100755") or stage != "0":
        sys.exit(f"Unexpected file mode or merge conflict in {name!r}")
    if name not in allowed and name not in {"tools/design.mjs", "tools/geometry.mjs", "tests/design.mjs", "docs/design.md"} and not re.fullmatch(r"(?:src|tests)/[a-zA-Z0-9_/-]+\.(?:rs|wgsl)|docs/agents/(?:index\.md|[a-z0-9-]+\.json)", name):
        sys.exit(f"Review unexpected file {name!r}")
    blob = git("cat-file", "blob", oid)
    if suspect.search(gzip.decompress(blob) if name.endswith(".gz") else blob):
        sys.exit(f"Review possible personal path or credential in {name!r}")
    seen.add(name)
    if sys.argv[1:]:
        print(name)
missing = allowed - seen
if missing:
    sys.exit(f"Missing public files: {sorted(missing)}")
