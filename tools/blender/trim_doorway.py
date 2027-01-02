# The `doorway` trim layout's two sheets and the stone doorway that uses them
# (issue #369, ADR 0125). Original art, generated here: no outside source.
#
#   blender --background --factory-startup --python tools/blender/trim_doorway.py
#
# It reads `assets/trims/doorway.trim.ron` (the strips are its, not this
# file's), paints a dressed-stone and an oak sheet and the one normal map of
# their reliefs into
# assets/{shared,n64,3ds}/trims/ (the normal map into shared only: data maps
# are the PC's and the Web's), builds the doorway, maps every face with
# trim_tools.map_faces and writes assets/shared/models/trim_doorway.glb.
#
# Both sheets carve the same reliefs strip by strip, so one swaps for the
# other. Everything is a function of the numbers here: the noise is a hash of
# integers, and it repeats along the sheet, so the sides tile.
import math
import os
import struct
import sys
import zlib

import bmesh
import bpy
import numpy as np

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
NS = {"__name__": "trino_trim", "REPO": REPO}
for _f in ("trino_export.py", "trim_tools.py"):
    with open(os.path.join(REPO, "tools", "blender", _f), encoding="utf-8") as _h:
        exec(compile(_h.read(), _f, "exec"), NS)
NS["REPO"] = REPO

LAYOUT = NS["load_layout"]("doorway")
W, H = LAYOUT["size"]
PX = LAYOUT["density"]          # pixels per metre


# ---- noise that repeats along x ----

def _hash(ix, iy, seed):
    v = (ix.astype(np.uint64) * 374761393 + iy.astype(np.uint64) * 668265263 + np.uint64(seed) * 2246822519) & np.uint64(0xFFFFFFFF)
    v = ((v ^ (v >> np.uint64(13))) * np.uint64(1274126177)) & np.uint64(0xFFFFFFFF)
    v ^= v >> np.uint64(16)
    return v.astype(np.float64) / 4294967296.0


def noise(x, y, cell_x, cell_y, seed):
    """Value noise 0..1 on cells of (cell_x, cell_y) pixels; repeats every W
    pixels of x when cell_x divides W."""
    period = int(round(W / cell_x))
    fx, fy = x / cell_x, y / cell_y
    ix, iy = np.floor(fx).astype(np.int64), np.floor(fy).astype(np.int64)
    tx, ty = fx - ix, fy - iy
    tx, ty = tx * tx * (3 - 2 * tx), ty * ty * (3 - 2 * ty)
    a = _hash(ix % period, iy + 1000, seed)
    b = _hash((ix + 1) % period, iy + 1000, seed)
    c = _hash(ix % period, iy + 1001, seed)
    d = _hash((ix + 1) % period, iy + 1001, seed)
    return (a + (b - a) * tx) * (1 - ty) + (c + (d - c) * tx) * ty


def fbm(x, y, cell_x, cell_y, seed, octaves=4):
    v, amp, total = 0.0, 1.0, 0.0
    for o in range(octaves):
        cx = max(cell_x / 2 ** o, 1)
        cy = max(cell_y / 2 ** o, 1)
        v = v + amp * noise(x, y, cx, cy, seed + 31 * o)
        total += amp
        amp *= 0.55
    return v / total


def smooth(a, b, t):
    t = np.clip((t - a) / (b - a), 0.0, 1.0)
    return t * t * (3 - 2 * t)


def rounded(d, r):
    """A rounded edge: 0 at the rim (d = 0) to 1 once d >= r."""
    t = np.clip(d / r, 0.0, 1.0)
    return np.sqrt(np.clip(1.0 - (1.0 - t) ** 2, 0.0, 1.0))


def blocks(x, widths):
    """Distance to the nearest joint and the block's index, for blocks of
    `widths` pixels repeating along x (their sum divides W)."""
    period = sum(widths)
    assert W % period == 0, (W, period)
    at = np.mod(x, period)
    edges = np.concatenate([[0], np.cumsum(widths)])
    index = np.searchsorted(edges, at, side="right") - 1
    dist = np.minimum(at - edges[index], edges[index + 1] - at)
    return dist, (np.floor(x / period).astype(np.int64) % (W // period)) * len(widths) + index


# ---- what each strip carves: height in metres, over rows v of the used area ----
# Each gives (height, part) where part numbers the pieces a color varies by and
# groove is 0..1 in joints and holes.

def carve_cornice(x, v, rows):
    t = v / rows
    # From the top: a fillet, a curved crown, teeth, a fillet, a fascia, a bead.
    height = np.where(t < 0.12, 0.034, 0.0)
    crown = (t >= 0.12) & (t < 0.38)
    s = (t - 0.12) / 0.26
    height = np.where(crown, 0.030 * np.cos(s * math.pi * 0.5) ** 0.7 + 0.004, height)
    teeth = (t >= 0.42) & (t < 0.64)
    tooth = np.mod(x, 32)
    edge = np.minimum(np.minimum(tooth - 4, 26 - tooth), np.minimum((t - 0.42) * rows, (0.64 - t) * rows))
    height = np.where(teeth, 0.022 * rounded(np.maximum(edge, 0), 3.0), height)
    height = np.where((t >= 0.38) & (t < 0.42), 0.002, height)
    height = np.where((t >= 0.64) & (t < 0.70), 0.018 * rounded(np.minimum(t - 0.64, 0.70 - t) * rows, 2.5), height)
    fascia = (t >= 0.70) & (t < 0.90)
    height = np.where(fascia, 0.008, height)
    bead = t >= 0.90
    height = np.where(bead, 0.004 + 0.016 * np.sin(np.clip((t - 0.90) / 0.10, 0, 1) * math.pi), height)
    groove = (teeth & (edge <= 0)).astype(float)
    joint, block = blocks(x, [256])
    height = height - 0.006 * (1 - smooth(0.0, 2.0, joint))
    return height, block, np.maximum(groove, 1 - smooth(0.5, 2.0, joint))


def carve_beam(x, v, rows):
    # One long dressed piece with a drafted margin, joints far apart.
    joint, block = blocks(x, [320, 192])
    rim = np.minimum(np.minimum(v, rows - v), joint - 1.5)
    height = 0.016 * rounded(np.maximum(rim, 0), 7.0)
    # The middle stands a little proud of the margin.
    margin = np.minimum(np.minimum(v, rows - v), joint) - 14
    height = height + 0.007 * smooth(0.0, 4.0, margin)
    return height, block, 1 - smooth(0.0, 2.5, rim)


def carve_plank(x, v, rows):
    # Two courses of blocks, their joints staggered.
    course = rows / 2.0
    row = np.minimum((v // course).astype(np.int64), 1)
    u = np.where(row == 0, x, x + 48)
    joint, block = blocks(u, [96, 160, 128, 128])
    inside = v - row * course
    rim = np.minimum(np.minimum(inside, course - inside), joint) - 1.5
    height = 0.018 * rounded(np.maximum(rim, 0), 8.0)
    return height, block + row * 97, 1 - smooth(0.0, 2.5, rim)


def carve_molding(x, v, rows):
    # A twisted rope in a hollow.
    t = v / rows
    body = np.sin(np.clip((t - 0.08) / 0.84, 0, 1) * math.pi) ** 0.6
    twist = np.mod(x + v * 0.9, 32) / 32.0
    strand = np.sin(twist * math.pi) ** 0.35
    height = 0.020 * body * (0.55 + 0.45 * strand) * smooth(0.04, 0.12, t) * smooth(0.04, 0.12, 1 - t)
    groove = np.clip((1 - strand) * body + (1 - body), 0, 1)
    return height, np.zeros_like(x, dtype=np.int64), groove * 0.8


def carve_bevel(x, v, rows):
    # The rounding a chamfer wants across its width.
    t = v / rows
    height = 0.030 * np.sqrt(np.clip(1 - (2 * t - 1) ** 2, 0, 1))
    joint, block = blocks(x, [256])
    height = height - 0.004 * (1 - smooth(0.0, 2.0, joint))
    return height, block, 1 - smooth(0.5, 2.0, joint)


def carve_studs(x, v, rows):
    # A row of round heads on a flat band.
    cx = np.mod(x, 64) - 32
    cy = v - rows / 2.0
    r = np.sqrt(cx * cx + cy * cy)
    radius = rows * 0.34
    head = np.sqrt(np.clip(1 - (r / radius) ** 2, 0, 1))
    height = 0.004 + 0.014 * head
    height = np.where(np.minimum(v, rows - v) < 2, 0.010, height)
    ring = smooth(radius, radius + 1.0, r) * (1 - smooth(radius + 2.0, radius + 4.0, r))
    return height, np.floor(x / 64).astype(np.int64), ring


CARVE = {"cornice": carve_cornice, "beam": carve_beam, "plank": carve_plank,
         "molding": carve_molding, "bevel": carve_bevel, "studs": carve_studs}


# ---- the two materials ----

def stone_color(name, x, y, v, part, groove, height, pitting=0.30):
    base = np.array([0.80, 0.72, 0.59])
    tone = _hash(part, np.full_like(part, 7), 11)[..., None]
    warm = _hash(part, np.full_like(part, 9), 12)[..., None]
    c = base * (0.90 + 0.18 * tone) * (1 + (warm - 0.5) * np.array([0.05, 0.0, -0.06]))
    big = fbm(x, y, 128, 96, 3)[..., None]
    mid = fbm(x, y, 32, 24, 5)[..., None]
    fine = noise(x, y, 2, 2, 8)[..., None]
    c = c * (0.86 + 0.28 * big) * (0.90 + 0.20 * mid) * (0.94 + 0.12 * fine)
    # Pits and shell marks in the limestone, and grime where water stops.
    pits = smooth(0.74, 0.86, noise(x, y, 4, 4, 21) * 0.6 + noise(x, y, 8, 8, 22) * 0.4)[..., None]
    c = c * (1 - pitting * pits)
    stain = smooth(0.55, 0.85, fbm(x, y, 64, 128, 31))[..., None]
    c = c * (1 - 0.16 * stain * np.array([0.8, 0.9, 1.0]))
    mortar = np.array([0.56, 0.51, 0.43]) * (0.85 + 0.3 * noise(x, y, 2, 2, 40))[..., None]
    g = groove[..., None]
    if name in ("beam", "plank"):
        c = c * (1 - g) + mortar * g
    else:
        c = c * (1 - 0.35 * g)
    return c


def oak_color(name, x, y, v, part, groove, height):
    base = np.array([0.50, 0.33, 0.20])
    tone = _hash(part, np.full_like(part, 7), 111)[..., None]
    c = base * (0.82 + 0.36 * tone)
    # Grain: long streaks along the board that wander.
    wander = fbm(x, y, 128, 32, 103) * 9.0 + fbm(x, y, 32, 16, 104) * 3.0
    rings = noise(x, y + wander + part * 13.0, 64, 3.0, 105) * 0.7 + noise(x, y + wander, 16, 1.6, 106) * 0.3
    c = c * (0.62 + 0.76 * rings)[..., None]
    c = c * (0.88 + 0.24 * fbm(x, y, 64, 64, 107))[..., None]
    c = c * (0.93 + 0.14 * noise(x, y, 2, 2, 108))[..., None]
    # Checks: thin dark splits along the grain.
    split = (noise(x, y + wander, 64, 2.0, 109) > 0.86) & (noise(x, y, 128, 8, 110) > 0.55)
    c = c * (1 - 0.45 * split)[..., None]
    # Weathered, greyer on the proud parts.
    grey = c.mean(axis=-1, keepdims=True) * np.array([1.06, 1.02, 0.96])
    wear = smooth(0.45, 0.80, fbm(x, y, 64, 48, 112))[..., None] * 0.55
    c = c * (1 - wear) + grey * wear
    g = groove[..., None]
    c = c * (1 - 0.55 * g)
    if name == "studs":
        cx = np.mod(x, 64) - 32
        cy = v - v.max() / 2.0
        iron = np.array([0.20, 0.19, 0.19]) * (0.8 + 0.5 * noise(x, y, 2, 2, 120))[..., None]
        head = (np.sqrt(cx * cx + cy * cy) < v.max() * 0.34)[..., None]
        c = np.where(head, iron, c)
    return c


SHEETS = {"stone": stone_color, "wood": oak_color}


def street_color(*args):
    """The old street's copy of the stone sheet (issue #361): a wall of small blocks read as
    terrazzo with the doorway's pits, so they are half as dark here."""
    return stone_color(*args, pitting=0.14)


def normals(height):
    """Tangent-space normals (x right, y up the picture, z out) of a height in
    metres that repeats along x."""
    dx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5 * PX
    padded = np.pad(height, ((1, 1), (0, 0)), mode="edge")
    dy = (padded[:-2] - padded[2:]) * 0.5 * PX
    n = np.stack([-dx, -dy, np.ones_like(height)], axis=-1)
    return n / np.linalg.norm(n, axis=-1, keepdims=True)


def blur(a, r):
    k = 2 * r + 1
    wide = np.concatenate([a[:, -r:], a, a[:, :r]], axis=1)
    c = np.cumsum(np.pad(wide, ((0, 0), (1, 0))), axis=1)
    a = (c[:, k:] - c[:, :-k]) / k
    tall = np.pad(a, ((r, r), (0, 0)), mode="edge")
    c = np.cumsum(np.pad(tall, ((1, 0), (0, 0))), axis=0)
    return (c[k:] - c[:-k]) / k


def paint(color_of):
    color = np.zeros((H, W, 3))
    normal = np.zeros((H, W, 3))
    normal[..., 2] = 1.0
    color[:] = (0.5, 0.45, 0.38)
    heights = np.zeros((H, W))
    used = np.zeros(H, dtype=bool)
    for name, s in LAYOUT["strips"].items():
        top, rows = s["y"] + s["pad"], s["h"] - 2 * s["pad"]
        x, y = np.meshgrid(np.arange(W) + 0.5, np.arange(rows) + top + 0.5)
        v = y - top
        height, part, groove = CARVE[name](x, v, float(rows))
        # Grain that shows in the light too.
        height = height + 0.0016 * (fbm(x, y, 16, 16, 51) - 0.5) + 0.0007 * (noise(x, y, 4, 4, 52) - 0.5)
        n = normals(height)
        c = color_of(name, x, y, v, part, groove, height)
        # The relief, baked softly into the color (today's engine has no normal
        # map): hollows darker, edges that face up lighter.
        cavity = np.clip((blur(height, 5) - height) * 45.0, -0.20, 0.45)
        light = np.array([0.0, 0.64, 0.77])
        lit = np.clip((n @ light) / light[2], 0.35, 1.45)
        c = c * (1 - cavity)[..., None] * (0.55 + 0.45 * lit)[..., None]
        c = np.clip(c, 0, 1)
        # The padding repeats the strip's own border.
        pad = s["pad"]
        color[s["y"]:s["y"] + s["h"]] = np.pad(c, ((pad, pad), (0, 0), (0, 0)), mode="edge")
        normal[s["y"]:s["y"] + s["h"]] = np.pad(n, ((pad, pad), (0, 0), (0, 0)), mode="edge")
        heights[s["y"]:s["y"] + s["h"]] = np.pad(height, ((pad, pad), (0, 0)), mode="edge")
        used[s["y"]:s["y"] + s["h"]] = True
    # The height map: black the deepest groove of any strip, white the highest
    # crown, so one `relief_mm` reads it (what no strip uses stays deep).
    low, high = float(heights[used].min()), float(heights[used].max())
    heights = np.where(used[:, None], heights - low, 0.0) / (high - low)
    return color, normal * 0.5 + 0.5, heights, (high - low) * 1000.0


def to_linear(c):
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def to_srgb(c):
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(np.clip(c, 0, 1), 1 / 2.4) - 0.055)


def shrink(img, k, color):
    """Every k x k block as one texel, in linear light for a color."""
    a = to_linear(img) if color else img
    h, w = a.shape[0] // k, a.shape[1] // k
    a = a.reshape(h, k, w, k, 3).mean(axis=(1, 3))
    return to_srgb(a) if color else a


def write_png(path, img):
    data = np.clip(img * 255.0 + 0.5, 0, 255).astype(np.uint8)
    h, w, _ = data.shape
    rows = data.reshape(h, w * 3)
    up = rows.copy()
    up[1:] = rows[1:] - rows[:-1]            # PNG filter 2 (Up), wrapping
    raw = b"".join(b"\x02" + up[i].tobytes() for i in range(h))

    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


# The consoles' sheets: the N64's 64 x 64 (CI4 fits its texture memory), the
# 3DS's 256 x 256.
CONSOLES = {"n64": 8, "3ds": 2}


def save(img, name, color, into="trims"):
    consoles = CONSOLES.items() if color else []
    for folder, k in [("shared", 1), *consoles]:
        a = img if k == 1 else shrink(img, k, color)
        write_png(os.path.join(REPO, "assets", folder, into, f"{name}.png"), a)
    print(f"painted {name}")


def sheets():
    for name, color_of in SHEETS.items():
        color, normal, _, _ = paint(color_of)
        save(color, name, True)
    # The reliefs are the strips', the same on every sheet.
    save(normal, "doorway_n", False)
    color, _, height, relief_mm = paint(street_color)
    save(color, "dressed", True, "old_street")
    # For the relief cut into the street's corner stones and garden wall.
    save(np.repeat(height[..., None], 3, axis=2), "dressed_height", False, "old_street")
    print(f"dressed_height spans {relief_mm:.1f} mm")


# ---- the doorway ----

def rows_m(name):
    s = LAYOUT["strips"][name]
    return (s["h"] - 2 * s["pad"]) / PX


class Builder:
    """Quads by strip. The front looks along -y, the wall is at y = 0."""

    def __init__(self):
        self.verts, self.faces, self.groups = [], [], []

    def quad(self, corners, out, strip, along, align="center"):
        a, b, c = (np.array(corners[i], dtype=float) for i in range(3))
        if np.dot(np.cross(b - a, c - a), np.array(out, dtype=float)) < 0:
            corners = corners[::-1]
        first = len(self.verts)
        self.verts.extend(tuple(float(v) for v in p) for p in corners)
        self.faces.append(tuple(range(first, first + 4)))
        self.groups.append((strip, along, align, len(self.faces) - 1))

    def build(self, name, shade):
        me = bpy.data.meshes.new(name)
        me.from_pydata(self.verts, [], self.faces)
        me.update()
        obj = bpy.data.objects.new(name, me)
        bpy.context.scene.collection.objects.link(obj)
        for strip, along, align, face in self.groups:
            NS["map_faces"](obj, [face], strip, along=along, layout=LAYOUT, align=align)
        colors = me.color_attributes.new("Color", "FLOAT_COLOR", "CORNER")
        for poly in me.polygons:
            poly.use_smooth = False
            for loop in poly.loop_indices:
                k = shade(me.vertices[me.loops[loop].vertex_index].co, poly.normal)
                colors.data[loop].color = (k, k, k, 1.0)
        me.color_attributes.active_color_index = 0
        # A plain material: the sheet is the manifest's `texture`, so the .glb
        # carries no picture.
        me.materials.append(bpy.data.materials.new("trim"))
        return obj


def doorway():
    leg = rows_m("bevel") / math.sqrt(2)      # a 45 degree chamfer as wide as the strip
    half, high = 0.60, 2.12                   # the opening: a door leaf of 1.15 x 2.11 fits
    jamb = rows_m("beam")
    deep = rows_m("molding") + leg            # the reveal takes the rope molding whole
    outer = half + leg + jamb
    b = Builder()
    sill = 0.0

    def box_front(x0, x1, z0, z1, y, strip, along):
        b.quad([(x0, y, z0), (x1, y, z0), (x1, y, z1), (x0, y, z1)], (0, -1, 0), strip, along)

    for side in (-1, 1):
        x_in, x_ch, x_out = side * half, side * (half + leg), side * outer
        # The face of the jamb, the rounded arris, the reveal, the outer side.
        box_front(min(x_ch, x_out), max(x_ch, x_out), sill, high, -deep, "beam", "z")
        b.quad([(x_in, -deep + leg, sill), (x_ch, -deep, sill), (x_ch, -deep, high), (x_in, -deep + leg, high)],
               (-side, -1, 0), "bevel", "z")
        b.quad([(x_in, -deep + leg, sill), (x_in, 0, sill), (x_in, 0, high), (x_in, -deep + leg, high)],
               (-side, 0, 0), "molding", "z")
        b.quad([(x_out, -deep, sill), (x_out, 0, sill), (x_out, 0, high), (x_out, -deep, high)],
               (side, 0, 0), "plank", "z")

    # The lintel, proud of the jambs, its lower arris rounded.
    lx, ld = outer + 0.04, deep + 0.03
    top = high + rows_m("beam")
    box_front(-lx, lx, high + leg, top + leg, -ld, "beam", "x")
    b.quad([(-lx, -ld + leg, high), (lx, -ld + leg, high), (lx, -ld, high + leg), (-lx, -ld, high + leg)],
           (0, -1, -1), "bevel", "x")
    b.quad([(-lx, -ld + leg, high), (lx, -ld + leg, high), (lx, 0, high), (-lx, 0, high)],
           (0, 0, -1), "plank", "x")
    for side in (-1, 1):
        b.quad([(side * lx, -ld, high + leg), (side * lx, 0, high + leg), (side * lx, 0, top + leg),
                (side * lx, -ld, top + leg)], (side, 0, 0), "plank", "z")
    # A band of studs, then the cornice.
    z0 = top + leg
    z1 = z0 + rows_m("studs")
    sx, sd = lx - 0.02, deep
    box_front(-sx, sx, z0, z1, -sd, "studs", "x")
    for side in (-1, 1):
        b.quad([(side * sx, -sd, z0), (side * sx, 0, z0), (side * sx, 0, z1), (side * sx, -sd, z1)],
               (side, 0, 0), "studs", "y")
    cx, cd = lx + 0.12, deep + 0.14
    z2 = z1 + rows_m("cornice")
    box_front(-cx, cx, z1, z2, -cd, "cornice", "x")
    b.quad([(-cx, -cd, z1), (cx, -cd, z1), (cx, 0, z1), (-cx, 0, z1)], (0, 0, -1), "plank", "x")
    b.quad([(-cx, -cd, z2), (cx, -cd, z2), (cx, 0, z2), (-cx, 0, z2)], (0, 0, 1), "plank", "x")
    for side in (-1, 1):
        b.quad([(side * cx, -cd, z1), (side * cx, 0, z1), (side * cx, 0, z2), (side * cx, -cd, z2)],
               (side, 0, 0), "cornice", "y")
    # The step in front, its nose rounded.
    step, sd, rise = outer + 0.10, deep + 0.22, 0.14
    b.quad([(-step, -sd + leg, rise), (step, -sd + leg, rise), (step, 0, rise), (-step, 0, rise)],
           (0, 0, 1), "plank", "x")
    b.quad([(-step, -sd, rise - leg), (step, -sd, rise - leg), (step, -sd + leg, rise), (-step, -sd + leg, rise)],
           (0, -1, 1), "bevel", "x")
    b.quad([(-step, -sd, 0), (step, -sd, 0), (step, -sd, rise - leg), (-step, -sd, rise - leg)],
           (0, -1, 0), "studs", "x")
    for side in (-1, 1):
        b.quad([(side * step, -sd, 0), (side * step, 0, 0), (side * step, 0, rise - leg),
                (side * step, -sd, rise - leg)], (side, 0, 0), "studs", "y")

    def shade(co, normal):
        # Darker at the foot, under what overhangs and deep in the reveal.
        k = 0.78 + 0.22 * min(max(co.z / 0.9, 0.0), 1.0)
        if normal.z < -0.5:
            k *= 0.62
        if abs(normal.x) > 0.9 and abs(co.x) < half + 0.01:
            k *= 0.80 if co.y > -0.05 else 0.95
        if normal.y < -0.5 and high - 0.05 < co.z < high + 0.01:
            k *= 0.88
        return min(k, 1.0)

    return b.build("trim_doorway", shade)


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    if "--no-sheets" not in argv:
        sheets()
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    obj = doorway()
    seen = NS["trim_report"](obj, LAYOUT)
    bad = seen["across"] or seen["padding"] or seen["outside"]
    out = os.path.join(REPO, "assets", "shared", "models", "trim_doorway.glb")
    NS["export_glb"](["trim_doorway"], out, animations=False)
    # The same doorway with one face slid down: what the gate must refuse.
    if "--broken" in argv:
        layer = obj.data.uv_layers.active.data
        for loop in obj.data.polygons[0].loop_indices:
            layer[loop].uv[1] -= 40.0 / H
        NS["export_glb"](["trim_doorway"], argv[argv.index("--broken") + 1], animations=False)
    print("TRINO_TRIM_DOORWAY " + ("FAIL" if bad else "OK"))
    if bad:
        sys.exit(1)


main()
