# The old street's mesh writer (issue #361): plain Python, no Blender, so the kit, the houses'
# far copies and the scene can be made and tested anywhere. `old_street.py` turns a `Mesh`
# into a `.glb`.
#
# Space: metres, Z up, and a part's (x, y, z) is Trino's (x, z, y) in the scene: x stays x,
# y is Trino's +Z, z is up. Faces are counter-clockwise from outside in this space.
#
# Everything is a function of numbers written here: the noise is a hash of integers, never
# `random`, a clock or the order of a set, and points are rounded to 0.1 mm, so two runs
# write the same bytes.
import math

# Metres one repeat of a material's texture covers. They divide the 3 m cell, so a texture
# goes on from a part into its neighbour.
TILE = {
    "stone": 3.0, "plaster": 3.0, "brick": 2.25, "cobbles": 2.0, "tiles": 3.0, "planks": 2.0,
    "timber": 1.0, "dressed": 3.0, "grass": 2.0, "dirt": 1.5, "leaf": 1.0, "glass": 1.0,
    "iron": 1.0, "sky": 1.0, "low_flat": 1.0,
}

# Where the rubble's texture shows one big stone: the middle of each, u, v.
ONE_STONE = [(0.785, 0.64), (0.445, 0.383), (0.25, 0.845), (0.58, 0.67)]

# The glTF materials, in the order a model lists them: a part's ranges are these, less what it
# lacks. Iron, glass and everything flat share one, colored by its vertices.
MATERIALS = ["stone", "dressed", "plaster", "brick", "cobbles", "tiles", "planks", "timber", "grass", "leaf",
             "low_upper", "low_lower", "low_tiles", "sky", "plain"]
PLAIN = {"iron", "glass", "low_flat"}


def rnd(*key):
    """0..1 from whole numbers: the same on every machine."""
    h = 2166136261
    for k in key:
        k = int(k) & 0xFFFFFFFF
        for _ in range(4):
            h = ((h ^ (k & 0xFF)) * 16777619) & 0xFFFFFFFF
            k >>= 8
    h ^= h >> 15
    h = (h * 0x2C1B3C6D) & 0xFFFFFFFF
    h ^= h >> 12
    h = (h * 0x297A2D39) & 0xFFFFFFFF
    h ^= h >> 15
    return h / 4294967296.0


def spread(a, b, *key):
    """A number between a and b."""
    return a + (b - a) * rnd(*key)


def smooth(a, b, x):
    t = max(0.0, min(1.0, (x - a) / (b - a)))
    return t * t * (3.0 - 2.0 * t)


def noise2(x, y, seed=0):
    """Smooth value noise, -1..1."""
    xi, yi = math.floor(x), math.floor(y)
    fx, fy = x - xi, y - yi
    fx, fy = fx * fx * (3 - 2 * fx), fy * fy * (3 - 2 * fy)
    a, b = rnd(xi, yi, seed), rnd(xi + 1, yi, seed)
    c, d = rnd(xi, yi + 1, seed), rnd(xi + 1, yi + 1, seed)
    return ((a + (b - a) * fx) * (1 - fy) + (c + (d - c) * fx) * fy) * 2.0 - 1.0


def fbm(x, y, seed=0, octaves=3):
    v, amp, total = 0.0, 1.0, 0.0
    for o in range(octaves):
        v += amp * noise2(x, y, seed + o * 101)
        total += amp
        amp *= 0.5
        x, y = x * 2.03 + 17.1, y * 2.03 + 5.7
    return v / total


def add(a, b): return (a[0] + b[0], a[1] + b[1], a[2] + b[2])
def sub(a, b): return (a[0] - b[0], a[1] - b[1], a[2] - b[2])
def mul(a, k): return (a[0] * k, a[1] * k, a[2] * k)
def dot(a, b): return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])
def length(a): return math.sqrt(dot(a, a))
def unit(a):
    n = length(a) or 1.0
    return (a[0] / n, a[1] / n, a[2] / n)
def lerp(a, b, t): return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def newell(pts):
    """A polygon's normal, whatever its shape."""
    n = [0.0, 0.0, 0.0]
    for a, b in zip(pts, pts[1:] + pts[:1]):
        n[0] += (a[1] - b[1]) * (a[2] + b[2])
        n[1] += (a[2] - b[2]) * (a[0] + b[0])
        n[2] += (a[0] - b[0]) * (a[1] + b[1])
    return unit(n)


class Place:
    """Turn about Z by `deg` (counter-clockwise from above), then move."""

    def __init__(self, x=0.0, y=0.0, z=0.0, deg=0.0, mirror=False):
        a = math.radians(deg)
        self.p, self.c, self.s, self.deg, self.mirror = (x, y, z), math.cos(a), math.sin(a), deg, mirror

    def __call__(self, p):
        x = -p[0] if self.mirror else p[0]
        return (self.p[0] + x * self.c - p[1] * self.s, self.p[1] + x * self.s + p[1] * self.c, self.p[2] + p[2])


class Mesh:
    """Faces with a material, UVs and a color each corner. Colors multiply the texture:
    display values, 1 = the texture as it is."""

    def __init__(self, name):
        self.name = name
        self.faces = []      # (points, material, uvs, colors, smooth)
        self.sockets = []    # (name, point, facing in degrees about Z)
        self.shade = None    # fn(point, normal, material) -> multiplier or (r, g, b)
        self.leaves = None   # a point: leaves take the light of a ball around it, not each card its own
        self.lift = None     # fn(point) -> point, for a part placed inside another's mesh

    def socket(self, kind, p, deg=0.0):
        """A `snap.<kind>` socket of the kit, facing `deg` degrees counter-clockwise from +x,
        or "up" / "down"."""
        n = sum(1 for s in self.sockets if s[0].split(".")[:2] == ["snap", kind])
        self.sockets.append((f"snap.{kind}" if n == 0 else f"snap.{kind}.{n + 1}", p, deg))

    def mark(self, name, p, deg=0.0):
        """A marker that is not a kit socket: a hinge, a doorway, a flame."""
        self.sockets.append((name, p, deg))

    def face(self, pts, mat, uv=None, col=(1.0, 1.0, 1.0), smooth=True, out=None, at=(0.0, 0.0)):
        """A polygon. `out` flips it to face that way; `uv` is a list, or None for a
        projection in metres along the face's main axis, moved by `at`."""
        pts = [tuple(p) for p in pts]
        n = newell(pts)
        if out is not None and dot(n, out) < 0:
            pts.reverse()
            n = mul(n, -1)
            if uv is not None:
                uv = list(uv)[::-1]
            if isinstance(col, list):
                col = col[::-1]
        if uv is None:
            uv = [project(p, n, mat, at) for p in pts]
        cols = col if isinstance(col, list) else [col] * len(pts)
        self.faces.append((pts, mat, uv, cols, smooth))

    def join(self, other, place=None, tint=None):
        """Another mesh's faces, placed. Its UVs stay."""
        place = place or Place()
        for pts, mat, uv, cols, smooth_ in other.painted():
            pts = [place(p) for p in pts]
            if place.mirror:
                pts, uv, cols = pts[::-1], uv[::-1], cols[::-1]
            if tint:
                k = tint.get(mat, (1, 1, 1))
                cols = [tuple(c[i] * k[i] for i in range(3)) + tuple(c[3:]) for c in cols]
            self.faces.append((pts, mat, uv, cols, smooth_))

    def painted(self):
        """The faces with `shade` worked into their colors."""
        if not self.shade:
            return self.faces
        out = []
        for pts, mat, uv, cols, smooth_ in self.faces:
            n = newell(pts)
            new = []
            for p, c in zip(pts, cols):
                k = self.shade(p, n, mat)
                k = k if isinstance(k, tuple) else (k, k, k)
                new.append(tuple(min(1.0, max(0.0, c[i] * k[i])) for i in range(3)) + tuple(c[3:]))
            out.append((pts, mat, uv, new, smooth_))
        return out

    def triangles(self):
        return sum(len(f[0]) - 2 for f in self.faces)

    # ---- shapes ----

    def stone(self, c, size, mat="dressed", bevel=0.03, jitter=0.015, seed=0, deg=0.0, skip="",
              col=(1.0, 1.0, 1.0), tilt=0.0, smooth=True):
        """A block with cut corners, a little out of true: a quoin, a kerb stone, a cap.
        `skip`: the sides not to make, of "-x+x-y+y-z+z"."""
        hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
        b = min(bevel, hx * 0.45, hy * 0.45, hz * 0.45)
        a, tl = math.radians(deg), math.radians(tilt)
        ca, sa, ct, st = math.cos(a), math.sin(a), math.cos(tl), math.sin(tl)

        def put(p):
            x, y, z = p
            x, z = x * ct - z * st, x * st + z * ct
            return (c[0] + x * ca - y * sa, c[1] + x * sa + y * ca, c[2] + z)

        P = {}
        for i, (sx, sy, sz) in enumerate((x, y, z) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)):
            j = [spread(-jitter, jitter, seed, i, k, 7) for k in range(3)]
            P[sx, sy, sz] = (
                put((sx * hx + j[0], sy * (hy - b) + j[1], sz * (hz - b) + j[2])),
                put((sx * (hx - b) + j[0], sy * hy + j[1], sz * (hz - b) + j[2])),
                put((sx * (hx - b) + j[0], sy * (hy - b) + j[1], sz * hz + j[2])))
        k = spread(0.86, 1.0, seed, 91)
        w = spread(-0.03, 0.03, seed, 92)
        col = (col[0] * k * (1 + w), col[1] * k, col[2] * k * (1 - w))
        at = (rnd(seed, 93) * 3.0, rnd(seed, 94) * 3.0) if mat in ("dressed", "plaster") else (0.0, 0.0)
        sides = [skip[i:i + 2] for i in range(0, len(skip), 2)]
        one = None
        if mat == "stone":   # a stone that stands out of the rubble wears one stone of its texture, as dense as the wall
            middle = ONE_STONE[int(rnd(seed, 95) * len(ONE_STONE)) % len(ONE_STONE)]

            def one(p, n):
                u, v = project(p, n, mat)
                uc, vc = project(c, n, mat)
                return (middle[0] + u - uc, middle[1] + v - vc)

        def quad(pts):
            out = sub(mul(tuple(sum(p[i] for p in pts) for i in range(3)), 1.0 / len(pts)), c)
            uv = None
            if one:
                n = newell(pts)
                if dot(n, out) < 0:
                    n = mul(n, -1)
                uv = [one(p, n) for p in pts]
            self.face(pts, mat, uv, col=col, out=out, smooth=smooth, at=at)

        for axis, name in enumerate("xyz"):
            for s, sign in ((-1, "-"), (1, "+")):
                if sign + name in sides:
                    continue
                ring = []
                for u, v in ((-1, -1), (1, -1), (1, 1), (-1, 1)):
                    k3 = [0, 0, 0]
                    k3[axis], k3[(axis + 1) % 3], k3[(axis + 2) % 3] = s, u, v
                    ring.append(P[tuple(k3)][axis])
                quad(ring)
        for ax, ay, az in ((0, 1, 2), (1, 2, 0), (2, 0, 1)):
            for s in (-1, 1):
                for t in (-1, 1):
                    if ("-+"[s > 0] + "xyz"[ax]) in sides and ("-+"[t > 0] + "xyz"[ay]) in sides:
                        continue
                    k0, k1 = [0, 0, 0], [0, 0, 0]
                    k0[ax], k0[ay], k0[az] = s, t, -1
                    k1[ax], k1[ay], k1[az] = s, t, 1
                    k0, k1 = tuple(k0), tuple(k1)
                    quad([P[k0][ax], P[k1][ax], P[k1][ay], P[k0][ay]])
        for k in P:
            quad(list(P[k]))

    def beam(self, a, b, w, h, up=(0, 0, 1), mat="timber", bend=(0.0, 0.0), seg=4, bevel=0.018, seed=0,
             rough=0.006, ends=True, col=(1.0, 1.0, 1.0), taper=1.0):
        """A squared timber from a to b: `w` across, `h` along `up`, bent by `bend` (across,
        up) metres at its middle, its edges cut and its faces uneven. The grain runs along it."""
        d = unit(sub(b, a))
        side = unit(cross(d, up))
        up = cross(side, d)
        size = length(sub(b, a))
        bv = min(bevel, w * 0.3, h * 0.3)
        hw, hh = w / 2, h / 2
        ring = [(-hw + bv, -hh), (hw - bv, -hh), (hw, -hh + bv), (hw, hh - bv),
                (hw - bv, hh), (-hw + bv, hh), (-hw, hh - bv), (-hw, -hh + bv)]
        around, at = [0.0], rnd(seed, 3) * 4.0
        for p, q in zip(ring, ring[1:] + ring[:1]):
            around.append(around[-1] + math.hypot(q[0] - p[0], q[1] - p[1]))
        k = spread(0.82, 1.0, seed, 5)
        col = tuple(c * k for c in col)
        rows = []
        for i in range(seg + 1):
            t = i / seg
            arch = 4.0 * t * (1.0 - t)
            m = add(lerp(a, b, t), add(mul(side, bend[0] * arch), mul(up, bend[1] * arch)))
            # A beam with open ends meets the next part's: its two end rings have no bumps.
            bumps = 0.0 if not ends and i in (0, seg) else 1.0
            g = (1.0 + (taper - 1.0) * t) * (1.0 + bumps * spread(-0.05, 0.05, seed, i, 1))
            dx, dz = bumps * spread(-rough, rough, seed, i, 2), bumps * spread(-rough, rough, seed, i, 4)
            rows.append([add(m, add(mul(side, p[0] * g + dx), mul(up, p[1] * g + dz))) for p in ring])
        T = TILE[mat]
        for i in range(seg):
            v0, v1 = size * i / seg / T + at, size * (i + 1) / seg / T + at
            for j in range(8):
                n = (j + 1) % 8
                u0, u1 = around[j] / T + at, around[j + 1] / T + at
                self.face([rows[i][n], rows[i][j], rows[i + 1][j], rows[i + 1][n]], mat,
                          [(u1, v0), (u0, v0), (u0, v1), (u1, v1)], col)
        if ends:
            cap = [(p[0] / T + at, p[1] / T + at) for p in ring]
            dark = tuple(c * 0.8 for c in col)
            self.face(rows[0], mat, cap, dark)
            self.face(rows[-1][::-1], mat, cap[::-1], dark)

    def sheet(self, us, vs, at, mat, keep=None, uv=None, col=None, smooth=True, flip=False):
        """A grid of quads: `at(u, v)` gives each point, `keep(u, v)` of a cell's middle says
        whether it is there, `uv(u, v)` and `col(u, v)` its texture place and color."""
        P = [[at(u, v) for v in vs] for u in us]
        for i in range(len(us) - 1):
            for j in range(len(vs) - 1):
                if keep and not keep((us[i] + us[i + 1]) / 2, (vs[j] + vs[j + 1]) / 2):
                    continue
                corner = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)]
                if flip:
                    corner.reverse()
                self.face([P[a][b] for a, b in corner], mat,
                          [uv(us[a], vs[b]) for a, b in corner] if uv else None,
                          [col(us[a], vs[b]) for a, b in corner] if col else (1.0, 1.0, 1.0), smooth)

    def lathe(self, profile, sides, mat, uvs=None, col=(1, 1, 1), smooth=True, center=(0, 0, 0)):
        """(radius, height) points turned about Z."""
        T = TILE[mat]
        for i in range(sides):
            a0, a1 = 2 * math.pi * i / sides, 2 * math.pi * (i + 1) / sides
            for (r0, z0), (r1, z1) in zip(profile, profile[1:]):
                pts = [(r0 * math.cos(a0), r0 * math.sin(a0), z0), (r0 * math.cos(a1), r0 * math.sin(a1), z0),
                       (r1 * math.cos(a1), r1 * math.sin(a1), z1), (r1 * math.cos(a0), r1 * math.sin(a0), z1)]
                R = max(r for r, _ in profile)
                uv = [(a0 * R / T, z0 / T), (a1 * R / T, z0 / T), (a1 * R / T, z1 / T), (a0 * R / T, z1 / T)]
                if mat == "planks":
                    uv = [(v, u) for u, v in uv]
                keep = [k for k in range(4) if not (k in (1, 2) and pts[k] == pts[k - 1 if k == 1 else 3])]
                self.face([add(pts[k], center) for k in keep], mat, [uv[k] for k in keep], col, smooth)


def project(p, n, mat, at=(0.0, 0.0)):
    """A point's texture place, in repeats, by the axis its face looks along most."""
    T = TILE[mat]
    ax, ay, az = abs(n[0]), abs(n[1]), abs(n[2])
    if az > ax and az > ay:
        u, v = p[0], p[1]
    elif ay >= ax:
        u, v = (p[0] if n[1] < 0 else -p[0]), p[2]
    else:
        u, v = (p[1] if n[0] > 0 else -p[1]), p[2]
    if mat == "planks" and az <= max(ax, ay):
        u, v = v, u   # the boards of the texture lie along its width; on a wall they stand
    return (u / T + at[0], v / T + at[1])


def steps(a, b, n):
    return [a + (b - a) * i / n for i in range(n + 1)]
