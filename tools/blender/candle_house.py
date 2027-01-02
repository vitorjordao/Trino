# The candle maker's house on the old street (issue #364, trial 3): a second house, from two
# drawings (front and side, 80 px = 1 m). It wears the town's textures and its mesh writer
# (`old_street_mesh.py`), so it is the same town; the plan is its own.
#
#   blender -b --factory-startup --python-exit-code 1 -P tools/blender/candle_house.py -- [--blockout] [--write]
#                                                  [--drawing front.png side.png out.png] [--review out.png]
# Models go to `assets/shared/models/candle_house/`. `--write` writes the prefab, the block of
# `scenes/old-street.scene.ron` and the manifest's entries (between markers, so the rest of both
# files stays as it was). `--blockout` builds the grey massing under the same names (stage 4).
#
# Space as in the kit: metres, Z up, x to the viewer's right, y into the house; the origin is
# the middle of the drawing's stone wall, on its outer face, at the floor. The drawing's ground
# line is 0.2 m under the floor: a height `h` of the drawing is z = h - 0.2.
import math
import os
import re
import sys

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
ARGS = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []

# The town's exporter (mirroring, linear vertex colors, the trim sheet on dressed stone). Its
# `main` runs on import: ask it for nothing.
_argv, sys.argv = sys.argv, ["blender", "--", "--only", "none"]
import old_street as town          # noqa: E402
sys.argv = _argv

import old_street_kit as kit       # noqa: E402
from old_street_mesh import Mesh, Place, TILE, add, fbm, mul, smooth, spread, steps   # noqa: E402

OUT = os.path.join(REPO, "assets/shared/models/candle_house")
SCENE = os.path.join(REPO, "scenes/old-street.scene.ron")
MANIFEST = os.path.join(REPO, "assets/manifest.toml")

# ---- the drawing, in metres ----

STONE_TOP = 2.4                       # the ground floor's stone (drawing h 2.6)
XR = 3.13                             # the stone's right face; the left one leans (the drawing's batter)
DEEP_Y = 7.21                         # the ground floor, front to back
UX0, UX1, JET = -3.28, 3.48, 0.35     # the upper floor's faces, and how far it stands out at the front
BEAM0, BEAM1 = 2.39, 2.65             # the bressummer
DOOR = (-2.08, -1.02, 0.0, 2.05)      # x0, x1, z0, z1
SHOP = (0.12, 2.33, 0.75, 1.85)       # the shop window
SIDE_LOW = (4.9, 5.51, 0.99, 1.7)     # right side, ground: y0, y1, z0, z1
UP_A = (-0.98, 0.23, 3.29, 4.25)      # front, upper
UP_B = (1.72, 2.53, 3.39, 4.25)
SIDE_UP = (0.70, 1.51, 3.39, 4.25)    # right side, upper: y0, y1, z0, z1
CHIM = (1.72, 2.48, 3.80, 4.56, 9.0)  # x0, x1, y0, y1, top

# The roof: one ridge, a short front slope and the long back one (the catslide of the side
# drawing). The front view gives the heights (ridge 7.8, front eave 4.65 to 4.85), the side
# view the depths (ridge 3.05 m behind the front upper face, back eave 7.94).
RIDGE_Y, RIDGE_Z = 2.70, 7.80
EAVE_F, EAVE_Z = -1.09, 4.85
BACK_Y, BACK_Z = 7.94, 2.93
SAG = 0.15
THICK = 0.19   # the walls end just inside the roof's boards (16 cm, measured across the slope): no slit
EX0, EX1 = -3.73, 3.93                # the roof at its eaves, and at its ridge (the verges lean)
RX0, RX1 = -3.33, 3.53

# The room, inside the walls.
WALL = 0.35
IX0, IX1, IY0, IY1 = -2.76, XR - WALL, WALL, DEEP_Y - WALL

# ---- colors (display values that multiply the town's textures) ----

STONE = (0.88, 0.88, 0.86)            # grayer than the town's rubble: the drawing's
OAK = (0.52, 0.40, 0.32)              # the drawing's dark timber
CLAY = (0.72, 0.60, 0.56)             # a darker roof than the neighbours'
DOORCOL = (0.34, 0.50, 0.42)          # the drawing's dark green door
DRESSED = (0.90, 0.87, 0.84)
IRON = (0.17, 0.16, 0.16)
GLASS = (0.22, 0.29, 0.34)
TALLOW = (0.80, 0.72, 0.52)
WAX = (0.72, 0.54, 0.24)


def left(z):
    """The stone's left face: it leans in 14 cm from the ground to the jetty."""
    return -3.13 + 0.14 * max(0.0, min(1.0, (z + 0.2) / 2.6))


def roof_top(y):
    """The roof's tiles over the line y, without its sag."""
    if y <= RIDGE_Y:
        return EAVE_Z + (RIDGE_Z - EAVE_Z) * (y - EAVE_F) / (RIDGE_Y - EAVE_F)
    return RIDGE_Z + (BACK_Z - RIDGE_Z) * (y - RIDGE_Y) / (BACK_Y - RIDGE_Y)


def sag(x, z):
    t = max(0.0, min(1.0, (x - 0.1) / 3.5)) if x > 0.1 else max(0.0, min(1.0, (0.1 - x) / 3.5))
    return -SAG * (1.0 - t * t) * smooth(BACK_Z, RIDGE_Z, z)


def under_roof(x, y):
    """The underside of the roof."""
    z = roof_top(y)
    return z - THICK + sag(x, z)


def tone(x, z, seed=0, low=0.0, high=None):
    """Value first (stage 8): dark at the foot, under what hangs over, and streaked by rain."""
    k = 1.0 - 0.30 * smooth(0.8, -0.1, z - low)
    if high is not None:
        k *= 1.0 - 0.28 * smooth(0.65, 0.0, high - z)
    k *= 1.0 + 0.10 * fbm(x * 0.9 + seed, z * 0.6, seed + 70)
    k *= 1.0 - 0.18 * max(0.0, fbm(x * 4.0 + seed, z * 0.35, seed + 71))
    return min(1.08, k)


def grid(a, b, step, own=()):
    """From a to b in pieces of at most `step`, cut at `own` too."""
    keys = sorted({a, b, *(v for v in own if a < v < b)})
    out = [keys[0]]
    for p, q in zip(keys, keys[1:]):
        n = max(1, math.ceil((q - p) / step - 1e-6))
        out += [p + (q - p) * i / n for i in range(1, n + 1)]
    return out


def in_any(u, v, holes):
    return any(a < u < b and c < v < d for a, b, c, d in holes)


def wall(m, axis, at, out, us, zs, holes, mat, col, bump=0.0, seed=0, lean=None):
    """A wall in the plane `axis` = `at`, seen towards `out` (+1/-1). `lean(z)` moves the
    plane. Rubble stands out by `bump`, nothing at its borders and openings."""
    u0, u1, z0, z1 = us[0], us[-1], zs[0], zs[-1]

    def edge(u, z):
        e = smooth(0, 0.3, min(u - u0, u1 - u)) * smooth(0, 0.25, z1 - z)
        for a, b, c, d in holes:
            du, dz = max(a - u, u - b), max(c - z, z - d)
            e *= smooth(0.0, 0.22, max(du, dz))
        return e

    def point(u, z):
        off = (lean(z) if lean else at) + out * bump * edge(u, z) * (0.35 + fbm(u * 1.7 + seed, z * 1.7, seed))
        return (u, off, z) if axis == "y" else (off, u, z)

    def uv(u, z):
        s = u if (axis == "y") == (out < 0) else -u
        return (s / TILE[mat], z / TILE[mat])

    flip = (axis == "y") == (out > 0)
    m.sheet(us, zs, point, mat, keep=lambda u, z: not in_any(u, z, holes), uv=uv, col=col, flip=flip)


def box(m, x0, x1, y0, y1, z0, z1, mat, col=(1, 1, 1), skip="", bevel=0.012, jitter=0.002, seed=1):
    m.stone(((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2), (x1 - x0, y1 - y0, z1 - z0), mat, bevel, jitter, seed, col=col, skip=skip)


def timber(m, a, b, w, h, up=(0, -1, 0), bend=0.0, seed=1, col=OAK, ends=True, seg=None):
    length = math.dist(a, b)
    m.beam(a, b, w, h, up=up, bend=(bend, 0), seg=seg or max(1, int(length / 1.1)), col=col, seed=seed, ends=ends)


def candle(m, x, y, top, length, r=0.018, col=TALLOW, wick=True):
    """A dipped candle, hanging by its wick from `top` (or standing on it, if wick is False)."""
    z1 = top - (0.07 if wick else 0.0)
    m.lathe([(0.0, z1 - length), (r, z1 - length + 0.01), (r * 0.7, z1 - 0.01), (0.0, z1)], 5, "iron", col=col, center=(x, y, 0))
    if wick:
        m.beam((x, y, z1 - 0.005), (x, y, top), 0.006, 0.006, up=(0, -1, 0), mat="iron", seg=1, bevel=0.001, rough=0, col=(0.72, 0.66, 0.50), ends=False, seed=3)


def side_panes(m, x, y0, y1, z0, z1, deg, cols=3, rows=4):
    """`kit.panes` in a wall that looks along x: deg 90 looks to +x, -90 to -x."""
    q = Mesh("panes")
    half = (y1 - y0) / 2
    kit.panes(q, -half, half, z0, z1, 0.0, cols, rows, inside=True)
    m.join(q, Place(x, (y0 + y1) / 2, 0.0, deg))


# ---- the ground floor: stone, its openings, the chimney, the step ----

def ground():
    m = Mesh("candle_ground")
    stone = lambda seed: (lambda u, z: mul(STONE, tone(u, z, seed, low=0.0, high=STONE_TOP + 0.1)))
    zs = grid(-1.8, STONE_TOP, 0.4, own=(0.0, 0.75, 1.85, 2.05, 0.99, 1.7))
    # front: the left edge leans, so its u runs from the lean at each height
    holes = [(DOOR[0], DOOR[1], -0.01, DOOR[3]), SHOP]

    def front_x(u, z):
        return left(z) + (u + 3.13) / (DOOR[0] + 3.13) * (DOOR[0] - left(z)) if u < DOOR[0] else u
    q = Mesh("front")
    wall(q, "y", 0.0, -1, grid(-3.13, XR, 0.35, own=(DOOR[0], DOOR[1], SHOP[0], SHOP[1])), zs, holes, "stone", stone(1), bump=0.04, seed=3)
    for pts, mat, uv, cols, sm in q.faces:
        m.faces.append(([(front_x(p[0], p[2]), p[1], p[2]) for p in pts], mat, uv, cols, sm))
    wall(m, "x", XR, +1, grid(0.0, DEEP_Y, 0.45, own=SIDE_LOW[:2]), zs, [SIDE_LOW], "stone", stone(2), bump=0.04, seed=5)
    wall(m, "x", None, -1, grid(0.0, DEEP_Y, 0.9), zs, [], "stone", stone(3), bump=0.03, seed=7, lean=left)
    q = Mesh("back")
    wall(q, "y", DEEP_Y, +1, grid(-3.13, XR, 1.0), zs, [], "stone", stone(4), bump=0.03, seed=9)
    for pts, mat, uv, cols, sm in q.faces:
        m.faces.append(([(left(p[2]) + (p[0] + 3.13) / (XR + 3.13) * (XR - left(p[2])), p[1], p[2]) for p in pts], mat, uv, cols, sm))
    # Dressed corners, as the town's walls have them: long and short in turn.
    for cx, cy, sx, sy in ((None, 0.0, -1, -1), (XR, 0.0, 1, -1), (XR, DEEP_Y, 1, 1), (None, DEEP_Y, -1, 1)):
        z, i = -0.9, 0
        while z < STONE_TOP - 0.05:
            h = min(spread(0.24, 0.34, i, int(sx * 3 + sy), 200), STONE_TOP - z)
            if STONE_TOP - z - h < 0.14:
                h = STONE_TOP - z
            a, b = (0.46, 0.26) if i % 2 == 0 else (0.26, 0.46)
            x = (left(z + h / 2) if cx is None else cx)
            m.stone((x - sx * (a / 2 - 0.045), cy - sy * (b / 2 - 0.045), z + h / 2), (a, b, h - 0.012), "dressed", 0.03, 0.01,
                    300 + i + int(sx * 17 + sy * 5), col=mul(DRESSED, tone(x, z + h / 2, 5)))
            z, i = z + h, i + 1
    # The door: jambs of cut stone, the drawing's wooden lintel, a threshold.
    for s, x in ((-1, DOOR[0]), (1, DOOR[1])):
        for i, h in enumerate((0.55, 0.42, 0.58, 0.50)):
            z = sum((0.55, 0.42, 0.58, 0.50)[:i])
            w = 0.24 if (i + (s > 0)) % 2 else 0.16
            m.stone((x + s * w / 2, 0.13, z + h / 2), (w, 0.34, h - 0.012), "dressed", 0.022, 0.006, 320 + i * 2 + (s > 0), col=DRESSED, skip="+y")
    timber(m, (-2.23, 0.07, 2.135), (-0.87, 0.07, 2.135), 0.22, 0.19, up=(0, 0, 1), seed=331)
    m.stone(((DOOR[0] + DOOR[1]) / 2, 0.14, -0.07), (1.30, 0.44, 0.14), "dressed", 0.03, 0.008, 332, col=mul(DRESSED, 0.85))
    # Its step down to the street, and a worn one under it.
    m.stone(((DOOR[0] + DOOR[1]) / 2, -0.30, -0.44), (1.45, 0.50, 0.54), "dressed", 0.045, 0.012, 333, col=mul(DRESSED, 0.80), skip="+y-z")
    # Reveals: the wall's thickness shows in each opening.
    for x0, x1, z0, z1 in (DOOR, SHOP):
        for x, s in ((x0, 1), (x1, -1)):
            m.sheet([0.0, WALL], grid(z0, z1, 0.5), lambda y, z, x=x: (x, y, z), "dressed", col=lambda y, z: mul(DRESSED, 0.7), flip=s < 0)
        m.sheet(grid(x0, x1, 0.6), [0.0, WALL], lambda x, y, z1=z1: (x, y, z1), "dressed", col=lambda x, y: mul(DRESSED, 0.6), flip=True)
        if z0 > 0:
            m.sheet(grid(x0, x1, 0.6), [0.0, WALL], lambda x, y, z0=z0: (x, y, z0), "dressed", col=lambda x, y: mul(DRESSED, 0.8))
    # The shop window: leaded glass set back, and the drawing's stall board.
    kit.panes(m, SHOP[0], (SHOP[0] + SHOP[1]) / 2, SHOP[2], SHOP[3], 0.20, 3, 4)
    kit.panes(m, (SHOP[0] + SHOP[1]) / 2, SHOP[1], SHOP[2], SHOP[3], 0.20, 3, 4)
    box(m, 0.02, 2.43, -0.24, 0.20, 0.59, 0.75, "timber", mul(OAK, 1.12), bevel=0.02, jitter=0.004, seed=340)
    for x in (0.22, 2.23):   # the board rests on two brackets
        m.beam((x, 0.0, 0.25), (x, -0.20, 0.57), 0.08, 0.07, up=(1, 0, 0), col=OAK, seed=int(x * 10), seg=1)
    timber(m, (0.0, 0.05, 1.93), (2.45, 0.05, 1.93), 0.20, 0.16, up=(0, 0, 1), seed=341)
    # A candle maker's window: bunches under the lintel, thick ones on the board.
    m.beam((0.18, -0.10, 1.82), (2.27, -0.10, 1.82), 0.03, 0.03, col=OAK, seed=342, seg=1)
    # Four bunches of uneven dips, each tied at the rod.
    for b, (at, many, long) in enumerate(((0.36, 6, 0.44), (0.86, 4, 0.30), (1.47, 7, 0.38), (2.02, 3, 0.47))):
        for i in range(many):
            x = at + (i - (many - 1) / 2) * 0.036 + spread(-0.006, 0.006, b, i, 343)
            candle(m, x, -0.10 + (i % 2) * 0.035 - 0.017, 1.815 - spread(0.0, 0.05, b, i, 344), long * spread(0.82, 1.0, b, i, 345), 0.016,
                   mul(TALLOW, spread(0.86, 1.04, b, i, 346)))
        box(m, at - 0.025, at + 0.025, -0.135, -0.065, 1.775, 1.805, "iron", (0.42, 0.32, 0.22), bevel=0.006, seed=347 + b)
    for i, (x, h) in enumerate(((0.28, 0.24), (0.40, 0.17), (0.50, 0.29), (1.75, 0.20), (1.90, 0.31), (2.04, 0.15), (2.16, 0.23))):
        candle(m, x, -0.10, 0.75 + h, h, 0.036, WAX if i % 3 == 0 else TALLOW, wick=False)
    # The small window on the downhill side.
    y0, y1, z0, z1 = SIDE_LOW
    side_panes(m, XR - 0.18, y0, y1, z0, z1, 90, 2, 3)
    for y, s in ((y0, 1), (y1, -1)):
        m.sheet([XR - WALL, XR], [z0, z1], lambda x, z, y=y: (x, y, z), "dressed", col=lambda x, z: mul(DRESSED, 0.7), flip=s > 0)
    m.stone((XR - 0.07, (y0 + y1) / 2, z0 - 0.07), (0.26, y1 - y0 + 0.22, 0.13), "dressed", 0.02, 0.006, 346, col=DRESSED)
    m.stone((XR - 0.09, (y0 + y1) / 2, z1 + 0.10), (0.22, y1 - y0 + 0.30, 0.19), "dressed", 0.02, 0.006, 347, col=DRESSED)
    # The chimney: gray stone, as the drawing has it, with its cap.
    x0, x1, y0, y1, top = CHIM
    base = roof_top(y1) - 0.5
    chim = lambda u, z: mul(STONE, 1.02 - 0.45 * smooth(8.2, 8.8, z))
    czs = grid(base, top - 0.21, 0.6)
    wall(m, "y", y0, -1, grid(x0, x1, 0.4), czs, [], "stone", chim, bump=0.015, seed=21)
    wall(m, "y", y1, +1, grid(x0, x1, 0.4), czs, [], "stone", chim, bump=0.015, seed=22)
    wall(m, "x", x0, -1, grid(y0, y1, 0.4), czs, [], "stone", chim, bump=0.015, seed=23)
    wall(m, "x", x1, +1, grid(y0, y1, 0.4), czs, [], "stone", chim, bump=0.015, seed=24)
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    m.stone((cx, cy, top - 0.105), (0.96, 0.96, 0.21), "dressed", 0.03, 0.008, 350, col=mul(DRESSED, 0.9))
    for s in (-1, 1):   # the flues' dark mouths
        x = cx + s * 0.19
        m.face([(x - 0.12, cy - 0.16, top + 0.002), (x + 0.12, cy - 0.16, top + 0.002), (x + 0.12, cy + 0.16, top + 0.002), (x - 0.12, cy + 0.16, top + 0.002)],
               "iron", col=(0.06, 0.05, 0.05), out=(0, 0, 1))
    return m


# ---- the upper floor: oak frame and plaster ----

def plaster_wall(m, point, uvf, us, ztop, holes, seed, z0=BEAM1):
    """A plaster sheet from z0 up to `ztop(u)`, cut at the holes: `point(u, z)`."""
    for a, b in zip(us, us[1:]):
        ha, hb = ztop(a), ztop(b)
        cuts = sorted({z0, *(v for h in holes if h[0] - 1e-6 < a and b < h[1] + 1e-6 for v in h[2:])})
        spans = []
        if len(cuts) == 3:                       # a window in this column
            spans = [(z0, cuts[1]), (cuts[2], None)]
        else:
            spans = [(z0, None)]
        for lo, hi in spans:
            ta, tb = (hi, hi) if hi is not None else (ha, hb)
            n = max(1, math.ceil((max(ta, tb) - lo) / 0.5))
            for i in range(n):
                za0, zb0 = lo + (ta - lo) * i / n, lo + (tb - lo) * i / n
                za1, zb1 = lo + (ta - lo) * (i + 1) / n, lo + (tb - lo) * (i + 1) / n
                uz = ((a, za0), (b, zb0), (b, zb1), (a, za1))
                pts = [point(u, z) for u, z in uz]
                cols = [mul((1.0, 0.98, 0.95), tone(u, z, seed, low=z0, high=ztop(u))) for u, z in uz]
                m.face(pts, "plaster", [uvf(u, z) for u, z in uz], cols)


def upper():
    m = Mesh("candle_upper")
    front = -JET
    back = DEEP_Y
    t = TILE["plaster"]
    # ---- the bressummer, the side and back sills, the joists' ends under the front
    timber(m, (-3.33, front + 0.06, 2.52), (3.53, front + 0.06, 2.52), 0.28, 0.26, up=(0, 0, 1), bend=0.0, seed=401, col=mul(OAK, 1.05))
    for x, s in ((UX0 + 0.06, -1), (UX1 - 0.06, 1)):
        timber(m, (x, front, 2.52), (x, back, 2.52), 0.22, 0.25, up=(0, 0, 1), seed=402 + s)
    timber(m, (UX0, back - 0.06, 2.52), (UX1, back - 0.06, 2.52), 0.22, 0.25, up=(0, 0, 1), seed=405)
    x, i = -2.95, 0
    while x < 3.2:
        m.beam((x, front - 0.04 - spread(0, 0.04, i, 406), 2.31), (x, 0.08, 2.31), 0.15, 0.17, col=OAK, seed=407 + i, seg=1, bevel=0.028)
        x, i = x + spread(0.56, 0.66, i, 408), i + 1
    m.sheet(grid(UX0, UX1, 1.2), [front, 0.04], lambda x, y: (x, y, 2.395), "planks", flip=True, col=lambda x, y: (0.40, 0.33, 0.27))
    for x, s in ((-2.9, -1), (3.05, 1)):   # curved brackets carry the corners
        m.beam((x, -0.02, 1.86), (x, front + 0.05, 2.38), 0.15, 0.12, up=(1, 0, 0), bend=(0, 0.0), col=OAK, seed=420 + s, seg=3)
    # ---- front wall
    ftop = lambda x: under_roof(x, front) + 0.03
    xs = grid(UX0, UX1, 0.6, own=(UP_A[0], UP_A[1], UP_B[0], UP_B[1]))
    plaster_wall(m, lambda x, z: (x, front, z), lambda x, z: (x / t, z / t), xs, ftop, [UP_A, UP_B], 11)
    yf = front - 0.015
    for k, (a, b) in enumerate(((-3.28, -3.09), (-1.48, -1.29), (0.92, 1.11), (3.28, 3.48))):   # the drawing's posts
        c = (a + b) / 2 + (0.005 if k == 0 else -0.005 if k == 3 else 0)
        timber(m, (c, yf, 2.65), (c + spread(-0.015, 0.015, k, 430), yf, ftop(c) - 0.05), b - a, 0.11, bend=spread(-0.025, 0.025, k, 431), seed=432 + k)
    timber(m, (UX0, yf - 0.004, 4.675), (UX1, yf - 0.004, 4.675), 0.13, 0.115, up=(0, -1, 0), seed=440)
    timber(m, (-3.02, yf - 0.009, 2.70), (-1.66, yf - 0.009, 4.62), 0.15, 0.10, bend=0.03, seed=441)   # the brace
    for k, (x0, x1, z0, z1) in enumerate((UP_A, UP_B)):
        kit.panes(m, x0, x1, z0, z1, front + 0.07, 3 if k == 0 else 2, 4, inside=False)
        timber(m, (x0 - 0.09, front - 0.07, z0 - 0.05), (x1 + 0.09, front - 0.07, z0 - 0.05), 0.20, 0.09, up=(0, 0, 1), seed=442 + k, col=mul(OAK, 1.1))
        timber(m, (x0 - 0.05, front - 0.02, z1 + 0.035), (x1 + 0.05, front - 0.02, z1 + 0.035), 0.10, 0.075, up=(0, 0, 1), seed=444 + k)
        for xx, s in ((x0, -1), (x1, 1)):
            timber(m, (xx + s * 0.03, front - 0.012, z0), (xx + s * 0.03, front - 0.012, z1), 0.065, 0.07, seed=446 + k * 2 + (s > 0))
        for xx, s in ((x0, 1), (x1, -1)):   # reveals
            m.sheet([front, front + 0.09], [z0, z1], lambda y, z, xx=xx: (xx, y, z), "plaster", col=lambda y, z: (0.55, 0.52, 0.48), flip=s < 0)
        m.sheet([x0, x1], [front, front + 0.09], lambda x, y, z1=z1: (x, y, z1), "plaster", col=lambda x, y: (0.45, 0.42, 0.40), flip=True)
    # ---- the right and left sides: the gables go up into the roof
    ys = sorted(set(grid(front, back, 0.75, own=(SIDE_UP[0], SIDE_UP[1], RIDGE_Y))))
    for x, s, holes in ((UX1, 1, [SIDE_UP]), (UX0, -1, [])):
        top = lambda y, x=x: under_roof(x, y) + 0.04
        uvf = (lambda y, z: (y / t, z / t)) if s > 0 else (lambda y, z: (-y / t, z / t))
        q = Mesh("side")
        plaster_wall(q, lambda y, z, x=x: (x, y, z), uvf, ys, top, holes, 12 + s)
        for pts, mat, uv, cols, sm in q.faces:
            if s < 0:
                pts, uv, cols = pts[::-1], uv[::-1], cols[::-1]
            m.faces.append((pts, mat, uv, cols, sm))
        xo = x + s * 0.015
        timber(m, (xo, front, 4.70), (xo, 5.6 if s > 0 else 5.2, 4.70), 0.19, 0.11, up=(s, 0, 0), seed=450 + s)
        timber(m, (xo + s * 0.005, 2.69, 2.65), (xo + s * 0.005, 2.69, under_roof(x, 2.69) - 0.02), 0.19, 0.115, up=(s, 0, 0), bend=0.02, seed=452 + s)
        for k, yy in enumerate((front + 0.08, back - 0.09)):
            timber(m, (x - s * 0.03, yy, 2.65), (x - s * 0.03, yy, under_roof(x, yy)), 0.17, 0.17, up=(s, 0, 0), seed=455 + s + k * 7)
        if s < 0:   # the drawing shows no left side: a brace, as the front has
            timber(m, (xo - 0.002, 6.6, 2.70), (xo - 0.002, 4.4, 4.62), 0.15, 0.09, up=(s, 0, 0), bend=0.03, seed=459)
    y0, y1, z0, z1 = SIDE_UP
    side_panes(m, UX1 - 0.07, y0, y1, z0, z1, 90, 2, 4)
    timber(m, (UX1 + 0.06, y0 - 0.09, z0 - 0.05), (UX1 + 0.06, y1 + 0.09, z0 - 0.05), 0.18, 0.09, up=(0, 0, 1), seed=461, col=mul(OAK, 1.1))
    timber(m, (UX1 + 0.01, y0 - 0.05, z1 + 0.035), (UX1 + 0.01, y1 + 0.05, z1 + 0.035), 0.10, 0.075, up=(0, 0, 1), seed=462)
    for y, k in ((y0 - 0.03, 0), (y1 + 0.03, 1)):
        timber(m, (UX1 + 0.012, y, z0), (UX1 + 0.012, y, z1), 0.065, 0.07, up=(1, 0, 0), seed=463 + k)
    for y, s in ((y0, 1), (y1, -1)):
        m.sheet([UX1 - 0.09, UX1], [z0, z1], lambda x, z, y=y: (x, y, z), "plaster", col=lambda x, z: (0.55, 0.52, 0.48), flip=s > 0)
    # ---- the back
    btop = lambda x: under_roof(x, back) + 0.04
    q = Mesh("back")
    plaster_wall(q, lambda x, z: (x, back, z), lambda x, z: (-x / t, z / t), grid(UX0, UX1, 1.1), btop, [], 14)
    for pts, mat, uv, cols, sm in q.faces:
        m.faces.append((pts[::-1], mat, uv[::-1], cols[::-1], sm))
    # ---- the sign: a board with three candles, on an iron arm between door and window
    sx, z = -0.42, 2.18
    m.beam((sx, -0.02, z), (sx, -0.88, z), 0.03, 0.04, up=(0, 0, 1), mat="iron", col=IRON, seg=1, seed=470, rough=0)
    m.beam((sx, -0.02, z - 0.36), (sx, -0.46, z - 0.02), 0.02, 0.02, up=(1, 0, 0), mat="iron", col=IRON, seg=1, seed=471, rough=0)
    for y in (-0.40, -0.78):
        m.beam((sx, y, z - 0.10), (sx, y, z), 0.008, 0.008, up=(0, -1, 0), mat="iron", col=IRON, seg=1, seed=472, rough=0, ends=False)
    box(m, sx - 0.025, sx + 0.025, -0.86, -0.32, z - 0.62, z - 0.10, "planks", (0.30, 0.42, 0.36), bevel=0.012, seed=473)
    for face in (-1, 1):
        for k, (y, h) in enumerate(((-0.72, 0.24), (-0.59, 0.32), (-0.46, 0.20))):
            fx = sx + face * 0.034
            box(m, fx - 0.008, fx + 0.008, y - 0.028, y + 0.028, z - 0.54, z - 0.54 + h, "iron", TALLOW, bevel=0.004, seed=474 + k)
            box(m, fx - 0.008, fx + 0.008, y - 0.015, y + 0.015, z - 0.52 + h, z - 0.46 + h, "iron", (0.98, 0.66, 0.20), bevel=0.004, seed=477 + k)
    return m


# ---- the roof ----

def roof_x(s, side, back=False):
    """The roof's edge at the fraction `s` of the way from its eave to its ridge. The catslide's
    verges run straight: the front drawing shows nothing of it beside the walls."""
    if back:
        return RX0 if side < 0 else RX1
    return EX0 + (RX0 - EX0) * s if side < 0 else EX1 + (RX1 - EX1) * s


def on_slope(x, s, back, lift=0.0):
    """A point of the roof: x across it (at its true place), s from eave (0) to ridge (1)."""
    y0, z0 = (BACK_Y, BACK_Z) if back else (EAVE_F, EAVE_Z)
    y, z = y0 + (RIDGE_Y - y0) * s, z0 + (RIDGE_Z - z0) * s
    n = math.hypot(RIDGE_Y - y0, RIDGE_Z - z0)
    d = ((RIDGE_Y - y0) / n, (RIDGE_Z - z0) / n)
    ny, nz = (-d[1], d[0]) if not back else (d[1], -d[0])
    return (x, y + ny * lift, z + nz * lift + sag(x, z))


def slope(m, back, seed):
    y0, z0 = (BACK_Y, BACK_Z) if back else (EAVE_F, EAVE_Z)
    length = math.hypot(RIDGE_Y - y0, RIDGE_Z - z0)
    courses = round(length / 0.31)
    for i in range(courses):
        s0, s1 = max(0.0, i / courses - 0.004), min(1.0, (i + 1.18) / courses)
        xa, xb = roof_x(i / courses, -1, back), roof_x(i / courses, 1, back)
        n = max(1, round((xb - xa) / 0.27))
        shift = 0.5 if i % 2 else 0.0
        for k in range(n + (1 if shift else 0)):
            a, b = xa + (xb - xa) * max(0.0, k - shift) / n, xa + (xb - xa) * min(n, k + 1 - shift) / n
            if b - a < 0.04:
                continue
            key = (seed, i, k)
            edge = k == 0 or b > xb - 0.02
            lift = spread(0.0, 0.015, *key, 2)
            slip = 0.0 if edge else spread(-0.012, 0.012, *key, 1) / length
            t = spread(0.72, 1.08, *key, 4) * (1.0 + 0.14 * fbm(a * 0.6, i * 0.22, seed + 7))
            moss = max(0.0, fbm(a * 0.8 + 9, i * 0.25, seed + 12)) * (0.6 if back else 0.35) * (1.0 - i / courses)
            w = spread(-0.05, 0.05, *key, 5)
            c = (CLAY[0] * t * (1 + w) * (1 - 0.5 * moss), CLAY[1] * t * (1 - 0.05 * moss), CLAY[2] * t * (1 - w) * (1 - 0.45 * moss))
            low = 0.062 + lift
            pts = [on_slope(a + 0.004, s0 + slip, back, low), on_slope(b - 0.004, s0 + slip, back, low),
                   on_slope(b - 0.004, s1, back, 0.026), on_slope(a + 0.004, s1, back, 0.026)]
            u0, u1, v0, v1 = a / 3.0, b / 3.0, i / 8.0 + 0.004, (i + 1) / 8.0
            uv = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)]
            cols = [c, c, mul(c, 0.78), mul(c, 0.78)]
            lip = [on_slope(a + 0.004, s0 + slip, back, low - 0.04), on_slope(b - 0.004, s0 + slip, back, low - 0.04), pts[1], pts[0]]
            luv = [(u0, v0), (u1, v0), (u1, v0 + 0.012), (u0, v0 + 0.012)]
            if back:
                pts, uv, cols, lip, luv = pts[::-1], uv[::-1], cols[::-1], lip[::-1], luv[::-1]
            m.face(pts, "tiles", uv, cols, smooth=False)
            m.face(lip, "tiles", luv, mul(c, 0.6), smooth=False)
    # The boards: what is seen under the eaves and past the gables, and from above between tiles.
    ss = grid(0.0, 1.0, 0.25)
    for lift, flip, col in ((0.0, False, (0.24, 0.20, 0.17)), (-0.16, True, (0.46, 0.38, 0.31))):
        for s0, s1 in zip(ss, ss[1:]):
            fr = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
            for f0, f1 in zip(fr, fr[1:]):
                def p(f, s):
                    a, b = roof_x(s, -1, back), roof_x(s, 1, back)
                    return on_slope(a + (b - a) * f, s, back, lift)
                q = [p(f0, s0), p(f1, s0), p(f1, s1), p(f0, s1)]
                if flip != back:
                    q = q[::-1]
                m.face(q, "planks", None, col)
    # Bargeboards along both verges, and the eave's board.
    for side in (-1, 1):
        a = on_slope(roof_x(0.0, side, back) - side * 0.02, 0.0, back, -0.06)
        b = on_slope(roof_x(1.0, side, back) - side * 0.02, 1.0, back, -0.06)
        m.beam(a, b, 0.06, 0.24, up=(0, 0, 1), col=mul(OAK, 1.12), seed=seed + 40 + side, seg=5, bend=(0, -0.02), bevel=0.012)
    a, b = on_slope(roof_x(0, -1, back), 0.0, back, -0.09), on_slope(roof_x(0, 1, back), 0.0, back, -0.09)
    m.beam(a, b, 0.05, 0.20, col=mul(OAK, 1.1), seed=seed + 50, seg=6, bend=(0, 0 if back else -0.05))   # it sags with the boards
    # Rafters' ends under the eave.
    for i in range(11):
        x = roof_x(0, -1, back) + 0.3 + i * (roof_x(0, 1, back) - roof_x(0, -1, back) - 0.6) / 10
        a = on_slope(x, 0.015, back, -0.20)
        b = on_slope(x, 1.05 / length, back, -0.20)
        m.beam(a, b, 0.10, 0.11, col=OAK, seed=seed + 60 + i, seg=1, bevel=0.018)


def roof():
    m = Mesh("candle_roof")
    slope(m, False, 500)
    slope(m, True, 600)
    n = 16
    for i in range(n):   # ridge tiles over the sag
        x0 = RX0 - 0.04 + (RX1 - RX0 + 0.08) * i / n
        x1 = RX0 - 0.04 + (RX1 - RX0 + 0.08) * (i + 1) / n + 0.03
        c = mul(CLAY, spread(0.72, 1.08, i, 380))
        r0, r1 = 0.17, 0.148
        for j in range(5):
            a0, a1 = math.pi * j / 5, math.pi * (j + 1) / 5
            pts = []
            for x, r, a in ((x0, r0, a0), (x1, r1, a0), (x1, r1, a1), (x0, r0, a1)):
                pts.append((x, RIDGE_Y + math.cos(a) * r, RIDGE_Z + 0.0 + math.sin(a) * r * 0.9 + sag(x, RIDGE_Z)))
            u = i * 0.25
            m.face(pts, "tiles", [(u, j / 20 + 0.02), (u + 0.12, j / 20 + 0.02), (u + 0.12, j / 20 + 0.07), (u, j / 20 + 0.07)], c,
                   out=(0, math.cos((a0 + a1) / 2), math.sin((a0 + a1) / 2)))
        for x, s in ((x0, -1), (x1, 1)):
            if (s < 0 and i == 0) or (s > 0 and i == n - 1):
                m.face([(x, RIDGE_Y + math.cos(math.pi * j / 5) * r0, RIDGE_Z + math.sin(math.pi * j / 5) * r0 * 0.9 + sag(x, RIDGE_Z)) for j in range(6)],
                       "tiles", col=mul(c, 0.6), out=(s, 0, 0))
    return m


# ---- the door's leaf: its origin is its hinge at its foot, shut along +x ----

def door():
    m = Mesh("candle_door")
    w = DOOR[1] - DOOR[0] - 0.02
    n = 6
    for i in range(n):
        a, b = 0.01 + w * i / n, 0.01 + w * (i + 1) / n
        box(m, a, b - 0.007, 0.0, 0.05, 0.01, 2.04, "planks", mul(DOORCOL, spread(0.82, 1.06, i, 700)), bevel=0.006, jitter=0.001, seed=700 + i)
    for z in (0.34, 1.66):
        box(m, 0.01, w * 0.84, -0.012, 0.0, z, z + 0.07, "iron", IRON, bevel=0.003, seed=710)
        box(m, 0.06, w - 0.04, 0.05, 0.075, z - 0.02, z + 0.10, "planks", mul(DOORCOL, 0.8), bevel=0.006, seed=711)
    for a in range(6):   # a ring to pull it by
        p = (w - 0.16 + 0.055 * math.cos(a * math.pi / 3), -0.02, 1.02 + 0.055 * math.sin(a * math.pi / 3))
        q = (w - 0.16 + 0.055 * math.cos((a + 1) * math.pi / 3), -0.02, 1.02 + 0.055 * math.sin((a + 1) * math.pi / 3))
        m.beam(p, q, 0.014, 0.014, up=(0, -1, 0), mat="iron", col=IRON, seg=1, seed=712 + a, rough=0, bevel=0.002)
    # The ironwork takes the boards' texture, darkened: the door is one draw.
    m.faces = [(p, "planks", [(q[0] / 2, q[2] / 2) for q in p], [mul(c, 0.7) for c in cols], sm) if mat == "iron" else (p, mat, uv, cols, sm)
               for p, mat, uv, cols, sm in m.faces]
    return m


# The leaf stands open for good, so it is built into the shell, on the eaves' timber: a draw of
# its own was one over the street's 300. The tints keep a plank's colour on another texture:
# (mean of planks / mean of the other) ^ 2.2, vertex colours being linear.
HINGE, SWING = (-2.07, 0.30), math.radians(68.0)
PLANKS_ON_TIMBER = (0.80, 0.72, 0.58)
PLANKS_ON_PLASTER = (0.23, 0.19, 0.125)


def tinted(col, by):
    return (col[0] * by[0], col[1] * by[1], col[2] * by[2], *col[3:])


def swung(m):
    c, s = math.cos(SWING), math.sin(SWING)
    m.faces = [([(HINGE[0] + c * x - s * y, HINGE[1] + s * x + c * y, z) for x, y, z in pts], mat, uv,
                [tinted(col, PLANKS_ON_TIMBER) for col in cols], sm) for pts, mat, uv, cols, sm in m.faces]
    return m


# ---- the room ----

def room():
    """The shop and workshop, one room: the vat under the chimney, the racks, the shelves."""
    m = Mesh("candle_room")
    t = TILE["plaster"]
    top = BEAM0 - 0.01

    def soot(u, z):
        near = smooth(2.6, 0.4, abs(u - 4.2))
        k = (0.78 + 0.22 * smooth(0.0, 0.8, z)) * (1.0 - 0.28 * smooth(1.3, 2.4, z))
        return mul((0.86, 0.76, 0.62), k * (1.0 - 0.2 * near * smooth(0.6, 2.2, z)) * (1.0 + 0.07 * fbm(u, z, 801)))
    zs = grid(0.0, top, 0.6, own=(0.75, 1.85, 2.05, 0.99, 1.7))
    # front wall from inside, cut at the door and the shop window
    holes = [(DOOR[0], DOOR[1], -0.01, DOOR[3]), SHOP]
    wall(m, "y", IY0, +1, grid(IX0, IX1, 0.8, own=(DOOR[0], DOOR[1], SHOP[0], SHOP[1])), zs, holes, "plaster", soot)
    wall(m, "y", IY1, -1, grid(IX0, IX1, 0.8), zs, [], "plaster", soot)
    wall(m, "x", IX1, -1, grid(IY0, IY1, 0.8, own=SIDE_LOW[:2]), zs, [SIDE_LOW], "plaster", soot)
    wall(m, "x", IX0, +1, grid(IY0, IY1, 0.8), zs, [], "plaster", soot)
    # floor boards and ceiling, with its beams
    y, i = 0.33, 0
    while y < IY1 - 0.01:
        d = min(spread(0.24, 0.32, i, 802), IY1 - y)
        cuts = [IX0 - 0.02, IX0 + spread(1.2, 4.2, i, 803), IX1 + 0.02]
        for k, (a, b) in enumerate(zip(cuts, cuts[1:])):
            c = mul((0.74, 0.62, 0.50), spread(0.72, 1.0, i, k, 804) * (0.82 + 0.18 * smooth(0.4, 2.0, abs(y - 3.5))))
            m.face([(a + 0.003, y + 0.004, 0.005), (b - 0.003, y + 0.004, 0.005), (b - 0.003, y + d - 0.004, 0.005), (a + 0.003, y + d - 0.004, 0.005)],
                   "planks", [(y / 2, a / 2), (y / 2, b / 2), ((y + d) / 2, b / 2), ((y + d) / 2, a / 2)], c)
        y, i = y + d, i + 1
    m.sheet(grid(IX0, IX1, 1.5), grid(IY0, IY1, 1.5), lambda x, y: (x, y, -0.004), "planks", col=lambda x, y: (0.16, 0.13, 0.10))
    m.sheet(grid(IX0, IX1, 1.5), grid(IY0, IY1, 1.5), lambda x, y: (x, y, top), "planks", flip=True, col=lambda x, y: (0.46, 0.38, 0.30))
    for i, y in enumerate((1.25, 2.55, 3.9, 5.25)):
        timber(m, (IX0, y, top - 0.09), (IX1, y, top - 0.09), 0.17, 0.18, up=(0, 0, 1), seed=810 + i, col=mul(OAK, 0.9), ends=False)
    # reveals from inside
    for x0, x1, z0, z1 in (DOOR, SHOP):
        for x, s in ((x0, 1), (x1, -1)):
            m.sheet([0.22, IY0], grid(z0, z1, 0.7), lambda y, z, x=x: (x, y, z), "plaster", col=lambda y, z: (0.8, 0.72, 0.6), flip=s < 0)
    timber(m, (DOOR[0] - 0.14, IY0 + 0.02, 2.13), (DOOR[1] + 0.14, IY0 + 0.02, 2.13), 0.10, 0.17, up=(0, 0, 1), seed=820)
    timber(m, (SHOP[0] - 0.14, IY0 + 0.05, 0.70), (SHOP[1] + 0.14, IY0 + 0.05, 0.70), 0.22, 0.09, up=(0, 0, 1), seed=821, col=mul(OAK, 1.1))
    # ---- the hearth under the chimney, and the vat
    hy0, hy1 = 3.45, 4.95
    for k in range(3):
        a = hy0 + (hy1 - hy0) * k / 3
        m.stone((IX1 - 0.40, a + (hy1 - hy0) / 6, 0.09), (0.82, (hy1 - hy0) / 3 - 0.01, 0.18), "stone", 0.03, 0.01, 830 + k, col=(0.72, 0.70, 0.66))
    m.sheet([hy0, hy1], grid(0.18, 1.55, 0.7), lambda y, z: (IX1 - 0.02, y, z), "stone", uv=lambda y, z: (y / 3, z / 3),
            col=lambda y, z: mul((0.34, 0.28, 0.24), 1.0 - 0.4 * smooth(0.4, 1.5, z)), flip=True)
    for a in (hy0, hy1 - 0.16):   # jambs and the hood
        box(m, IX1 - 0.55, IX1, a, a + 0.16, 0.18, 1.50, "stone", (0.62, 0.59, 0.54), bevel=0.02, seed=834)
    box(m, IX1 - 0.68, IX1, hy0 - 0.08, hy1 + 0.08, 1.50, 1.70, "timber", mul(OAK, 1.05), bevel=0.025, seed=835)
    hood = lambda y, v: (IX1 - 0.60 + 0.34 * v, y + (4.2 - y) * 0.28 * v, 1.70 + (top - 1.70) * v)
    m.sheet([hy0, 3.95, 4.45, hy1], [0.0, 0.5, 1.0], hood, "plaster", col=lambda y, v: mul((0.60, 0.50, 0.40), 1.0 - 0.3 * v), flip=True)
    for y, s in ((hy0, 1), (hy1, -1)):
        m.face([(IX1 - 0.60, y, 1.70), (IX1, y, 1.70), (IX1, y + (4.2 - y) * 0.28, top), (IX1 - 0.26, y + (4.2 - y) * 0.28, top)], "plaster",
               col=(0.5, 0.42, 0.34), out=(0, -s, 0))
    vx, vy = IX1 - 0.46, 4.2
    m.lathe([(0.20, 0.40), (0.34, 0.52), (0.36, 0.80), (0.31, 0.90), (0.34, 0.94), (0.28, 0.94), (0.29, 0.84)], 12, "iron", col=(0.20, 0.17, 0.15), center=(vx, vy, 0))
    m.lathe([(0.29, 0.86), (0.001, 0.865)], 12, "iron", col=TALLOW, center=(vx, vy, 0))
    for a in range(3):
        cx, cy = vx + 0.27 * math.cos(a * 2.09 + 0.4), vy + 0.27 * math.sin(a * 2.09 + 0.4)
        m.beam((cx, cy, 0.18), (cx * 0.5 + vx * 0.5, cy * 0.5 + vy * 0.5, 0.50), 0.05, 0.05, up=(1, 0, 0), mat="iron", col=IRON, seg=1, seed=840 + a)
    # ---- the dipping rack: two posts, three rods across the room (face on from the door), candles in pairs
    ry = 4.9
    for x in (-1.05, 0.55):
        timber(m, (x, ry, 0.0), (x, ry, 1.80), 0.09, 0.09, up=(0, -1, 0), seed=850)
        box(m, x - 0.05, x + 0.05, ry - 0.35, ry + 0.35, 0.0, 0.08, "timber", OAK, seed=851)
        timber(m, (x, ry - 0.3, 1.72), (x, ry + 0.3, 1.72), 0.05, 0.05, up=(0, 0, 1), seed=856)
    for k, dy in enumerate((-0.22, 0.0, 0.22)):
        timber(m, (-1.12, ry + dy, 1.70), (0.62, ry + dy, 1.70), 0.035, 0.035, up=(0, 0, 1), seed=852 + k)
        for i in range(6):
            x = -0.90 + i * 0.26 + k * 0.07 + spread(-0.02, 0.02, i, k, 857)
            long = (0.26, 0.38, 0.31)[k] + spread(-0.04, 0.04, i, k, 858)
            for side in (-0.027, 0.027):
                candle(m, x + side, ry + dy, 1.69, long * spread(0.93, 1.0, i, k, side > 0), 0.019, mul(TALLOW, spread(0.9, 1.04, i, k, 859)))
    # ---- shelves of finished candles on the back wall, bunches under the ceiling
    for j, z in enumerate((0.95, 1.38, 1.81)):
        box(m, -2.55, 0.9, IY1 - 0.28, IY1, z - 0.04, z, "planks", (0.66, 0.54, 0.42), seed=860 + j)
        x, i, group = -2.45, 0, 0
        while x < 0.82:
            many = 2 + int(spread(0.0, 5.0, j, group, 861))
            tall, col = spread(0.14, 0.30, j, group, 862), WAX if spread(0.0, 1.0, j, group, 863) < 0.3 else TALLOW
            for k in range(many):
                if x < 0.82:
                    h = tall * spread(0.9, 1.05, j, i, 864)
                    candle(m, x, IY1 - 0.14 + spread(-0.05, 0.05, j, i, 865), z + h, h, spread(0.022, 0.034, j, group, 866), mul(col, spread(0.88, 1.05, j, i, 867)), wick=False)
                    x, i = x + 0.08, i + 1
            x, group = x + spread(0.08, 0.26, j, group, 868), group + 1
    for x in (-2.58, -0.85, 0.93):
        timber(m, (x, IY1 - 0.04, 0.5), (x, IY1 - 0.04, 2.0), 0.06, 0.08, seed=866)
    m.beam((-1.9, 1.7, 2.06), (-1.9, 3.1, 2.06), 0.035, 0.035, col=OAK, seed=868, seg=1)
    for i in range(9):
        candle(m, -1.9, 1.78 + i * 0.16, 2.05, 0.30 + spread(-0.03, 0.03, i, 869), 0.02)
    # ---- the counter by the window, candles on it
    box(m, 0.35, 2.15, 1.25, 1.80, 0.84, 0.92, "planks", (0.78, 0.64, 0.48), bevel=0.012, seed=870)
    for x in (0.45, 2.05):
        for y in (1.33, 1.72):
            box(m, x - 0.04, x + 0.04, y - 0.04, y + 0.04, 0.0, 0.84, "timber", OAK, seed=871)
    for i, (x, y, h) in enumerate(((0.55, 1.4, 0.22), (0.66, 1.52, 0.31), (0.58, 1.63, 0.17), (1.85, 1.5, 0.26), (1.98, 1.42, 0.19))):
        candle(m, x, y, 0.92 + h, h, 0.030, WAX if i % 2 else TALLOW, wick=False)
    # One wood in the room: beams and rack take the boards' texture, darker, for one draw less.
    m.faces = [(p, "planks", [(u * 0.5, v * 0.5) for u, v in uv], [mul(c, 0.62) for c in cols], sm) if mat == "timber" else (p, mat, uv, cols, sm)
               for p, mat, uv, cols, sm in m.faces]
    return m


# ---- the consoles' copies ----

def low():
    """Outline, two values, the door: four textures, no face over 2.6 m (the N64's rule)."""
    m = Mesh("candle_low")
    ts, tp = TILE["stone"], TILE["plaster"]
    st = lambda u, z: mul(STONE, 0.72 + 0.28 * smooth(-0.1, 0.9, z))
    zs = [-1.2, 0.0, 0.75, 2.05, STONE_TOP]
    # front, cut round the door; the window is dark timber-textured glass
    xs = [-3.06, DOOR[0], DOOR[1], SHOP[0], SHOP[1], XR]
    m.sheet(xs, zs, lambda x, z: (x, 0.0, z), "stone", keep=lambda x, z: not in_any(x, z, [(DOOR[0], DOOR[1], 0.0, DOOR[3])]),
            uv=lambda x, z: (x / ts, z / ts), col=st)
    m.sheet([0.0, 2.4, 4.8, DEEP_Y], [-1.2, 0.0, STONE_TOP], lambda y, z: (XR, y, z), "stone", uv=lambda y, z: (y / ts, z / ts), col=st)
    m.sheet([0.0, 2.4, 4.8, DEEP_Y], [-1.2, 0.0, STONE_TOP], lambda y, z: (left(z), y, z), "stone", uv=lambda y, z: (-y / ts, z / ts), col=st, flip=True)
    m.sheet([-3.06, -1.0, 1.1, XR], [-1.2, 0.0, STONE_TOP], lambda x, z: (x, DEEP_Y, z), "stone", uv=lambda x, z: (x / ts, z / ts), col=st, flip=True)
    dark, oak = GLASS, mul(OAK, 0.66)

    def on_front(x0, x1, z0, z1, y, col, mat="iron"):
        m.face([(x0, y, z0), (x1, y, z0), (x1, y, z1), (x0, y, z1)], mat, None, col, out=(0, -1, 0))

    def on_side(y0, y1, z0, z1, x, s, col, mat="iron"):
        m.face([(x, y0, z0), (x, y1, z0), (x, y1, z1), (x, y0, z1)], mat, None, col, out=(s, 0, 0))
    on_front(SHOP[0], SHOP[1], SHOP[2], SHOP[3], -0.02, dark)
    for x0, x1, foot in ((0.26, 0.47, 1.38), (0.79, 0.93, 1.52), (1.35, 1.60, 1.44), (1.97, 2.07, 1.34)):   # the bunches
        on_front(x0, x1, foot, 1.80, -0.035, TALLOW)
    on_front(0.02, 2.43, 0.59, 0.75, -0.14, oak)
    m.face([(0.02, -0.14, 0.75), (2.43, -0.14, 0.75), (2.43, 0.0, 0.75), (0.02, 0.0, 0.75)], "iron", None, mul(oak, 1.2), out=(0, 0, 1))
    on_front(-2.23, -0.87, 2.04, 2.23, -0.03, oak)
    on_side(4.9, 5.51, 0.99, 1.7, XR + 0.02, 1, dark)
    # the jetty
    front = -JET
    thirds = (-3.33, -1.1, 1.1, 3.53)          # no face over 2.6 m: x is depth from the street
    for a, b in zip(thirds, thirds[1:]):
        on_front(a, b, BEAM0, BEAM1, front - 0.05, oak)
    m.sheet([UX0, -1.1, 1.1, UX1], [front - 0.05, 0.0], lambda x, y: (x, y, BEAM0), "iron", col=lambda x, y: (0.24, 0.19, 0.16), flip=True)
    for x, s in ((UX0, -1), (UX1, 1)):
        for y0, y1 in ((front, 2.4), (2.4, 4.8), (4.8, DEEP_Y)):
            on_side(y0, y1, BEAM0, BEAM1, x + s * 0.04, s, oak)
    # plaster
    plaster = lambda u, z: mul((1.0, 0.91, 0.72), 1.0 - 0.15 * smooth(4.2, 5.0, z))   # the PC's cream material
    ftop = under_roof(0.1, front) + 0.05
    m.sheet([UX0, -1.1, 1.1, UX1], [BEAM1, ftop], lambda x, z: (x, front, z), "plaster", uv=lambda x, z: (x / tp, z / tp), col=plaster)
    ys = [front, 0.9, RIDGE_Y, 4.8, DEEP_Y]
    for x, s in ((UX1, 1), (UX0, -1)):
        for a, b in zip(ys, ys[1:]):
            za, zb = under_roof(x, a) + 0.05, under_roof(x, b) + 0.05
            ma, mb = (BEAM1 + za) / 2, (BEAM1 + zb) / 2
            for lo_a, lo_b, hi_a, hi_b in ((BEAM1, BEAM1, ma, mb), (ma, mb, za, zb)):
                q = [(x, a, lo_a), (x, b, lo_b), (x, b, hi_b), (x, a, hi_a)]
                m.face(q, "plaster", [(s * p[1] / tp, p[2] / tp) for p in q], (1.0, 0.90, 0.71), out=(s, 0, 0))
    m.sheet([UX0, -1.1, 1.1, UX1], [BEAM1, under_roof(0.1, DEEP_Y) + 0.05], lambda x, z: (x, DEEP_Y, z), "plaster", uv=lambda x, z: (x / tp, z / tp), col=plaster, flip=True)
    # the frame, proud of the plaster
    yf = front - 0.04
    for a, b in ((-3.28, -3.09), (-1.48, -1.29), (0.92, 1.11), (3.28, 3.48)):
        on_front(a, b, BEAM1, under_roof((a + b) / 2, front), yf, oak)
    for a, b in zip((UX0, -1.1, 1.1), (-1.1, 1.1, UX1)):
        on_front(a, b, 4.61, 4.74, yf - 0.005, oak)
    m.face([(-3.09, yf - 0.01, 2.70), (-2.92, yf - 0.01, 2.70), (-1.58, yf - 0.01, 4.61), (-1.75, yf - 0.01, 4.61)], "iron", None, oak, out=(0, -1, 0))
    for x0, x1, z0, z1 in (UP_A, UP_B):
        on_front(x0 - 0.07, x1 + 0.07, z0 - 0.09, z1 + 0.07, front - 0.015, mul(oak, 1.15))
        on_front(x0, x1, z0, z1, front - 0.03, dark)
    xo = UX1 + 0.03
    on_side(SIDE_UP[0] - 0.07, SIDE_UP[1] + 0.07, SIDE_UP[2] - 0.09, SIDE_UP[3] + 0.07, xo - 0.01, 1, mul(oak, 1.15))
    on_side(SIDE_UP[0], SIDE_UP[1], SIDE_UP[2], SIDE_UP[3], xo + 0.005, 1, dark)
    for x, s in ((UX1 + 0.035, 1), (UX0 - 0.035, -1)):
        for y0, y1 in ((front, 2.2), (2.2, 4.4), (4.4, 5.6)):
            on_side(y0, y1, 4.61, 4.80, x, s, oak)
        on_side(2.60, 2.79, BEAM1, under_roof(x, 2.69), x + s * 0.005, s, oak)
        for y0 in (front, DEEP_Y - 0.17):
            on_side(y0, y0 + 0.17, BEAM1, under_roof(x, y0), x + s * 0.01, s, oak)
    # the roof: two slopes, their underside and their edges
    for back in (False, True):
        ss = grid(0.0, 1.0, 0.34 if back else 0.5)
        y0, z0 = (BACK_Y, BACK_Z) if back else (EAVE_F, EAVE_Z)
        length = math.hypot(RIDGE_Y - y0, RIDGE_Z - z0)
        for s0, s1 in zip(ss, ss[1:]):
            for f0, f1 in ((0.0, 0.34), (0.34, 0.67), (0.67, 1.0)):
                def p(f, s, lift):
                    a, b = roof_x(s, -1, back), roof_x(s, 1, back)
                    return on_slope(a + (b - a) * f, s, back, lift)
                q = [p(f0, s0, 0.05), p(f1, s0, 0.05), p(f1, s1, 0.05), p(f0, s1, 0.05)]
                uv = [(v[0] / 3, s * length / 3) for v, s in zip(q, (s0, s0, s1, s1))]
                t = (0.86, 0.74, 0.70)
                if back:
                    q, uv = q[::-1], uv[::-1]
                m.face(q, "low_tiles", uv, t)
                u = [p(f0, s0, -0.16), p(f1, s0, -0.16), p(f1, s1, -0.16), p(f0, s1, -0.16)]
                if not back:
                    u = u[::-1]
                m.face(u, "iron", None, (0.30, 0.24, 0.20))
            for side in (-1, 1):
                q = [on_slope(roof_x(s0, side, back), s0, back, -0.16), on_slope(roof_x(s1, side, back), s1, back, -0.16),
                     on_slope(roof_x(s1, side, back), s1, back, 0.05), on_slope(roof_x(s0, side, back), s0, back, 0.05)]
                m.face(q, "iron", None, mul(oak, 1.1), out=(side, 0, 0))
        for f0, f1 in ((0.0, 0.34), (0.34, 0.67), (0.67, 1.0)):
            a, b = roof_x(0, -1, back), roof_x(0, 1, back)
            xa, xb = a + (b - a) * f0, a + (b - a) * f1
            m.face([on_slope(xa, 0, back, -0.16), on_slope(xb, 0, back, -0.16), on_slope(xb, 0, back, 0.05), on_slope(xa, 0, back, 0.05)],
                   "iron", None, oak, out=(0, 1 if back else -1, 0))
    # the chimney
    x0, x1, y0, y1, top = CHIM
    base = roof_top(y1) - 0.5
    for x0_, x1_, y0_, y1_, z0_, z1_, c in ((x0, x1, y0, y1, base, top - 0.21, STONE), (1.62, 2.58, y0 - 0.1, y1 + 0.1, top - 0.21, top, mul(STONE, 0.75))):
        box(m, x0_, x1_, y0_, y1_, z0_, z1_, "stone", c, skip="-z", bevel=0.001, jitter=0.0, seed=900)
    # the door's leaf, swung in against the left, and the step
    m.face([(-2.06, 0.35, 0.01), (-1.68, 1.31, 0.01), (-1.68, 1.31, 2.03), (-2.06, 0.35, 2.03)], "iron", None, mul(DOORCOL, 0.62), out=(1, -0.2, 0))
    box(m, -2.28, -0.82, -0.55, 0.0, -0.9, -0.17, "stone", mul(STONE, 0.85), skip="+y-z", bevel=0.02, jitter=0.0, seed=901)
    # the sign
    on_side(-0.86, -0.32, 1.56, 2.08, -0.40, 1, (0.40, 0.56, 0.48))
    on_side(-0.86, -0.32, 1.56, 2.08, -0.40, -1, (0.40, 0.56, 0.48))
    return m


def room_low():
    """The light room: floor, ceiling, walls, the vat and the shelves."""
    m = Mesh("candle_room_low")
    tp = TILE["plaster"]
    top = BEAM0 - 0.01
    col = lambda u, z: mul((0.62, 0.52, 0.40), 0.75 + 0.25 * smooth(0.0, 1.2, z))
    xs = [IX0, DOOR[0], DOOR[1], 1.0, IX1]
    ys = [IY0, 2.3, 4.6, IY1]
    m.sheet(xs, [0.0, DOOR[3], top], lambda x, z: (x, IY0, z), "plaster", keep=lambda x, z: not in_any(x, z, [(DOOR[0], DOOR[1], 0.0, DOOR[3])]),
            uv=lambda x, z: (x / tp, z / tp), col=col, flip=True)
    m.sheet(xs, [0.0, 1.2, top], lambda x, z: (x, IY1, z), "plaster", uv=lambda x, z: (x / tp, z / tp), col=col)
    m.sheet(ys, [0.0, 1.2, top], lambda y, z: (IX1, y, z), "plaster", uv=lambda y, z: (y / tp, z / tp), col=col, flip=True)
    m.sheet(ys, [0.0, 1.2, top], lambda y, z: (IX0, y, z), "plaster", uv=lambda y, z: (y / tp, z / tp), col=col)
    m.sheet([IX0, -0.9, 1.0, IX1], ys, lambda x, y: (x, y, 0.005), "planks", col=lambda x, y: (0.50, 0.40, 0.32))
    m.sheet([IX0, -0.9, 1.0, IX1], ys, lambda x, y: (x, y, top), "planks", col=lambda x, y: (0.30, 0.25, 0.20), flip=True)
    box(m, IX1 - 0.75, IX1 - 0.10, 3.85, 4.55, 0.18, 0.92, "planks", (0.22, 0.18, 0.16), skip="-z", bevel=0.001, jitter=0.0, seed=902)
    m.face([(IX1 - 0.75, 3.85, 0.93), (IX1 - 0.10, 3.85, 0.93), (IX1 - 0.10, 4.55, 0.93), (IX1 - 0.75, 4.55, 0.93)], "plaster", None, (1.0, 0.92, 0.66), out=(0, 0, 1))
    for z in (0.95, 1.5):
        for a, b, joint in ((-2.5, -0.8, "+x"), (-0.805, 0.9, "-x")):
            box(m, a, b, IY1 - 0.26, IY1, z - 0.05, z, "planks", (0.6, 0.48, 0.36), skip=joint, bevel=0.001, jitter=0.0, seed=903)
        for i in range(10):
            x = -2.35 + i * 0.32
            m.face([(x, IY1 - 0.2, z), (x + 0.16, IY1 - 0.2, z), (x + 0.16, IY1 - 0.2, z + 0.24), (x, IY1 - 0.2, z + 0.24)], "plaster", None, (1.0, 0.94, 0.70), out=(0, -1, 0))
    # Seen from the street through the door: one draw, so the boards are tinted plaster.
    m.faces = [(p, "plaster", uv, [tinted(c, PLANKS_ON_PLASTER) for c in cols], sm) if mat == "planks" else (p, mat, uv, cols, sm)
               for p, mat, uv, cols, sm in m.faces]
    return m


# ---- stage 4: the massing under the same names, coloured by grade (stage 1) ----

FAR, EDGE, NEAR = (0.62, 0.62, 0.62), (0.92, 0.78, 0.22), (0.82, 0.22, 0.18)


def grey(name, what):
    m = Mesh(name)
    slab = lambda x0, x1, y0, y1, z0, z1, col: box(m, x0, x1, y0, y1, z0, z1, "iron", col, bevel=0.001, jitter=0.0)
    if what == "ground":
        slab(-3.1, XR, 0.0, DEEP_Y, -1.2, STONE_TOP, FAR)
        slab(DOOR[0], DOOR[1], -0.03, 0.02, 0.0, DOOR[3], NEAR)
        slab(SHOP[0], SHOP[1], -0.03, 0.02, SHOP[2], SHOP[3], NEAR)
        slab(0.02, 2.43, -0.24, 0.0, 0.59, 0.75, NEAR)
        slab(DOOR[0] - 0.2, DOOR[1] + 0.2, -0.55, 0.0, -0.71, -0.17, NEAR)
        for x in (-3.12, XR - 0.28):
            slab(x, x + 0.32, -0.03, 0.02, -0.9, STONE_TOP, EDGE)
        slab(CHIM[0], CHIM[1], CHIM[2], CHIM[3], 5.6, CHIM[4], EDGE)
    elif what == "upper":
        ys = [-JET, RIDGE_Y, DEEP_Y]
        slab(UX0, UX1, -JET, DEEP_Y, BEAM0, BEAM1, EDGE)
        for y0, o in ((-JET, -1), (DEEP_Y, 1)):
            m.face([(UX0, y0, BEAM1), (UX1, y0, BEAM1), (UX1, y0, under_roof(UX1, y0)), (UX0, y0, under_roof(UX0, y0))], "iron", col=FAR, out=(0, o, 0))
        for x, s in ((UX0, -1), (UX1, 1)):
            m.face([(x, ys[0], BEAM1), (x, ys[2], BEAM1), (x, ys[2], under_roof(x, ys[2])), (x, ys[1], under_roof(x, ys[1])), (x, ys[0], under_roof(x, ys[0]))],
                   "iron", col=FAR, out=(s, 0, 0))
        for x0, x1, z0, z1 in (UP_A, UP_B):
            slab(x0, x1, -JET - 0.03, -JET + 0.02, z0, z1, EDGE)
    else:
        for back in (False, True):
            for lift, flip in ((0.05, back), (-0.16, not back)):
                q = [on_slope(roof_x(0, -1, back), 0, back, lift), on_slope(roof_x(0, 1, back), 0, back, lift), on_slope(RX1, 1, back, lift), on_slope(RX0, 1, back, lift)]
                m.face(q[::-1] if flip else q, "iron", col=(0.46, 0.46, 0.46))
            a, b = roof_x(0, -1, back), roof_x(0, 1, back)
            q = [on_slope(a, 0, back, 0.05), on_slope(b, 0, back, 0.05), on_slope(b, 0, back, -0.16), on_slope(a, 0, back, -0.16)]
            m.face(q, "iron", col=EDGE, out=(0, 1 if back else -1, 0))
    return m


# ---- stage 2: the model laid over the two drawings, at their own scale ----

def over_drawing(front, side, out):
    """An orthographic picture of the model at 80 px a metre over each drawing (half and half),
    the two side by side: openings and ridge must fall on the drawing's."""
    import numpy as np
    sheets = []
    scene = bpy.context.scene
    for path, eye, rot in ((front, (0.01875, -30.0, 4.4875), (math.pi / 2, 0.0, 0.0)),
                           (side, (30.0, 3.6, 4.4875), (math.pi / 2, 0.0, math.pi / 2))):
        town.clear()
        for m in (aged(ground()), aged(upper()), aged(roof()), door()):
            if m.name == "candle_door":
                m.faces = [([(DOOR[0] + 0.01 + p[0], p[1] + 0.1, p[2]) for p in f[0]], *f[1:]) for f in m.faces]
            obj, _ = town.build(m)
            obj.rotation_euler = (0.0, 0.0, math.pi)        # the file's frame is turned half way
        img = bpy.data.images.load(os.path.abspath(path))
        w, h = img.size
        cam = bpy.data.cameras.get("over") or bpy.data.cameras.new("over")
        cam.type, cam.ortho_scale = 'ORTHO', w / 80.0
        co = bpy.data.objects.new("over", cam)
        scene.collection.objects.link(co)
        co.location, co.rotation_euler, scene.camera = eye, rot, co
        scene.render.engine = 'BLENDER_WORKBENCH'
        scene.display.shading.color_type = 'VERTEX'
        scene.display.shading.light = 'STUDIO'
        scene.view_settings.view_transform = 'Standard'
        scene.render.film_transparent = True
        scene.render.resolution_x, scene.render.resolution_y, scene.render.resolution_percentage = w, h, 100
        scene.render.filepath = os.path.abspath(out) + ".tmp.png"
        bpy.ops.render.render(write_still=True)
        shot = bpy.data.images.load(scene.render.filepath)
        a, b = np.array(img.pixels[:], dtype=np.float32), np.array(shot.pixels[:], dtype=np.float32)
        a, b = a.reshape(h, w, 4), b.reshape(h, w, 4)
        mix = a.copy()
        on = b[..., 3:] > 0.5
        mix[..., :3] = np.where(on, a[..., :3] * 0.5 + b[..., :3] * 0.5, a[..., :3])
        sheets.append(mix)
        bpy.data.images.remove(shot)
        os.remove(scene.render.filepath)
    both = np.concatenate(sheets, axis=1)
    sheet = bpy.data.images.new("sheet", both.shape[1], both.shape[0], alpha=True)
    sheet.pixels[:] = both.ravel()
    sheet.filepath_raw, sheet.file_format = os.path.abspath(out), 'PNG'
    sheet.save()


# ---- age (stage 6): one function of the place, so what touched still touches ----

def age(p):
    x, y, z = p
    k = smooth(-0.2, 1.2, z)
    return (x + 0.030 * k * fbm(y * 0.45 + 3.0, z * 0.5, 91),
            y + 0.028 * k * fbm(x * 0.45, z * 0.55, 92),
            z + 0.026 * smooth(0.1, 2.6, z) * fbm(x * 0.55, y * 0.55, 93))


def aged(m):
    m.faces = [([age(p) for p in pts], mat, uv, cols, sm) for pts, mat, uv, cols, sm in m.faces]
    return m


# ---- write ----

def merged(name, parts):
    """One model of several: a draw a material for the whole shell (the street's 300 draws)."""
    m = Mesh(name)
    for part in parts:
        for p, mat, uv, cols, sm in part.faces:
            if mat == "planks":   # the eaves' boards take the timber: one draw less
                mat, uv = "timber", [(u * 2, v * 2) for u, v in uv]
            m.faces.append((p, mat, uv, cols, sm))
    return m


def review_views(out):
    """The review's two Blender pictures of the shell, a full turn each: its black shape
    (`out`) and its faces' sides (`orient_` + `out`: red seen from outside is a hole)."""
    town.clear()
    obj, _ = town.build(merged("candle_shell", [aged(ground()), aged(upper()), aged(roof())]))
    obj.rotation_euler = (0.0, 0.0, math.pi)
    ns = {"SCRATCH": os.path.dirname(os.path.abspath(out))}
    with open(os.path.join(REPO, "tools/blender/qa_render.py"), encoding="utf-8") as f:
        exec(f.read(), ns)
    bpy.context.view_layer.update()
    at = (0.1, 3.4, 3.6)
    ns["view_mode"]("silhouette")
    ns["turntable"](os.path.basename(out), at, 13.0, els=(8,))
    ns["view_mode"](None)
    ns["orient_mode"](True, obj.name)
    ns["turntable"]("orient_" + os.path.basename(out), at, 13.0, els=(10, 60, -25))


def main():
    if "--review" in ARGS:
        review_views(ARGS[ARGS.index("--review") + 1])
        return
    if "--drawing" in ARGS:
        i = ARGS.index("--drawing")
        over_drawing(ARGS[i + 1], ARGS[i + 2], ARGS[i + 3])
        return
    os.makedirs(OUT, exist_ok=True)
    if "--blockout" in ARGS:
        meshes = [merged("candle_shell", [grey("candle_ground", "ground"), grey("candle_upper", "upper"), grey("candle_roof", "roof")])]
    else:
        meshes = [merged("candle_shell", [aged(ground()), aged(upper()), aged(roof()), swung(door())]), aged(room()), aged(low()), aged(room_low())]
    for m in meshes:
        tris, mats = town.export(m, os.path.join(OUT, m.name + ".glb"))
        print(f"CANDLE {m.name} tris={tris} materials={mats}")
    if "--write" in ARGS:
        import candle_house_text
        candle_house_text.write(REPO, blockout="--blockout" in ARGS)


main()
