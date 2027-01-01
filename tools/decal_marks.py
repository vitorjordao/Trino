#!/usr/bin/env python3
"""The starter decal marks (issue #373): six marks, one strip each, laid out as the trim
`assets/trims/decals.trim.ron`, with a normal map of the ones that have relief.

    python3 tools/decal_marks.py --cache <folder>          # fetch what is missing, write the sheets

Writes, under assets/: `shared/sprites/decal_marks.png` (1024 x 2048, color with soft alpha),
`shared/sprites/decal_marks_n.png` (the same size, OpenGL: green up), and the consoles' small
sheets in the same arrangement, `3ds/sprites/decal_marks.png` (64 x 128) and
`n64/sprites/decal_marks.png` (32 x 64, one-bit alpha: a textured draw there is alpha tested).

From the top: leak, damp foot, soot, crack, moss, paint wear. The leak and the damp foot start
from ambientCG's CC0 leaking sets, the moss from its moss scan and the paint wear's under-coat
from its plaster scan; the soot and the crack are drawn by this script, which places everything.
Each mark fades out before the sides of its strip and keeps 16 rows clear above and below, so a
decal that takes a whole strip shows no edge. The downloads (31 MB) stay in the cache folder,
each held to its SHA-256. Needs the Pillow of `PILLOW` (`pip install pillow==12.3.0`): another
version may resample or encode differently and write other bytes than the committed sheets.
"""
import argparse
import hashlib
import io
import math
import pathlib
import urllib.request
import zipfile

import PIL
from PIL import Image, ImageChops, ImageDraw, ImageFilter

# The version that wrote the committed sheets.
PILLOW = "12.3.0"

ROOT = pathlib.Path(__file__).resolve().parent.parent
WIDTH, HEIGHT, PAD = 1024, 2048, 16
# Name, first row and rows of each strip, as assets/trims/decals.trim.ron declares them.
STRIPS = [
    ("leak", 0, 512),
    ("damp", 512, 384),
    ("soot", 896, 384),
    ("crack", 1280, 256),
    ("moss", 1536, 256),
    ("wear", 1792, 256),
]
# SHA-256 of each download (1K PNG, 2027-01-01): another file under the same name stops the script.
SOURCES = {
    "Leaking003": "c8fe856f5aafb2d4d9dfa3a19ca3757303510f14f3c08ffe7d2be3fa3ffed892",
    "Leaking007": "5568a80e895fb7c73e048f2e5d3b94ae3464ab0104a30a8c7d542b11174fadd8",
    "Moss002": "97010f72c7a32fa1e1242cfe872822c7c8b2ac445b47aa2e53cc877ccb2ec87a",
    "Plaster001": "080f62f6a8b052e4963dfbdaed8b6da86c002d5b1aeea7f82dc27a9a11400aba",
}
AGENT = {"User-Agent": "asset-fetch/1.0"}


def fetch(cache, name):
    """The set's zip, downloaded once and held to its hash."""
    path = cache / f"{name}_1K-PNG.zip"
    if not path.exists():
        url = f"https://ambientcg.com/get?file={name}_1K-PNG.zip"
        with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=120) as r:
            path.write_bytes(r.read())
    data = path.read_bytes()
    got = hashlib.sha256(data).hexdigest()
    if got != SOURCES[name]:
        raise SystemExit(f"{path}: SHA-256 {got}, expected {SOURCES[name]}")
    return zipfile.ZipFile(io.BytesIO(data))


def picture(zipped, name, kind, mode):
    with zipped.open(f"{name}_1K-PNG_{kind}.png") as f:
        img = Image.open(io.BytesIO(f.read()))
        img.load()
    return img.convert(mode)


# --- noise, from the place alone: no generator, the same everywhere ---------------------------


def lattice(x, y, seed):
    h = (x * 374761393 + y * 668265263 + seed * 362437) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return (h ^ (h >> 16)) & 255


def octave(w, h, cw, ch, seed):
    """Smooth noise with one value every cw x ch pixels."""
    gw, gh = w // cw + 4, h // ch + 4
    grid = Image.frombytes("L", (gw, gh), bytes(lattice(x, y, seed) for y in range(gh) for x in range(gw)))
    big = grid.resize((gw * cw, gh * ch), Image.Resampling.BICUBIC)
    return big.crop((cw, ch, cw + w, ch + h)).tobytes()


def fbm(w, h, cell, seed, octaves=4, stretch=1.0):
    """0..1 around 0.5; `stretch` above 1 draws the features taller than wide."""
    out = [0.0] * (w * h)
    total = 0.0
    for i in range(octaves):
        size = max(1, cell >> i)
        amp = 0.55**i
        layer = octave(w, h, size, max(1, round(size * stretch)), seed + 101 * i)
        out = [a + amp * v for a, v in zip(out, layer)]
        total += amp
    return [v / (255.0 * total) for v in out]


def smooth(a, b, x):
    t = min(1.0, max(0.0, (x - a) / (b - a)))
    return t * t * (3.0 - 2.0 * t)


def sides(w, h, margin, seed):
    """0 at the left and right edges, 1 away from them, with a ragged rim."""
    wobble = fbm(w, h, 64, seed, 3)
    out = []
    for y in range(h):
        for x in range(w):
            j = (wobble[y * w + x] - 0.5) * margin * 1.6
            d = min(x, w - 1 - x)
            out.append(smooth(0.0, margin, d + j) * min(1.0, d / 6.0))
    return out


def layer(w, h, color, alpha):
    """An RGBA picture from per-pixel colors (a list, or one color) and alphas 0..1."""
    if isinstance(color, tuple):
        color = [color] * (w * h)
    data = bytearray()
    for (r, g, b), a in zip(color, alpha):
        data += bytes((clamp(r), clamp(g), clamp(b), clamp(a * 255.0)))
    return Image.frombytes("RGBA", (w, h), bytes(data))


def clamp(v):
    return 0 if v < 0 else 255 if v > 255 else int(v + 0.5)


def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def alphas(img):
    return [v / 255.0 for v in img.tobytes()]


def image_of(w, h, values):
    return Image.frombytes("L", (w, h), bytes(clamp(v * 255.0) for v in values))


def flat_normals(w, h):
    return [(0.0, 0.0, 1.0)] * (w * h)


def slopes(w, h, heights, strength):
    """Normals (x right, y up the picture) of a height in pixels' worth of relief."""
    out = []
    for y in range(h):
        for x in range(w):
            left = heights[y * w + max(0, x - 1)]
            right = heights[y * w + min(w - 1, x + 1)]
            up = heights[max(0, y - 1) * w + x]
            down = heights[min(h - 1, y + 1) * w + x]
            nx = -(right - left) * 0.5 * strength
            ny = -(up - down) * 0.5 * strength
            n = math.sqrt(nx * nx + ny * ny + 1.0)
            out.append((nx / n, ny / n, 1.0 / n))
    return out


# --- the six marks: each returns (RGBA of w x h, normals of w x h) ----------------------------


def leak(w, h, src):
    """Water that ran down from a ledge: dirt in streaks, thinner as it goes."""
    z = src("Leaking003")
    opacity = alphas(picture(z, "Leaking003", "Opacity", "L").resize((w, h), Image.Resampling.LANCZOS))
    side = sides(w, h, 150, 11)
    top = fbm(w, h, 40, 12, 3)
    vary = fbm(w, h, 24, 13, 4, stretch=6.0)
    alpha, color = [], []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            fade = smooth(0.0, 44.0, y + (top[i] - 0.5) * 70.0) * min(1.0, y / 6.0)
            a = opacity[i] * 0.86 * side[i] * fade * min(1.0, (h - 1 - y) / 24.0)
            alpha.append(a)
            c = mix((104, 88, 60), (52, 44, 32), smooth(0.15, 0.85, a))
            k = 0.75 + 0.5 * vary[i]
            color.append((c[0] * k, c[1] * k, c[2] * k))
    return layer(w, h, color, alpha), flat_normals(w, h)


def damp(w, h, src):
    """Damp rising from the ground: a dark foot, mottled, under a pale line of salts."""
    z = src("Leaking007")
    raw = picture(z, "Leaking007", "Opacity", "L")
    band = Image.new("L", (w, h), 0)
    band.paste(raw.resize((w, raw.height), Image.Resampling.LANCZOS), (0, h - raw.height))
    stain = alphas(band)
    side = sides(w, h, 170, 21)
    tide = fbm(w, h, 180, 22, 5)
    ragged = fbm(w, h, 22, 23, 4)
    mottle = fbm(w, h, 48, 24, 5)
    salt = fbm(w, h, 7, 25, 3)
    alpha, color = [], []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            up = h - 1 - y
            # How high the damp climbed here.
            top = 165.0 + (tide[x] - 0.5) * 320.0 + (ragged[i] - 0.5) * 60.0
            wet = smooth(-6.0, 40.0, top - up)
            body = wet * (0.42 + 0.3 * smooth(140.0, 0.0, up)) * (0.55 + 0.9 * mottle[i])
            a = min(0.88, max(body, stain[i] * 1.25))
            c = mix((96, 88, 66), (46, 46, 34), smooth(0.2, 0.75, a))
            # The salts where it dried: a broken pale line at the top of it.
            line = math.exp(-(((up - top - 4.0) / 9.0) ** 2)) * smooth(0.45, 0.7, salt[i])
            if line > 0.05:
                c = mix(c, (196, 188, 170), line)
                a = max(a, line * 0.55)
            alpha.append(a * side[i] * smooth(0.0, 16.0, up + (ragged[i] - 0.5) * 22.0) * min(1.0, up / 2.0))
            color.append(c)
    return layer(w, h, color, alpha), flat_normals(w, h)


def soot(w, h, _src):
    """Smoke up a wall from a flame at its foot: dense there, spreading and thinning."""
    side = sides(w, h, 90, 31)
    warp = fbm(w, h, 150, 32, 4)
    curl = fbm(w, h, 40, 33, 4, stretch=3.0)
    puff = fbm(w, h, 80, 34, 5, stretch=2.2)
    lick = fbm(w, h, 28, 36, 3, stretch=3.5)
    grain = fbm(w, h, 5, 35, 2)
    alpha, color = [], []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            t = (h - 1 - y) / (h - 1)
            u = (x - w * 0.5) / (w * 0.5)
            u += (warp[i] - 0.5) * (0.1 + 0.55 * t) + (curl[i] - 0.5) * 0.2 * t
            width = 0.08 + 0.52 * t**0.8
            # Dense low down, thinner the wider it spreads.
            body = math.exp(-((u / width) ** 2) * 1.5) * (1.0 - smooth(0.4, 1.0, t))
            body *= 1.0 - 0.35 * smooth(0.0, 0.7, t)
            # The flame's own foot fades in ragged, not on a line.
            body *= smooth(0.0, 0.3, t + (puff[i] - 0.5) * 0.35) * min(1.0, (h - 1 - y) / 12.0)
            a = body * (0.75 + 0.8 * (puff[i] - 0.4)) * (1.0 + 0.45 * (lick[i] - 0.5)) * (0.88 + 0.24 * grain[i])
            a = min(0.84, max(0.0, a * 1.3))
            alpha.append(a * side[i])
            color.append(mix((66, 56, 46), (22, 19, 16), smooth(0.1, 0.75, a)))
    return layer(w, h, color, alpha), flat_normals(w, h)


def meander(x0, y0, x1, y1, rough, seed, depth):
    """A jagged line from one point to another, by halving."""
    pts = [(x0, y0), (x1, y1)]
    for level in range(depth):
        out = [pts[0]]
        for k, ((ax, ay), (bx, by)) in enumerate(zip(pts, pts[1:])):
            dx, dy = bx - ax, by - ay
            off = (lattice(k, level, seed) - 127.5) / 127.5 * rough
            out.append(((ax + bx) / 2 - dy * off, (ay + by) / 2 + dx * off))
            out.append((bx, by))
        pts = out
        rough *= 0.86
    return pts


def crack_paths(w, h):
    """(points, width in pixels at its start, at its end) of the crack and its branches."""
    mid = h * 0.5
    trunk = (
        meander(w * 0.06, mid - 30, w * 0.36, mid + 14, 0.22, 41, 6)
        + meander(w * 0.36, mid + 14, w * 0.62, mid - 18, 0.25, 42, 6)[1:]
        + meander(w * 0.62, mid - 18, w * 0.94, mid + 26, 0.22, 43, 6)[1:]
    )
    n = len(trunk)
    paths = [(trunk[: n // 2 + 1], 0.6, 6.5), (trunk[n // 2 :], 6.5, 0.5)]
    for j, (at, dx, dy, width) in enumerate(
        [(0.18, 110, -74, 2.6), (0.34, 150, 70, 3.4), (0.55, -90, 82, 2.4), (0.68, 170, -66, 3.6), (0.82, 80, 60, 1.8)]
    ):
        sx, sy = trunk[int(at * (n - 1))]
        end_y = min(h - 12, max(12, sy + dy))
        paths.append((meander(sx, sy, sx + dx, end_y, 0.28, 50 + j, 5), width, 0.35))
    return paths


def draw_paths(w, h, paths, scale, widen=1.0, floor=0.0):
    """The paths' coverage, drawn `scale` times over and averaged down."""
    big = Image.new("L", (w * scale, h * scale), 0)
    d = ImageDraw.Draw(big)
    for pts, w0, w1 in paths:
        for k, (a, b) in enumerate(zip(pts, pts[1:])):
            t = k / max(1, len(pts) - 2)
            jag = 0.55 + lattice(k, len(pts), 61) / 255.0 * 0.9
            width = max(floor, (w0 + (w1 - w0) * t) * jag * widen) * scale
            ends = [(a[0] * scale, a[1] * scale), (b[0] * scale, b[1] * scale)]
            d.line(ends, fill=255, width=max(1, round(width)))
            r = width / 2
            if r >= 1:
                d.ellipse([ends[1][0] - r, ends[1][1] - r, ends[1][0] + r, ends[1][1] + r], fill=255)
    return big.resize((w, h), Image.Resampling.BOX)


def crack(w, h, _src):
    paths = crack_paths(w, h)
    line_img = draw_paths(w, h, paths, 4)
    line = alphas(line_img)
    soft = alphas(line_img.filter(ImageFilter.GaussianBlur(5)))
    lip = alphas(ImageChops.offset(line_img, 0, 2).filter(ImageFilter.GaussianBlur(0.7)))
    chips = fbm(w, h, 9, 44, 3)
    alpha, color = [], []
    for i in range(w * h):
        dark = min(1.0, line[i] * 1.25)
        # Bits broken off beside the wide parts.
        chip = smooth(0.62, 0.68, chips[i]) * smooth(0.1, 0.3, soft[i])
        lit = max(0.0, lip[i] - dark) * 0.55
        grime = min(0.3, soft[i] * 1.1)
        a = grime
        c = (74, 64, 52)
        for over, tone in ((chip * 0.75, (66, 56, 45)), (lit, (214, 203, 182)), (dark, (30, 25, 20))):
            if over > 0.0:
                out = over + a * (1.0 - over)
                c = mix(c, tone, over / out)
                a = out
        alpha.append(a)
        color.append(c)
    groove = line_img.filter(ImageFilter.GaussianBlur(1.6))
    heights = [-v for v in alphas(groove)]
    return layer(w, h, color, alpha), slopes(w, h, heights, 5.0)


def moss(w, h, src):
    """Clumps of moss on a ledge or a foot: dense below, breaking up above."""
    z = src("Moss002")
    tile = picture(z, "Moss002", "Color", "RGB").resize((512, 512), Image.Resampling.LANCZOS)
    ntile = picture(z, "Moss002", "NormalGL", "RGB").resize((512, 512), Image.Resampling.LANCZOS)
    leaves = [tile.getpixel((x % 512, (y + 96) % 512)) for y in range(h) for x in range(w)]
    bumps = [ntile.getpixel((x % 512, (y + 96) % 512)) for y in range(h) for x in range(w)]
    side = sides(w, h, 130, 51)
    clump = fbm(w, h, 110, 52, 5)
    reach = fbm(w, h, 200, 53, 3)
    ragged = fbm(w, h, 13, 54, 3)
    speck = fbm(w, h, 6, 55, 2)
    shade = fbm(w, h, 70, 56, 4)
    alpha = []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            up = (h - 1 - y) / (h - 1)
            m = clump[i] - 0.5 + (ragged[i] - 0.5) * 0.35 + (0.34 + (reach[x] - 0.5) * 1.1 - up) * 0.55
            a = smooth(-0.02, 0.07, m)
            a = max(a, 0.85 * smooth(0.66, 0.74, speck[i]) * smooth(-0.22, -0.02, m))
            foot = smooth(0.0, 14.0, h - 1 - y + (ragged[i] - 0.5) * 24.0) * min(1.0, (h - 1 - y) / 2.0)
            alpha.append(a * side[i] * foot * min(1.0, y / 10.0))
    color = []
    for i, (r, g, b) in enumerate(leaves):
        # Darker and browner than the scan, with yellowed tips where it is thin.
        k = 0.5 + 0.6 * shade[i]
        grey = (r + g + b) / 3.0
        r, g, b = (v * 0.72 + grey * 0.28 for v in (r, g, b))
        c = (r * 0.92 * k + 8, g * 0.72 * k + 8, b * 0.72 * k + 6)
        dry = smooth(0.55, 0.05, alpha[i])
        color.append(mix(c, (104, 96, 52), dry * 0.55))
    mound = image_of(w, h, alpha).filter(ImageFilter.GaussianBlur(3.5))
    lumps = slopes(w, h, alphas(mound), 7.0)
    normals = []
    for i, (r, g, b) in enumerate(bumps):
        a = alpha[i]
        nx = ((r - 128) / 127.0 * 0.9 + lumps[i][0]) * a
        ny = ((g - 128) / 127.0 * 0.9 + lumps[i][1]) * a
        n = math.sqrt(nx * nx + ny * ny + 1.0)
        normals.append((nx / n, ny / n, 1.0 / n))
    return layer(w, h, color, alpha), normals


def wear(w, h, src):
    """Paint that came off in flakes, down to the lime under it."""
    z = src("Plaster001")
    lime = picture(z, "Plaster001", "Color", "RGB").resize((512, 512), Image.Resampling.LANCZOS)
    under = [lime.getpixel((x % 512, y % 512)) for y in range(h) for x in range(w)]
    side = sides(w, h, 120, 71)
    patch = fbm(w, h, 150, 72, 4)
    flake = fbm(w, h, 52, 73, 5)
    tooth = fbm(w, h, 7, 74, 2)
    stain = fbm(w, h, 90, 75, 4)
    mask = []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            v = (y - h * 0.5) / (h * 0.5)
            m = (patch[i] - 0.5) * 0.9 + (flake[i] - 0.5) * 0.9 + (tooth[i] - 0.5) * 0.12
            m += 0.03 - 0.16 * v * v
            # No flake runs to the strip's own edge: it would end in a straight line.
            edge = min(y, h - 1 - y) - 4 + (flake[i] - 0.5) * 60.0
            m -= 0.4 * (1.0 - smooth(0.0, 34.0, edge))
            mask.append(smooth(-0.004, 0.012, m - 0.04) * side[i] * min(1.0, max(0, min(y, h - 1 - y) - 3) / 2.0))
    cover = image_of(w, h, mask)
    # The paint's edge: a soft shadow lies just inside the flake's top and left
    # (light and wide: a dark thin one reads as an ink line)...
    inside = alphas(ImageChops.offset(cover, 2, 3).filter(ImageFilter.GaussianBlur(2.2)))
    # ... and the edge that faces the light, just outside the flake's bottom.
    below = alphas(ImageChops.offset(cover, -1, 3).filter(ImageFilter.GaussianBlur(0.8)))
    alpha, color = [], []
    for i, (r, g, b) in enumerate(under):
        grey = (r + g + b) / 3.0
        k = 0.84 + 0.3 * stain[i] + 0.42 * (tooth[i] - 0.5) + 0.22 * (flake[i] - 0.5)
        c = ((grey * 0.45 + r * 0.55) * 0.93 * k, (grey * 0.45 + g * 0.55) * 0.84 * k, (grey * 0.45 + b * 0.55) * 0.70 * k)
        shadow = max(0.0, mask[i] - inside[i])
        c = mix(c, (128, 112, 90), min(0.7, shadow * 0.8))
        a = mask[i] * 0.96
        # `offset` wraps around, so the lit edge is held inside the strip's margins too.
        row = i // w
        edge = max(0.0, below[i] - mask[i]) * side[i] * min(1.0, max(0, min(row, h - 1 - row) - 3) / 2.0)
        if edge > 0.02:
            out = edge * 0.6 + a * (1.0 - edge * 0.6)
            c = mix(c, (225, 216, 196), edge * 0.6 / out)
            a = out
        alpha.append(a)
        color.append(c)
    step = cover.filter(ImageFilter.GaussianBlur(2.4))
    grain = fbm(w, h, 12, 76, 3)
    heights = [-v + (g - 0.5) * 0.5 * v for v, g in zip(alphas(step), grain)]
    return layer(w, h, color, alpha), slopes(w, h, heights, 2.2)


MARKS = {"leak": leak, "damp": damp, "soot": soot, "crack": crack, "moss": moss, "wear": wear}


# --- the sheets -------------------------------------------------------------------------------


def mean_color(img):
    total, sums = 0, [0, 0, 0]
    for r, g, b, a in zip(*[iter(img.tobytes())] * 4):
        total += a
        sums[0] += r * a
        sums[1] += g * a
        sums[2] += b * a
    return tuple(round(s / max(1, total)) for s in sums)


def bled(img, color):
    """Clear texels take the mark's mean color, so that no filter pulls black into its rim."""
    data = bytearray(img.tobytes())
    for i in range(0, len(data), 4):
        if data[i + 3] == 0:
            data[i : i + 3] = bytes(color)
    return Image.frombytes("RGBA", img.size, bytes(data))


def small(strip, name, div, one_bit):
    """A console's copy of a strip: the same drawing averaged down, its thin lines kept."""
    w, h = strip.width // div, strip.height // div
    tiny = strip.convert("RGBa").resize((w, h), Image.Resampling.BOX).convert("RGBA")
    color = mean_color(strip)
    alpha = list(tiny.getchannel("A").tobytes())
    if name == "crack":
        # Averaged, the line would be gone: it is drawn again, a texel wide.
        paths = [
            ([(x / div, (y + PAD) / div) for x, y in pts], w0 / div, w1 / div)
            for pts, w0, w1 in crack_paths(strip.width, strip.height - 2 * PAD)
        ]
        line = draw_paths(w, h, paths, 8, floor=0.6).tobytes()
        # One bit cuts at a quarter of a texel covered; soft alpha is doubled.
        alpha = [255 if v > 70 else 0 for v in line] if one_bit else [min(255, v * 2) for v in line]
        color = (40, 33, 27)
    if name == "wear":
        # Its mean holds the shadow of the paint's edge, which a texel cannot: the lime alone.
        color = (188, 170, 140)
    gain = {"leak": 1.5, "damp": 1.4, "soot": 1.5}.get(name, 1.1)
    bayer = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
    pixels = list(tiny.get_flattened_data())
    data = bytearray()
    for y in range(h):
        for x in range(w):
            i = y * w + x
            r, g, b, _ = pixels[i]
            a = alpha[i]
            if one_bit and name == "crack":
                c = color
            elif one_bit:
                limit = 0.18 + 0.64 * (bayer[(y % 4) * 4 + x % 4] + 0.5) / 16
                a = 255 if a / 255 * gain > limit else 0
                # One color a mark, darker where it is dense: sixteen serve the sheet.
                dense = alpha[i] * gain > 150 and name in ("leak", "damp", "soot")
                c = tuple(round(v * 0.72) for v in color) if dense else color
            else:
                c = color if name in ("crack", "wear") or a < 8 else (r, g, b)
            data += bytes(c) + bytes([a])
    return Image.frombytes("RGBA", (w, h), bytes(data))


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--cache", type=pathlib.Path, required=True)
    a = p.parse_args()
    if PIL.__version__ != PILLOW:
        p.error(f"needs Pillow {PILLOW}, found {PIL.__version__}")
    a.cache.mkdir(parents=True, exist_ok=True)
    zips = {}

    def src(name):
        if name not in zips:
            zips[name] = fetch(a.cache, name)
        return zips[name]

    sheet = Image.new("RGBA", (WIDTH, HEIGHT))
    normal = Image.new("RGB", (WIDTH, HEIGHT), (128, 128, 255))
    consoles = {"3ds": (16, False), "n64": (32, True)}
    copies = {k: Image.new("RGBA", (WIDTH // d, HEIGHT // d)) for k, (d, _) in consoles.items()}
    for name, y, rows in STRIPS:
        w, h = WIDTH, rows - 2 * PAD
        mark, normals = MARKS[name](w, h, src)
        color = mean_color(mark)
        sheet.paste(color + (0,), (0, y, WIDTH, y + rows))
        sheet.paste(bled(mark, color), (0, y + PAD))
        data = bytearray()
        for i, (nx, ny, nz) in enumerate(normals):
            # Clear texels are flat: nothing there to turn the light.
            if mark.getpixel((i % w, i // w))[3] == 0:
                nx, ny, nz = 0.0, 0.0, 1.0
            data += bytes((clamp(nx * 127 + 128), clamp(ny * 127 + 128), clamp(nz * 127 + 128)))
        normal.paste(Image.frombytes("RGB", (w, h), bytes(data)), (0, y + PAD))
        whole = Image.new("RGBA", (WIDTH, rows), color + (0,))
        whole.paste(mark, (0, PAD))
        for key, (div, one_bit) in consoles.items():
            copies[key].paste(small(whole, name, div, one_bit), (0, y // div))
        print(name, "done", flush=True)
    assets = ROOT / "assets"
    for sub, img, file in [
        ("shared", sheet, "decal_marks.png"),
        ("shared", normal, "decal_marks_n.png"),
        ("3ds", copies["3ds"], "decal_marks.png"),
        ("n64", copies["n64"], "decal_marks.png"),
    ]:
        out = assets / sub / "sprites" / file
        out.parent.mkdir(parents=True, exist_ok=True)
        img.save(out, optimize=True)
        print(out.relative_to(ROOT), out.stat().st_size, "bytes")


if __name__ == "__main__":
    main()
