#!/usr/bin/env python3
"""The old street's texture sets (issue #361): CC0 scans from Poly Haven, resized.

    python3 tools/old_street_textures.py --cache <folder>          # fetch what is missing, write the sets
    python3 tools/old_street_textures.py --cache <folder> --only stone,brick

Each set is four files under assets/shared/old_street/: `<set>_color.png` (1024, or 512 where it
repeats within a metre or two; 64 colors),
`<set>_normal.png` (512, OpenGL: green up), `<set>_orm.png` (256: red occlusion, green
roughness, blue metalness, which is none) and `<set>_height.png` (512, gray). The manifest
declares the color, the normal and the packed map (issue #365); the height waits for the
parallax of issue #366. The consoles' own small colors go to assets/{n64,3ds}/old_street/, lighter: nothing there
lifts a lit wall above its texture. A set no console model wears is 8 x 8 there: the manifest gives a sprite to every platform.
Needs ImageMagick 7 (`magick`). The downloads (124 MB) stay in the cache folder, each held to its SHA-256.
"""
import argparse
import hashlib
import json
import pathlib
import subprocess
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Our name -> (Poly Haven's, what is done to the color).
SETS = {
    "stone": ("castle_wall_varriation", ["-modulate", "106,74", "-color-matrix", "1.07 0 0 0 1.0 0 0 0 0.90"]),
    "plaster": ("painted_plaster_wall", ["-modulate", "100,40", "-level", "8%,76%"]),
    "brick": ("church_bricks_03", []),
    "cobbles": ("cobblestone_floor_04", ["-modulate", "104,92"]),
    "tiles": ("clay_roof_tiles_03", ["-modulate", "104,80"]),
    "planks": ("weathered_brown_planks", ["-modulate", "126,62,104"]),
    "timber": ("rough_wood", ["-modulate", "118,90"]),
    "grass": ("forrest_ground_01", ["-modulate", "108,90"]),
}
COLOR_ONLY = {"grass"}
# The sets the consoles' light copies wear (`textures` of `[models.street_low_*]` and `street_room_low`).
ON_CONSOLES = {"stone", "plaster", "cobbles", "planks", "grass"}
SMALL = {"timber", "grass"}
MAPS = {"normal": ("nor_gl", 512), "height": ("Displacement", 512)}
# The packed map's side: occlusion and roughness change slowly.
ORM = 256
# The height maps' range, `-level`: a scan's relief fills a small part of its picture, and the
# parallax of issue #366 takes the depth from the whole of it. Stones level out at the top.
HEIGHT_LEVEL = {"stone": "45%,92%", "cobbles": "20%,90%"}
# The floor of the packed map's channels, `+level`: black becomes this, white stays.
# The scans' colors still hold some of their own shade, so the deepest occlusion is lifted;
# the two woods are read as glossy and flare white under the sun, so they are made matte.
AO_FLOOR = {"stone": 30, "brick": 30, "cobbles": 30}
ROUGH_FLOOR = {"planks": 70, "timber": 65}


def normal_map(source, side, to):
    """Resized, then each texel made a unit direction again: a mean of two directions is
    shorter than both, which the bake measures as error."""
    raw = bytearray(subprocess.run(["magick", str(source), "-alpha", "off", "-resize", f"{side}x{side}", "-depth", "8", "rgb:-"],
                                   check=True, capture_output=True).stdout)
    for i in range(0, len(raw), 3):
        x, y, z = (raw[i] - 128) / 127, (raw[i + 1] - 128) / 127, (raw[i + 2] - 128) / 127
        k = 127 / ((x * x + y * y + z * z) ** 0.5 or 1.0)
        raw[i], raw[i + 1], raw[i + 2] = (max(0, min(255, int(v * k + 128.5))) for v in (x, y, z))
    subprocess.run(["magick", "ppm:-", *PLAIN, f"PNG24:{to}"], input=f"P6 {side} {side} 255\n".encode() + bytes(raw), check=True)
AGENT = {"User-Agent": "asset-fetch/1.0"}
# SHA-256 of each download (1k PNG, 2027-01-01): another file under the same name stops the script.
SHA256 = {
    "castle_wall_varriation_Diffuse": "4110e9c0dfa37801da8806de7554fbca36c5f7c399a5b4d1d8c63e3271798ef2",
    "castle_wall_varriation_nor_gl": "728bc41b35f271dcc4d12396a380e2204c3b274d0cce0394c4749cdb25c87c47",
    "castle_wall_varriation_Displacement": "04df36afbe817f48609bd3a888bf4ed22c2b14dbf5c4186e6200f7ece5838c64",
    "castle_wall_varriation_Rough": "7d3a369f53a88d6ce24f6f8a74e403b651d337fde5b8dd9a34c6d885adc062ee",
    "castle_wall_varriation_AO": "201daf07955903320949edc9f61db95563f385d10f83550a9651be4fedb73ad1",
    "painted_plaster_wall_Diffuse": "3a4516b94c7072b201c0423811d709ed955230114d9319888a9850ee64453d71",
    "painted_plaster_wall_nor_gl": "dfc363188b3290091601337dc1041e491b3fee5becab82f21ea219b783f12e67",
    "painted_plaster_wall_Displacement": "cf68bccc0064d8afdf0a966508094b87c9ad02be01a4fe7ead001696e4cf6dbc",
    "painted_plaster_wall_Rough": "b8a994488c9d868fb007340492fe654596d10d79c9cda27fe679965b056fdbe1",
    "painted_plaster_wall_AO": "49763f461d752ded2828f850f78ac9db55129e7ec6e626760915debcd799c5a0",
    "church_bricks_03_Diffuse": "eabbef436aec4fde9e033787dbc3b9f73d3c14bfce8e5df6e62e7494c2478486",
    "church_bricks_03_nor_gl": "62f6f72a1d5488bea8240e17231cb2b6c7d6f2317a2f90d39c7ba8efe6487aac",
    "church_bricks_03_Displacement": "460376d9c1b21c2c8e1346aa44f19fd5e8fc12edf4c00766889c712cdbd1e618",
    "church_bricks_03_Rough": "30771734971136a1429df88a169f97a6bb913eb48866b3be1a0748648211eb7d",
    "church_bricks_03_AO": "18b27d4975158da7416dffe5aa02d5d5bcf428d1a967c547f8336850cce62e18",
    "cobblestone_floor_04_Diffuse": "533709f87f30500e04c321d596e53d313c87dac4b6262b63678b937039693975",
    "cobblestone_floor_04_nor_gl": "f7f3d803a4f132bd8a813b78a93df9696a51be9073d2dbc1a47600edb2b90fdf",
    "cobblestone_floor_04_Displacement": "98321d77ebae71be9e897b01653e2b570cbca121e0515c06c1ca4b424a3441d8",
    "cobblestone_floor_04_Rough": "f6ea17e1929c6e3b2675653460e7a79af31af9dc93c954529244e26d8320cfc4",
    "cobblestone_floor_04_AO": "861ea7ba54d6c7d0d9d970be39ced408e1ab09087245769797e834121c67bafb",
    "clay_roof_tiles_03_Diffuse": "854aa25480175771d77002c3cbf02b4b690a37e8e95d1e405807d0221c7216c9",
    "clay_roof_tiles_03_nor_gl": "c435a22edb938173a7ea985440c01dbf9354f4259c3e14c2ecad316840483c25",
    "clay_roof_tiles_03_Displacement": "efdd775b1828c67c416f8094033466789e99d821bbd31e48e3f4901436388887",
    "clay_roof_tiles_03_Rough": "0b4cb89c2dd2a56b0380ec3d32cdcf454149c07cf989e8244ab493d11c6a2ef4",
    "clay_roof_tiles_03_AO": "0511491b52a660e69b26e547de9f5aa12852d26a54d645b45d2b269ade318fca",
    "weathered_brown_planks_Diffuse": "3ffad98780c3a025fc15466fc9e926fc158b789ef17a6cc2664bf06c848dc5c5",
    "weathered_brown_planks_nor_gl": "17e74f7e4742f6b7f385b1ca57637fd448247bb1dcfcee3dbd58f4de8d32b1b2",
    "weathered_brown_planks_Displacement": "b42ba4cef1115a20a6dd41a366f735c194d1aa68843e90003894414c12cc3f17",
    "weathered_brown_planks_Rough": "b469a8792495a1b157bb85290f41c9f40caf9135cc36e567813cbb3c20762b24",
    "weathered_brown_planks_AO": "26d3a817342ffb3eacd7633c2204d5fc8d8fe756d1dcfe1c4071d60e06c5ea33",
    "rough_wood_Diffuse": "28d3e4ec2307aa739feddd10532eb8c460f02f434dd327bbc4e663d454fb61bc",
    "rough_wood_nor_gl": "acd7cfd9ebb63baed0a31e144ee60bb98d4f2b244121a0836c4dc2b7829608c8",
    "rough_wood_Displacement": "1baffcfcf71ea1975a6aefb21a144c49c035c5bf21946fb2bb6bf1036047efec",
    "rough_wood_Rough": "0ea5fac374fa836ed284ddad6b9efa42b9677acaf9d2769b0263c00c5fe5ae67",
    "rough_wood_AO": "4d8b56eb1821c7bc4a20be0e89898e8b881f7d4f94fd63d079aa5a1fa241ed55",
    "forrest_ground_01_Diffuse": "c4bae8c86c8f9f50f2cd0fa627b097e089de3427f071e3446e69bf8e39132896",
}


def get(url, to):
    if not to.exists():
        to.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=120) as r:
            to.write_bytes(r.read())
    return to


def magick(*args):
    subprocess.run(["magick", *map(str, args)], check=True)


# No date, no profile: the same input gives the same file.
PLAIN = ["-strip", "-define", "png:exclude-chunks=date,time,tEXt,zTXt,iTXt,gAMA,cHRM,sRGB,iCCP,bKGD", "-define", "png:compression-level=9"]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--cache", required=True, type=pathlib.Path)
    a.add_argument("--only", default="")
    a = a.parse_args()
    out = ROOT / "assets/shared/old_street"
    out.mkdir(parents=True, exist_ok=True)
    for name, (theirs, tone) in SETS.items():
        if a.only and name not in a.only.split(","):
            continue
        files = json.loads(get(f"https://api.polyhaven.com/files/{theirs}", a.cache / f"{theirs}.json").read_text())

        def source(kind):
            file = get(files[kind]["1k"]["png"]["url"], a.cache / f"{theirs}_{kind}.png")
            got = hashlib.sha256(file.read_bytes()).hexdigest()
            if got != SHA256[file.stem]:
                raise SystemExit(f"{file}: SHA-256 {got}, not {SHA256[file.stem]}: look at what changed there before using it")
            return file
        color = source("Diffuse")
        magick(color, "-alpha", "off", "-depth", 8, *tone, "-resize", "512x512" if name in SMALL else "1024x1024", "+dither", "-colors", 64, *PLAIN, f"PNG8:{out / f'{name}_color.png'}")
        for side, size, colors in (("n64", "64x64", 16), ("3ds", "256x256", 256)):
            there = ROOT / "assets" / side / "old_street"
            there.mkdir(parents=True, exist_ok=True)
            if name not in ON_CONSOLES:
                size, colors = "8x8", 16
            magick(color, "-alpha", "off", "-depth", 8, *tone, "-gamma", 1.45, "-filter", "Box", "-resize", size,
                   "-dither", "FloydSteinberg", "-colors", colors, *PLAIN, f"PNG8:{there / f'{name}_color.png'}")
        if name in COLOR_ONLY:
            continue
        for ours, (kind, size) in MAPS.items():
            if ours == "normal":
                normal_map(source(kind), size, out / f"{name}_{ours}.png")
                continue
            there = out / f"{name}_{ours}.png"
            magick(source(kind), "-alpha", "off", "-colorspace", "Gray", "-resize", f"{size}x{size}", "-depth", 8, *PLAIN,
                   f"PNG:{there}")
            if name in HEIGHT_LEVEL:
                magick(there, "-level", HEIGHT_LEVEL[name], "-depth", 8, *PLAIN, f"PNG:{there}")
        packed = []
        for kind, floor in (("AO", AO_FLOOR), ("Rough", ROUGH_FLOOR)):
            packed += ["(", source(kind), "-alpha", "off", "-colorspace", "Gray", "-resize", f"{ORM}x{ORM}",
                       "+level", f"{floor.get(name, 0)}%,100%", ")"]
        magick(*packed, "(", "-clone", "0", "-evaluate", "set", 0, ")", "-combine", "-depth", 8, *PLAIN, f"PNG24:{out / f'{name}_orm.png'}")
        print(name, sum(f.stat().st_size for f in out.glob(f"{name}_*.png")) // 1024, "KB")


main()
