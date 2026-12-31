import gzip
import json
import struct
from html.parser import HTMLParser
from pathlib import Path

site = Path("website")


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = set()
        self.links = set()
        self.downloads = []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            key = attrs["id"]
            assert key not in self.ids, f"Duplicate id {key}"
            self.ids.add(key)
        if "download" in attrs:
            self.downloads.append(attrs["href"])
        for key in ("href", "src", "data-image"):
            if key in attrs:
                self.links.add(attrs[key])


page = Page()
page.feed((site / "index.html").read_text())
page.close()
for link in page.links:
    if link.startswith("#"):
        assert link[1:] in page.ids, link
    elif link != "./" and not link.startswith("https://"):
        path = site / link
        assert path.parent == site and path.is_file() and path.stat().st_size, link

model, = page.downloads
viewer = Path("src/viewer")
for name in ("studio.js", "THREE-LICENSE"):
    assert (site / name).read_bytes() == (viewer / name).read_bytes(), name
assert (site / "three.js").read_bytes() == gzip.decompress((viewer / "three.js.gz").read_bytes())

with gzip.open(site / model) as source:
    data = source.read()
magic, version, length, size, chunk = struct.unpack_from("<4sIII4s", data)
assert (magic, version, length, chunk) == (b"glTF", 2, len(data), b"JSON")
scene = json.loads(data[20:20 + size])
binary = memoryview(data)[28 + size:]
assert struct.unpack_from("<I4s", data, 20 + size) == (len(binary), b"BIN\0")
assert scene["buffers"] == [{"byteLength": len(binary)}]


def stream(index, kind, component, width):
    accessor = scene["accessors"][index]
    view = scene["bufferViews"][accessor["bufferView"]]
    assert accessor["type"] == kind and accessor["componentType"] == component
    assert not accessor.get("byteOffset") and not view.get("byteStride")
    start = view["byteOffset"]
    end = start + view["byteLength"]
    assert start % 4 == 0 and end <= len(binary)
    assert view["byteLength"] == width * accessor["count"] > 0
    return accessor["count"], binary[start:end]


assert scene["meshes"] and scene["images"]
for image in scene["images"]:
    view = scene["bufferViews"][image["bufferView"]]
    start = view["byteOffset"]
    assert image["mimeType"] == "image/png" and binary[start:start + 8] == b"\x89PNG\r\n\x1a\n"
    assert start + view["byteLength"] <= len(binary)
for mesh in scene["meshes"]:
    primitive, = mesh["primitives"]
    assert primitive.get("mode", 4) == 4
    attrs = primitive["attributes"]
    vertices, _ = stream(attrs["POSITION"], "VEC3", 5126, 12)
    assert stream(attrs["NORMAL"], "VEC3", 5126, 12)[0] == vertices
    assert stream(attrs["COLOR_0"], "VEC3", 5126, 12)[0] == vertices
    assert stream(attrs["TEXCOORD_0"], "VEC2", 5126, 8)[0] == vertices
    assert stream(attrs["TANGENT"], "VEC4", 5126, 16)[0] == vertices
    component = scene["accessors"][primitive["indices"]]["componentType"]
    fmt = {5123: "<H", 5125: "<I"}[component]
    count, indices = stream(primitive["indices"], "SCALAR", component, struct.calcsize(fmt))
    assert count % 3 == 0 and max(struct.iter_unpack(fmt, indices))[0] < vertices, mesh["name"]
    material = scene["materials"][primitive["material"]]
    pbr = material["pbrMetallicRoughness"]
    for channel in (pbr["baseColorTexture"], pbr["metallicRoughnessTexture"], material["normalTexture"]):
        texture = scene["textures"][channel["index"]]
        assert 0 <= texture["source"] < len(scene["images"])
