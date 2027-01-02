# The old street's painted pictures (issue #361): the sheet of leaves and grass, and the
# walls and roof of the consoles' light houses, which are the kit's own parts seen from the
# front. numpy, run by Blender's Python (`cargo xtask blender old-street --paint`).
import math
import os
import struct
import zlib

import numpy as np

from old_street_kit import CELL, HALF, PARTS, PITCH, SLOPE
from old_street_mesh import PLAIN, TILE, newell, rnd, spread


def write_png(path, rgb, alpha=None):
    """RGB or RGBA, 8 bits, top row first. The same picture gives the same bytes."""
    px = np.clip(np.rint(rgb * 255), 0, 255).astype(np.uint8)
    if alpha is not None:
        px = np.dstack([px, np.clip(np.rint(alpha * 255), 0, 255).astype(np.uint8)])
    h, w, n = px.shape
    # Each row as its difference from the row above: smaller than plain rows.
    up = np.vstack([np.zeros((1, w, n), np.uint8), px[:-1]])
    rows = np.hstack([np.full((h, 1), 2, np.uint8), (px - up).reshape(h, w * n)])

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6 if n == 4 else 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows.tobytes(), 9)) + chunk(b"IEND", b""))


def shrink(a, k):
    h, w = a.shape[:2]
    return a.reshape(h // k, k, w // k, k, -1).mean((1, 3))


# ---- leaves ----

def leaves(size=1024):
    """Ivy, a bough, two tufts of grass: one sheet, its alpha a mask."""
    q = size // 2
    sheet, mask = np.zeros((size, size, 3)), np.zeros((size, size))

    def stamp(pic, a, cx, cy, r, turn, shape, color, vein):
        x0, x1, y0, y1 = (int(max(0, cx - r * 1.3)), int(min(q, cx + r * 1.3 + 1)), int(max(0, cy - r * 1.3)), int(min(q, cy + r * 1.3 + 1)))
        if x1 <= x0 or y1 <= y0:
            return
        y, x = np.mgrid[y0:y1, x0:x1]
        dx, dy = (x + 0.5 - cx) / r, (y + 0.5 - cy) / r
        c, s = math.cos(turn), math.sin(turn)
        u, v = dx * c + dy * s, -dx * s + dy * c      # the leaf grows along +u
        t, rr = np.arctan2(v, u), np.hypot(u, v)
        edge = shape(t)
        inside = rr < edge
        shade = np.where(inside, 1.0 - rr / np.maximum(edge, 1e-3) * 0.16 + 0.10 * np.sign(v) * (1 - vein), 0)
        rib = np.exp(-(np.abs(v) / 0.045) ** 2) * (u > -0.5) * 0.30
        col = np.array(color)[None, None] * (shade[..., None]) + rib[..., None] * np.array((0.40, 0.44, 0.22))
        # A little shadow on what lies under the leaf.
        below = (np.hypot(u + 0.10, v + 0.12) < edge * 1.10) & ~inside
        pic[y0:y1, x0:x1][below] *= 0.62
        pic[y0:y1, x0:x1][inside] = col[inside]
        a[y0:y1, x0:x1][inside] = 1.0

    lobes = lambda t: 0.62 + 0.30 * np.abs(np.cos(2.5 * t)) ** 1.5 + 0.14 * np.cos(t)
    oval = lambda t: 1.0 / np.sqrt((np.cos(t) / 0.98) ** 2 + (np.sin(t) / 0.50) ** 2)

    def clump(key, n, r0, r1, shape, green, pale, spreadness, k=q / 512):
        pic, a = np.zeros((q, q, 3)), np.zeros((q, q))
        for i in range(n):
            t = i / n
            ang, rad = 2 * math.pi * rnd(key, i, 1), math.sqrt(rnd(key, i, 2))
            reach = spreadness * (0.80 + 0.20 * math.sin(ang * 3 + key) + 0.10 * math.sin(ang * 7))
            cx, cy = q / 2 + math.cos(ang) * rad * reach * q / 2, q / 2 + math.sin(ang) * rad * reach * q / 2
            b = 0.46 + 0.54 * t
            w = rnd(key, i, 3)
            color = [(green[j] + (pale[j] - green[j]) * w * t) * b for j in range(3)]
            stamp(pic, a, cx, cy, spread(r0, r1, key, i, 4) * k, spread(0, 2 * math.pi, key, i, 5) if shape is oval else math.pi / 2 + spread(-1.1, 1.1, key, i, 5), shape, color, 0.0)
        return pic, a

    def blades(key, n, dry, k=q / 512):
        pic, a = np.zeros((q, q, 3)), np.zeros((q, q))
        yy, xx = np.mgrid[0:q, 0:q]
        up = (q - 0.5 - yy) / q
        for i in range(n):
            t = i / n
            x0 = q / 2 + spread(-0.27, 0.27, key, i, 1) * q
            high, lean = spread(0.45, 0.97, key, i, 2) * (1 - 0.35 * abs(x0 / q - 0.5) / 0.27), spread(-0.36, 0.36, key, i, 3) + (x0 / q - 0.5) * 0.7
            s = np.clip(up / high, 0, 1)
            cx = x0 + lean * q * s ** 1.8
            wide = spread(5.5, 9.5, key, i, 4) * k * (1 - s ** 1.6) + 0.4
            inside = (np.abs(xx + 0.5 - cx) < wide) & (up < high)
            old = rnd(key, i, 5) < dry
            tip = np.array((0.92, 0.82, 0.50) if old else (0.72, 0.82, 0.36))
            base = np.array((0.48, 0.42, 0.25) if old else (0.26, 0.36, 0.13))
            col = (base + (tip - base) * s[..., None]) * (0.62 + 0.38 * t) * np.where(xx + 0.5 < cx, 1.0, 0.80)[..., None]
            pic[inside], a[inside] = col[inside], 1.0
        return pic, a

    quarter = [((0, 0), clump(1, 190, 34, 58, lobes, (0.30, 0.46, 0.15), (0.62, 0.70, 0.28), 0.90)),
               ((0, 1), clump(2, 300, 24, 40, oval, (0.34, 0.48, 0.14), (0.78, 0.76, 0.28), 0.92)),
               ((1, 0), blades(3, 62, 0.16)), ((1, 1), blades(4, 54, 0.42))]
    for (row, col), (pic, a) in quarter:
        mean = pic[a > 0].mean(0)
        pic[a == 0] = mean       # no dark rim where the mask cuts between texels
        sheet[row * q:(row + 1) * q, col * q:(col + 1) * q] = pic
        mask[row * q:(row + 1) * q, col * q:(col + 1) * q] = a
    return sheet, mask


# ---- the light houses' walls ----

SUNNY = np.array((-0.50, -0.62, 0.60))     # where the light of the pictures comes from


class Front:
    """A picture of some parts seen along +y (or down a roof), with a depth of each pixel."""

    def __init__(self, x0, x1, z0, z1, size, textures):
        self.x0, self.z0, self.sx, self.sz = x0, z0, size / (x1 - x0), size / (z1 - z0)
        self.size, self.tex = size, textures
        self.rgb, self.depth = np.zeros((size, size, 3)), np.full((size, size), 1e9)
        self.rgb[:] = (0.3, 0.27, 0.24)

    def add(self, mesh, place=lambda p: p):
        for pts, mat, uvs, cols, _ in mesh.painted():
            pts = [place(p) for p in pts]
            n = np.array(newell(pts))
            if n[1] > -0.02:
                continue
            light = 0.66 + 0.40 * max(0.0, float(n @ (SUNNY / np.linalg.norm(SUNNY))))
            P = np.array([((p[0] - self.x0) * self.sx, (p[2] - self.z0) * self.sz, p[1]) for p in pts])
            U, C = np.array(uvs), np.array([c[:3] for c in cols])
            for i in range(1, len(pts) - 1):
                self.triangle(P[[0, i, i + 1]], U[[0, i, i + 1]], C[[0, i, i + 1]] * light, None if mat in PLAIN else mat)

    def triangle(self, P, U, C, mat):
        lo, hi = np.floor(P[:, :2].min(0)).astype(int), np.ceil(P[:, :2].max(0)).astype(int)
        lo, hi = np.maximum(lo, 0), np.minimum(hi, self.size)
        if (hi <= lo).any():
            return
        (ax, ay), (bx, by), (cx, cy) = P[:, :2]
        area = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay)
        if abs(area) < 1e-9:
            return
        y, x = np.mgrid[lo[1]:hi[1], lo[0]:hi[0]] + 0.5
        w1 = ((x - ax) * (cy - ay) - (cx - ax) * (y - ay)) / area
        w2 = ((bx - ax) * (y - ay) - (x - ax) * (by - ay)) / area
        w0 = 1 - w1 - w2
        z = w0 * P[0, 2] + w1 * P[1, 2] + w2 * P[2, 2]
        view = self.depth[lo[1]:hi[1], lo[0]:hi[0]]
        hit = (w0 >= -1e-6) & (w1 >= -1e-6) & (w2 >= -1e-6) & (z < view)
        if not hit.any():
            return
        w = np.stack([w0[hit], w1[hit], w2[hit]], 1)
        col = w @ C
        if mat in self.tex:
            t = self.tex[mat]
            uv = w @ U
            h, wd = t.shape[:2]
            col = col * t[np.floor(uv[:, 1] * h).astype(int) % h, np.floor(uv[:, 0] * wd).astype(int) % wd]
        view[hit] = z[hit]
        self.rgb[lo[1]:hi[1], lo[0]:hi[0]][hit] = col

    def done(self, shade=True):
        """Darker where something near stands out: a cheap shadow in the corners."""
        rgb = self.rgb
        if shade:
            d, k = self.depth, max(1, self.size // 64)
            dark = np.zeros_like(d)
            for dx, dy in ((k, k), (2 * k, 2 * k), (k, 0), (0, k), (-k, 0), (3 * k, 2 * k)):
                near = np.roll(np.roll(d, -dy, 0), dx, 1)
                dark += np.clip((d - near - 0.02) * 5, 0, 1)
            rgb = rgb * (1 - 0.085 * np.clip(dark, 0, 6))[..., None]
        return np.clip(rgb, 0, 1)[::-1] ** (1 / 1.4)   # light: no sun lifts it on a console


def facades(textures, size=256):
    """`low_upper`, `low_lower` and `low_tiles`, `size` pixels a side, drawn at eight times that."""
    big = size * 4

    def look(names, box=(-HALF, HALF, 0.0, CELL)):
        f = Front(*box, big, textures)
        for name, place in names:
            f.add(PARTS[name](), place)
        return f.done()
    here = lambda p: p
    leaf = lambda p: (p[0] - 0.605, p[1] + 0.17, p[2] + 0.05)
    quarters = {
        "low_upper": [look([("wall_a", here)]), look([("wall_window", here)]), look([("wall_b", here)]), look([("gable", here)], (0.0, 3.0, 0.0, 3.5))],
        "low_lower": [look([("wall_stone_a", here)]), look([("wall_stone_window", here)]), look([("wall_door", here), ("door_leaf", leaf)]),
                      look([("foundation", lambda p: (p[0], p[1] * 0.2, p[2] + 3.0))])],
    }
    out = {}
    for name, (a, b, c, d) in quarters.items():
        out[name] = shrink(np.vstack([np.hstack([a, b]), np.hstack([c, d])]), 8)
    # A roof is seen along its own normal: up the slope is up in the picture.
    c, s = math.cos(PITCH), math.sin(PITCH)
    lay = lambda p: (p[0], -(-p[1] * s + p[2] * c), p[1] * c + p[2] * s)
    f = Front(-HALF, HALF, 0.6, 3.6, big * 2, textures)
    f.add(PARTS["roof_a"](), lay)
    out["low_tiles"] = shrink(f.done(), 8)
    return out


# ---- fallen leaves ----

LITTER = ((0.60, 0.44, 0.15), (0.38, 0.23, 0.10), (0.40, 0.40, 0.13), (0.54, 0.25, 0.09), (0.47, 0.33, 0.14))


def litter(w=512, h=256, over=2):
    """Dry leaves blown against a wall (the top of the sheet is the wall's side): many along the
    top, thinning away from it, each with a little shadow. Soft alpha."""
    ww, hh = w * over, h * over
    pic, a = np.zeros((hh, ww, 3)), np.zeros((hh, ww))
    for i in range(190):
        r = spread(7.0, 13.0, 71, i, 3) * over
        cx = r + rnd(71, i, 1) * (ww - 2 * r)
        # Fewer towards the sheet's two ends, so that no piece of litter ends in a straight line.
        if min(cx, ww - cx) / (0.18 * ww) < rnd(71, i, 7):
            continue
        cy = r + rnd(71, i, 2) ** 2.2 * (hh - 2 * r)
        turn = spread(0, 2 * math.pi, 71, i, 4)
        x0, x1, y0, y1 = int(max(0, cx - r * 1.4)), int(min(ww, cx + r * 1.4 + 1)), int(max(0, cy - r * 1.4)), int(min(hh, cy + r * 1.4 + 1))
        y, x = np.mgrid[y0:y1, x0:x1]
        dx, dy = (x + 0.5 - cx) / r, (y + 0.5 - cy) / r
        c, s = math.cos(turn), math.sin(turn)
        u, v = dx * c + dy * s, -dx * s + dy * c
        # A pointed oval, its edge a little torn.
        t = np.arctan2(v, u)
        edge = (1.0 / np.sqrt((np.cos(t) / 1.0) ** 2 + (np.sin(t) / spread(0.42, 0.62, 71, i, 5)) ** 2)
                * (1.0 + 0.10 * np.sin(7 * t + i)) + 0.16 * np.maximum(0, np.cos(t)) ** 12)
        rr = np.hypot(u, v)
        inside = rr < edge
        below = (np.hypot(u - 0.18 * c - 0.22 * s, v + 0.18 * s - 0.22 * c) < edge) & ~inside
        here, mask = pic[y0:y1, x0:x1], a[y0:y1, x0:x1]
        here[below & (mask > 0.5)] *= 0.6
        bare = below & (mask <= 0.5)
        here[bare], mask[bare] = (0.07, 0.05, 0.03), 0.45
        tone = np.array(LITTER[int(rnd(71, i, 6) * len(LITTER))]) * spread(0.75, 1.1, 71, i, 8)
        rib = np.exp(-(v / 0.06) ** 2) * (u > -0.8) * 0.10
        shade = 1.0 - 0.28 * rr / np.maximum(edge, 1e-3) + 0.12 * np.sign(v)
        here[inside] = np.clip(tone[None, None] * shade[..., None] + rib[..., None], 0, 1)[inside]
        mask[inside] = 1.0
    m = shrink(a, over)[..., 0]
    c = shrink(pic * a[..., None], over) / np.maximum(m, 1e-3)[..., None]
    # (Clear texels keep a leaf's tone, so that a mip level fades to it and not to black.)
    return np.where(m[..., None] > 0, c, np.array(LITTER[1])), m


def load_textures(folder):
    """The sets' colors as arrays with v up, through Blender's reader."""
    import bpy
    out = {}
    for mat in ("stone", "plaster", "brick", "tiles", "planks", "timber"):
        path = os.path.join(folder, f"{mat}_color.png")
        if os.path.exists(path):
            im = bpy.data.images.load(path)
            w, h = im.size
            px = np.empty(w * h * 4, np.float32)
            im.pixels.foreach_get(px)
            out[mat] = px.reshape(h, w, 4)[..., :3].astype(np.float64)
    if "plaster" in out:
        out["dressed"] = out["plaster"]
    return out


def paint(root):
    """Every picture, and the consoles' own sizes of it."""
    shared = os.path.join(root, "assets/shared/old_street")
    color, mask = leaves()
    write_png(os.path.join(shared, "leaf_color.png"), color, mask)
    # (No console draws the leaves, and the manifest gives a sprite to every platform: 8 x 8.)
    for side in ("n64", "3ds"):
        k = len(mask) // 8
        m = shrink(mask, k)[..., 0]
        c = shrink(color * mask[..., None], k) / np.maximum(m, 1e-3)[..., None]
        write_png(os.path.join(root, "assets", side, "old_street/leaf_color.png"), np.where(m[..., None] > 0, c, 0.3), (m > 0.42).astype(float))
    color, mask = litter()
    write_png(os.path.join(shared, "litter.png"), color, mask)
    # (No console draws the marks: 16 x 8.)
    for side in ("n64", "3ds"):
        k = mask.shape[0] // 8
        write_png(os.path.join(root, "assets", side, "old_street/litter.png"), shrink(color, k), (shrink(mask, k)[..., 0] > 0.42).astype(float))
    for name, pic in facades(load_textures(shared)).items():
        write_png(os.path.join(shared, f"{name}.png"), pic)
        write_png(os.path.join(root, "assets/n64/old_street", f"{name}.png"), shrink(pic, 4))
