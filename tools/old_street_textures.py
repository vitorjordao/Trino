#!/usr/bin/env python3
"""The old street's texture sets (issue #361): CC0 scans from Poly Haven, resized.

    python3 tools/old_street_textures.py --cache <folder>          # fetch what is missing, write the sets
    python3 tools/old_street_textures.py --cache <folder> --only stone,brick

Each set is five files under assets/shared/old_street/: `<set>_color.png` (1024, or 512 where it
repeats within a metre or two; 64 colors),
`<set>_normal.png` (512, OpenGL: green up), `<set>_height.png` (512, gray), `<set>_rough.png`
and `<set>_ao.png` (256, gray). The manifest declares the colors; the others wait for the
surface sets of issue #365. The consoles' own small colors go to assets/{n64,3ds}/old_street/, lighter: nothing there
lifts a lit wall above its texture.
Needs ImageMagick 7 (`magick`). The downloads stay in the cache folder.
"""
import argparse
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
SMALL = {"timber", "grass"}
MAPS = {"normal": ("nor_gl", 512), "height": ("Displacement", 512), "rough": ("Rough", 256), "ao": ("AO", 256)}
AGENT = {"User-Agent": "asset-fetch/1.0"}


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
            return get(files[kind]["1k"]["png"]["url"], a.cache / f"{theirs}_{kind}.png")
        color = source("Diffuse")
        magick(color, "-alpha", "off", "-depth", 8, *tone, "-resize", "512x512" if name in SMALL else "1024x1024", "+dither", "-colors", 64, *PLAIN, f"PNG8:{out / f'{name}_color.png'}")
        for side, size, colors in (("n64", "64x64", 16), ("3ds", "256x256", 256)):
            there = ROOT / "assets" / side / "old_street"
            there.mkdir(parents=True, exist_ok=True)
            magick(color, "-alpha", "off", "-depth", 8, *tone, "-gamma", 1.45, "-filter", "Box", "-resize", size,
                   "-dither", "FloydSteinberg", "-colors", colors, *PLAIN, f"PNG8:{there / f'{name}_color.png'}")
        if name in COLOR_ONLY:
            continue
        for ours, (kind, size) in MAPS.items():
            gray = [] if ours == "normal" else ["-colorspace", "Gray"]
            magick(source(kind), "-alpha", "off", *gray, "-resize", f"{size}x{size}", "-depth", 8, *PLAIN,
                   f"{'PNG24' if ours == 'normal' else 'PNG'}:{out / f'{name}_{ours}.png'}")
        print(name, sum(f.stat().st_size for f in out.glob(f"{name}_*.png")) // 1024, "KB")


main()
