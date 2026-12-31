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
Makefile README.md SECURITY.md build.rs dev docs/PUBLISHING.md
examples/canopy.json examples/review.json
examples/lighting/low-key.json examples/lighting/overcast.json examples/lighting/studio.json
examples/materials/brushed-brass.json examples/materials/ribbed-knit.json
examples/materials/stretch-fabric.json examples/materials/worn-leather.json
examples/materials/woven-nylon.json
examples/materials.json examples/profile.json examples/profile.png
examples/rocket.json examples/rocket.mjs examples/rocket.png
scripts/check-public-source.py tools/recipe.mjs
.github/workflows/pages.yml website/LICENSE website/icon.svg website/mesh.svg
website/index.html website/site.css website/viewer.js website/rocket.json
website/rocket.glb website/rocket.png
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
    if name not in allowed and not re.fullmatch(r"(src|tests)/[a-zA-Z0-9_/-]+\.(rs|wgsl)", name):
        sys.exit(f"Review unexpected file {name!r}")
    if suspect.search(git("cat-file", "blob", oid)):
        sys.exit(f"Review possible personal path or credential in {name!r}")
    seen.add(name)
    if sys.argv[1:]:
        print(name)
missing = allowed - seen
if missing:
    sys.exit(f"Missing public files: {sorted(missing)}")
