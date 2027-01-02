#!/usr/bin/env python3
"""The consoles' palette wall (issue #367): five squares that name three
entries of `surfaces/selftest-console`, and that palette's four solid
textures. The N64 and the 3DS self-tests draw it with the mean colors their
bake folded into the vertices. Original art, written by this script.

    python3 tools/palette_wall.py assets

The squares, from the left of the picture: plaster (in the tint group), brick,
moss, brick at 0.6 occlusion, moss under full dirt. The colors the self-test
expects of them are `castle64::surface_palette::CONSOLE_COLORS`.
"""

import json
import struct
import sys
from pathlib import Path

from PIL import Image

SPRITES = {
    "selftest_pal_plaster": (224, 224, 224, 255),
    "selftest_pal_brick": (200, 96, 48, 255),
    "selftest_pal_moss": (64, 168, 80, 255),
    # Opaque: at a vertex's full dirt every texel comes through.
    "selftest_pal_dirt": (96, 96, 96, 255),
}
# (entry, dirt, occlusion) of each square.
SQUARES = [(0, 0.0, 1.0), (1, 0.0, 1.0), (2, 0.0, 1.0), (1, 0.0, 0.6), (2, 1.0, 1.0)]
HALF, STEP = 0.14, 0.32


def wall():
    positions, normals, colors, uvs, entry, dirt, occl, indices = (
        [] for _ in range(8)
    )
    for i, (e, d, o) in enumerate(SQUARES):
        # The camera looks along +Z: +X is the picture's right.
        middle = i * STEP - (len(SQUARES) - 1) * 0.5 * STEP
        for x, y in ((1, -1), (1, 1), (-1, 1), (-1, -1)):
            positions += [middle + x * HALF, y * HALF, 0.0]
            normals += [0.0, 0.0, -1.0]
            colors += [1.0, 1.0, 1.0, 1.0]
            uvs += [0.5 - x * 0.5, 0.5 - y * 0.5]
            entry.append(float(e))
            dirt.append(d)
            occl.append(o)
        # Counter-clockwise seen from -Z, the camera's side.
        indices += [i * 4 + k for k in (0, 1, 2, 0, 2, 3)]
    return positions, normals, colors, uvs, entry, dirt, occl, indices


def glb(path):
    positions, normals, colors, uvs, entry, dirt, occl, indices = wall()
    binary = bytearray()
    views, accessors = [], []

    def add(values, fmt, component, kind, per, **extra):
        data = struct.pack(f"<{len(values)}{fmt}", *values)
        views.append({"buffer": 0, "byteOffset": len(binary), "byteLength": len(data)})
        binary.extend(data + b"\0" * (-len(data) % 4))
        accessors.append(
            {
                "bufferView": len(views) - 1,
                "componentType": component,
                "count": len(values) // per,
                "type": kind,
                **extra,
            }
        )
        return len(accessors) - 1

    low = [min(positions[k::3]) for k in range(3)]
    high = [max(positions[k::3]) for k in range(3)]
    attributes = {
        "POSITION": add(positions, "f", 5126, "VEC3", 3, min=low, max=high),
        "NORMAL": add(normals, "f", 5126, "VEC3", 3),
        "COLOR_0": add(colors, "f", 5126, "VEC4", 4),
        "TEXCOORD_0": add(uvs, "f", 5126, "VEC2", 2),
        "_ENTRY": add(entry, "f", 5126, "SCALAR", 1),
        "_DIRT": add(dirt, "f", 5126, "SCALAR", 1),
        "_OCCL": add(occl, "f", 5126, "SCALAR", 1),
    }
    index = add(indices, "H", 5123, "SCALAR", 1)
    doc = {
        "asset": {"version": "2.0", "generator": "tools/palette_wall.py"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": attributes, "indices": index}]}],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": len(binary)}],
    }
    text = json.dumps(doc, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    total = 12 + 8 + len(text) + 8 + len(binary)
    out = struct.pack("<4sII", b"glTF", 2, total)
    out += struct.pack("<I4s", len(text), b"JSON") + text
    out += struct.pack("<I4s", len(binary), b"BIN\0") + bytes(binary)
    path.write_bytes(out)


def main(assets):
    for name, color in SPRITES.items():
        Image.new("RGBA", (4, 4), color).save(assets / f"shared/sprites/{name}.png")
    glb(assets / "shared/models/selftest_palette.glb")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
