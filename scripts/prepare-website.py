import gzip
from pathlib import Path
from shutil import copyfile

viewer = Path("src/viewer")
site = Path("website")
for name in ("studio.js", "THREE-LICENSE"):
    copyfile(viewer / name, site / name)
(site / "three.js").write_bytes(gzip.decompress((viewer / "three.js.gz").read_bytes()))
