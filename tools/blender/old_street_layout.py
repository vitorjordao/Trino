# The old street's plan (issue #361): the path the street follows, the ground under it, the
# seven houses as tables of parts, their light copies for the consoles and the far hill, and
# the prefabs and the scene written from all that. Plain Python.
#
# Places on the street are (s, d): `s` metres along its middle, `d` metres to its right.
# The street climbs along +y and bends left. A plan angle is counter-clockwise from above;
# Trino's `rot.y` is the same number with the other sign.
import math

from old_street_kit import BAND, CELL, DOOR_SPRING, DOOR_W, EAVE, HALF, HOLD, PARTS, PITCH, RISE, SPAN, STEP_D, STEP_H, STEP_N, STONE_T, arch
from old_street_mesh import Mesh, Place, TILE, add, fbm, lerp, mul, noise2, rnd, smooth, spread, steps

ROAD = 2.1          # half the cobbles
EDGE = 3.0          # where house fronts and garden walls stand
S0, S1 = -34.0, 62.0
STEP = 0.25


# ---- the path ----

def heading(s):
    """Degrees counter-clockwise from +x: straight up the hill, then 52 degrees to the left."""
    return 90.0 + 52.0 * smooth(6.0, 31.0, s)


def _walk():
    pts, x, y = {0: (0.0, 0.0)}, 0.0, 0.0
    n1, n0 = int(S1 / STEP) + 8, int(-S0 / STEP) + 8
    for i in range(n1):
        a = math.radians(heading((i + 0.5) * STEP))
        x, y = x + math.cos(a) * STEP, y + math.sin(a) * STEP
        pts[i + 1] = (x, y)
    x = y = 0.0
    for i in range(n0):
        a = math.radians(heading(-(i + 0.5) * STEP))
        x, y = x - math.cos(a) * STEP, y - math.sin(a) * STEP
        pts[-i - 1] = (x, y)
    return pts


_PTS = _walk()


def at(s, d=0.0):
    i = math.floor(s / STEP)
    t = s / STEP - i
    a, b = _PTS[i], _PTS[i + 1]
    h = math.radians(heading(s))
    return (a[0] + (b[0] - a[0]) * t + math.sin(h) * d, a[1] + (b[1] - a[1]) * t - math.cos(h) * d)


def grade(s):
    """Rise per metre: 4 degrees at the foot, 15 by the first houses, 7 at the top."""
    return 0.07 + 0.198 * smooth(-2.0, 8.0, s) - 0.148 * smooth(20.0, 33.0, s)


_Z = {}


def rise(s):
    """The street's height."""
    k = round(s / STEP)
    if not _Z:
        z = 0.0
        _Z[0] = 0.0
        for i in range(0, int(S1 / STEP) + 8):
            z += grade((i + 0.5) * STEP) * STEP
            _Z[i + 1] = z
        z = 0.0
        for i in range(0, int(-S0 / STEP) + 8):
            z -= grade(-(i + 0.5) * STEP) * STEP
            _Z[-i - 1] = z
    i = math.floor(s / STEP)
    t = s / STEP - i
    return _Z[i] + (_Z[i + 1] - _Z[i]) * t


# ---- the ground ----

STAIR_S = 11.25
TIER = [(-12.0, -1.5, 1.9), (-1.5, 4.5, 2.9), (4.5, 10.5, rise(STAIR_S) + 1.5)]   # the retaining wall's steps
WALL_END = 12.0


def tier(s):
    for a, b, top in TIER:
        if s < b:
            return top
    return TIER[-1][2]


def terrace(s, d):
    """The held ground on the left. Its soil climbs to the next step before the wall does."""
    near = tier(s)
    soil = near
    for (a, b, top), (_, _, above) in zip(TIER, TIER[1:]):
        if b - 2.2 < s <= b:
            soil = top + (above - top) * smooth(b - 2.2, b, s)
    return near + (soil - near) * smooth(-3.9, -4.8, d) + 0.05 * max(0.0, -d - 4.0)


_FAR = [(at(s), rise(s)) for s in steps(S0 + 1, S1 - 1, 48)]


def hills(x, y):
    """The land around: the street's own slope spread wide, hills beyond, a valley behind."""
    w = z = 0.0
    near = 1e9
    for (px, py), h in _FAR:
        q = (x - px) ** 2 + (y - py) ** 2
        near = min(near, q)
        k = 1.0 / (q + 60.0) ** 1.5
        w, z = w + k, z + k * h
    e = math.sqrt(near)
    hill = smooth(28.0, 150.0, e) * (20.0 + 17.0 * fbm(x * 0.011 + 3, y * 0.011, 905)) * (0.25 + 0.75 * smooth(-90.0, 40.0, y))
    return z / w + hill + 1.1 * smooth(14, 40, e) * fbm(x * 0.05, y * 0.05, 906)


def ground(s, d):
    """The ground's height beside the street."""
    z = rise(s)
    if d < 0:
        held = terrace(s, d)
        beside = z + 0.10
        if s < TIER[0][0]:
            h = beside + (held - beside) * smooth(-17.0, TIER[0][0], s) * smooth(-2.6, -6.5, d)
        elif s > WALL_END:
            h = beside + (held - beside) * (1 - smooth(WALL_END + 1.0, 19.0, s)) * smooth(-3.3, -5.5, d)
        else:
            h = held if d < -3.21 else beside
            if abs(s - STAIR_S) < 0.74 and d > -5.6:
                h = z - 0.25 + min(1.5, max(0.0, -d - 2.75) / STEP_D * STEP_H)
    else:
        h = z + 0.10 + 0.12 * smooth(3.0, 4.5, d) + 0.04 * max(0.0, d - 8.0)
    h += 0.05 * fbm(s * 0.45, d * 0.45, 900) * smooth(2.6, 4.0, abs(d))
    k = smooth(11.5, 17.0, abs(d))
    if k > 0:
        x, y = at(s, d)
        h = h + (hills(x, y) - h) * k
    return h


def road(s, d):
    """The cobbles: a low crown, two worn wheel tracks, and no straight line anywhere."""
    crown = 0.05 * (1.0 - (d / ROAD) ** 2)
    ruts = -0.030 * (math.exp(-((abs(d) - 0.75) / 0.25) ** 2))
    return rise(s) + crown + ruts + 0.022 * fbm(s * 0.55, d * 0.7, 901) + 0.010 * fbm(s * 2.1, d * 2.3, 902)


def inside_house(x, y):
    """A house's floor height where (x, y) is well inside its walls."""
    for h in HOUSES:
        if h["name"] not in PLACED:
            continue
        px, py, pz, deg = PLACED[h["name"]]
        a = math.radians(-deg)
        lx = (x - px) * math.cos(a) - (y - py) * math.sin(a)
        ly = (x - px) * math.sin(a) + (y - py) * math.cos(a)
        if abs(lx) < h["w"] * HALF - 0.30 and abs(ly) < h["d"] * HALF - 0.30:
            return pz
    return None


# Linear tints over the grass picture, which is warm already: a green with its blue kept
# down read as neon beside the stone.
GREEN, DEEP, DRY, DIRT = (0.54, 0.57, 0.41), (0.42, 0.46, 0.33), (0.74, 0.65, 0.44), (0.76, 0.62, 0.48)


def soil(s, d, x, y):
    """The ground's color, and its weights for a layered surface: dirt, dry grass, moss."""
    foot = smooth(3.9, 2.9, abs(d)) if d > 0 or s > WALL_END or s < TIER[0][0] else smooth(3.6, 3.2, abs(d))
    low = 1.0 if abs(d) < 3.2 else 0.0
    dirt = max(low, foot * 0.8) * (0.82 + 0.18 * noise2(x * 1.3, y * 1.3, 910))
    bare = smooth(0.10, 0.45, fbm(x * 0.16, y * 0.16, 911)) * 0.75
    dirt = max(0.0, min(1.0, max(dirt, bare)))
    dry = smooth(-0.15, 0.5, fbm(x * 0.09 + 4, y * 0.09, 912)) * 0.9
    moss = smooth(0.1, 0.6, fbm(x * 0.5, y * 0.5, 913)) * (1 - dirt)
    # Thicker and thinner patches a few steps wide, which hold at a distance.
    tuft = smooth(-0.3, 0.35, fbm(x * 0.55, y * 0.55, 915))
    c = lerp(lerp(lerp(DEEP, GREEN, tuft), DRY, dry), DIRT, dirt)
    k = 0.92 + 0.10 * fbm(x * 0.6, y * 0.6, 914)
    c = lerp(tuple(min(1.0, v * k) for v in c), land_tone(x, y), smooth(9.0, 17.0, abs(d)))
    return c, (dirt, dry, moss)


def near_rows(coarse):
    right = [2.25, 2.46, 2.78, 3.05, 3.55, 4.3, 5.4, 6.8, 8.4, 10.2, 12.0, 14.4, 17.0, 21.0]
    left = [-2.25, -2.46, -2.78, -3.20, -3.22, -3.6, -4.1, -4.8, -5.6, -6.8, -8.4, -10.2, -12.0, -14.4, -17.0, -21.0]
    return ([2.25, 8.0, 17.0], [-2.25, -3.20, -3.22, -5.6, -17.0]) if coarse else (right, left)


def near_columns(coarse, s0=-30.0, s1=58.0):
    if coarse:
        return steps(s0, s1, max(1, round((s1 - s0) / 3.0)))
    return sorted(set(steps(s0, -14, 11) + steps(-14, 20, 68) + steps(20, 40, 28) + steps(40, s1, 9)
                      + [TIER[0][0] - 0.02, TIER[0][0], STAIR_S - 0.76, STAIR_S - 0.73, STAIR_S + 0.73, STAIR_S + 0.76, WALL_END + 0.02]))


def near_point(s, d):
    x, y = at(s, d)
    z = ground(s, d)
    floor_ = inside_house(x, y)
    if floor_ is not None:
        z = min(z, floor_ - 0.45)
    if abs(d) > 17.0:
        z -= 1.2   # the last strip dives under the hills: no edge to see
    return (x, y, z)


# Where the lawn grows (issue #374), as (rows of the drawn ground, from s, to s): the feet of
# the walls, between kerb and wall, and the gardens.
LAWN = [((2.46, 2.78, 3.05), -13.0, 43.0), ((-2.46, -2.78, -3.20), -13.0, 43.0),
        ((3.55, 4.3, 5.4, 6.8, 8.4), -12.0, 2.0), ((-3.6, -4.1, -4.8, -5.6, -6.8), -12.0, 12.0)]


# Where it doesn't: under the candle maker's house and over its step (issue #364). The downhill
# street's `s` and `d` are the plan's y and x, as (from s, to s, from d, to d).
LAWN_CUT = [(-4.2, 2.3, 3.4, 11.5), (-0.17, 1.27, 2.3, 3.2)]


def lawn_ground(name="street_lawn"):
    """What the lawn is scattered on, drawn nowhere: pieces of the drawn ground, vertex for
    vertex, so that every plant stands on it. Nothing on the stair."""
    m = Mesh(name)
    for rows, s0, s1 in LAWN:
        # A column at each edge of a cut, so that the grass stops there and not a cell early.
        cuts = [v for a, b, c, e in LAWN_CUT if min(rows) < e and max(rows) > c for v in (a, b)]
        ss = sorted(set([s for s in near_columns(False) if s0 <= s <= s1] + [v for v in cuts if s0 < v < s1]))

        def keep(s, d):
            if any(a < s < b and c < d < e for a, b, c, e in LAWN_CUT):
                return False
            return d > 0 or abs(s - STAIR_S) > 1.0
        # Faces up: the rows run away from the street's middle, to the right or to the left.
        m.sheet(ss, list(rows), near_point, "grass", keep=keep, flip=rows[0] > 0)
    return m


def near_ground(name="street_ground", s0=-30.0, s1=58.0, coarse=False, mesh=None):
    """The ground each side of the cobbles, finer by the street. `weights` beside each face's
    color are for the layers of a surface."""
    m = mesh or Mesh(name)
    ss = near_columns(coarse, s0, s1)
    right, left = near_rows(coarse)
    for ds, flip in ((right, False), (left, True)):
        P = {(s, d): near_point(s, d) for s in ss for d in ds}
        C = {k: soil(k[0], k[1], p[0], p[1]) for k, p in P.items()}
        for a, b in zip(ss, ss[1:]):
            for d0, d1 in zip(ds, ds[1:]):
                q = [(a, d0), (a, d1), (b, d1), (b, d0)]
                if flip:
                    q.reverse()
                pts = [P[k] for k in q]
                uv = [(p[0] / 1.4, p[1] / 1.4) for p in pts]
                m.face(pts, "grass", uv, [C[k][0] + C[k][1] for k in q], out=(0, 0, 1))
    return m


# The drawn cobbles' columns, which the walkable ground shares.
COBBLE_DS = steps(-ROAD - 0.2, ROAD + 0.2, 14)


def walk_ground(name="street_walk", s0=-14.0, s1=43.0):
    """What a walker stands on (issues #370, #375), the collision of `street_walk`: the drawn
    cobbles' own points, a row a metre (every other drawn one), within 1.5 cm of what is drawn,
    and the ground beside them."""
    m = Mesh(name)
    ss = sorted(set(steps(s0, s1, round(s1 - s0))
                    + [TIER[0][0] - 0.02, TIER[0][0], STAIR_S - 0.76, STAIR_S - 0.73, STAIR_S + 0.73, STAIR_S + 0.76, WALL_END + 0.02]))
    ds = [-8.4, -5.6, -3.22, -3.20] + COBBLE_DS + [5.4, 8.4]

    def point(s, d):
        x, y = at(s, d)
        if abs(d) <= ROAD + 0.21:
            return (x, y, road(s, d))
        z = ground(s, d)
        floor_ = inside_house(x, y)
        return (x, y, z if floor_ is None else min(z, floor_ - 0.45))
    m.sheet(ss, ds, point, "grass", flip=True)
    return m


def cobbles(name="street_cobbles", s0=-30.0, s1=58.0, coarse=False, mesh=None):
    m = mesh or Mesh(name)
    ss = steps(s0, s1, max(1, round((s1 - s0) / (3.0 if coarse else 0.5))))
    ds = steps(-ROAD - 0.2, ROAD + 0.2, 2) if coarse else COBBLE_DS

    def tone(s, d):
        k = 0.90 + 0.12 * fbm(s * 0.35, d * 0.5, 920) - 0.18 * smooth(1.3, 2.1, abs(d)) + 0.05 * math.exp(-((abs(d) - 0.75) / 0.3) ** 2)
        w = 0.05 * fbm(s * 0.2, d * 0.3, 921)
        return (min(1, 0.98 * k * (1 + w)), 0.95 * k, 0.90 * k * (1 - w))
    m.sheet(ss, ds, lambda s, d: at(s, d) + (road(s, d),), "cobbles", uv=lambda s, d: (d / TILE["cobbles"], s / TILE["cobbles"]), col=tone, flip=True)
    return m


def land_tone(x, y):
    """The hills' color: grass, dry patches, woods far off."""
    wood = smooth(0.02, 0.22, fbm(x * 0.022 + 7, y * 0.022, 930) + 0.1 * noise2(x * 0.2, y * 0.2, 931))
    e = lerp((0.51, 0.56, 0.39), (0.70, 0.63, 0.43), smooth(-0.2, 0.4, fbm(x * 0.03, y * 0.03, 932)))
    return lerp(e, (0.32, 0.38, 0.27), wood * smooth(30, 60, math.hypot(x, y - 20)))


def far_land(name="street_far", cell=8.0, size=200.0, tile=2.0):
    """The hills, under the near ground where that lies over them. The N64 takes 16 repeats of a
    64 texel picture to a side, so its copy has a wider `tile`."""
    m = Mesh(name)
    n = round(2 * size / cell)
    cx, cy = 0.0, 25.0
    line = [p for p, _ in _FAR]

    def z(x, y):
        e = math.sqrt(min((x - a) ** 2 + (y - b) ** 2 for a, b in line))
        return hills(x, y) - 2.5 * smooth(19.0, 13.0, e)
    xs, ys = steps(cx - size, cx + size, n), steps(cy - size, cy + size, n)
    Z = {(x, y): z(x, y) for x in xs for y in ys}
    m.sheet(xs, ys, lambda x, y: (x, y, Z[x, y]), "grass", uv=lambda x, y: (x / tile, y / tile), col=land_tone)
    return m


def sky(name="street_sky", r=230.0):
    """A dome: warm at the horizon and by the sun, blue above, a few long clouds."""
    m = Mesh(name)
    sun = math.radians(SUN[0])

    def point(a, e):
        return (r * math.cos(e) * math.cos(a), 25 + r * math.cos(e) * math.sin(a), r * math.sin(e) - 8.0)

    def tone(a, e):
        t = smooth(0.0, 1.0, e / (math.pi / 2)) ** 0.55
        c = lerp((0.98, 0.84, 0.66), (0.26, 0.47, 0.80), min(1.0, 1.5 * t))
        glow = math.exp(-((math.atan2(math.sin(a - sun), math.cos(a - sun)) / 0.9) ** 2)) * math.exp(-e * 2.2)
        c = lerp(c, (1.0, 0.86, 0.62), 0.7 * glow)
        u, v = math.cos(a) / (e + 0.25), math.sin(a) / (e + 0.25)
        cloud = smooth(0.05, 0.55, fbm(u * 0.9 + 11, v * 2.1, 940, 4)) * smooth(0.05, 0.25, e) * (1 - smooth(0.9, 1.4, e))
        return lerp(c, (1.0, 0.93, 0.84), 0.65 * cloud)
    es = [-0.06, 0.0, 0.05, 0.10, 0.16, 0.23, 0.31, 0.40, 0.50, 0.62, 0.76, 0.92, 1.10, 1.32, math.pi / 2]
    m.sheet(steps(0, 2 * math.pi, 72), es, point, "sky", col=tone, flip=True)
    return m


# ---- the houses ----
#
# A house stands around its own middle, its front towards -y, its ground floor at z = 0.
# `w` and `d` are cells. Sides are read from outside, left to right.

SUN = (231.0, 27.0)     # where the sun is: degrees about, degrees up

HOUSES = [
    dict(name="house-a", w=2, d=3, axis="y", jetty=0.45, plaster="lime",
         ground=dict(front=["wall_door", "wall_stone_b"], right=["wall_stone_a", "wall_stone_window", "wall_stone_b"],
                     back=["wall_stone_a", "wall_stone_b"], left=["wall_stone_b", "wall_stone_window", "wall_stone_a"]),
         upper=[dict(front=["wall_a", "wall_window"], right=["wall_window", "wall_b", "wall_a"], back=["wall_a", "wall_c"], left=["wall_a", "wall_window", "wall_c"])],
         chimney=(0.0, 1.9), open=True),
    dict(name="house-b", w=3, d=2, axis="x", jetty=0.0, plaster="ochre",
         ground=dict(front=["wall_stone_window", "wall_door", "wall_stone_a"], right=["wall_stone_b", "wall_stone_a"],
                     back=["wall_stone_a", "wall_stone_b", "wall_stone_a"], left=["wall_stone_a", "wall_stone_b"]),
         upper=[dict(front=["wall_c", "wall_window", "wall_c"], right=["wall_c", "wall_window"], back=["wall_a", "wall_c", "wall_a"], left=["wall_c", "wall_a"])],
         chimney=(-2.6, 0.0)),
    dict(name="house-c", w=2, d=2, axis="y", jetty=0.40, plaster="rose",
         ground=dict(front=["wall_stone_window", "wall_door"], right=["wall_stone_a", "wall_stone_b"], back=["wall_stone_a", "wall_stone_b"], left=["wall_stone_b", "wall_stone_a"]),
         upper=[dict(front=["wall_window", "wall_a"], right=["wall_a", "wall_window"], back=["wall_a", "wall_c"], left=["wall_c", "wall_a"]),
                dict(front=["wall_c", "wall_window"], right=["wall_window", "wall_c"], back=["wall_a", "wall_c"], left=["wall_a", "wall_c"])],
         chimney=(0.0, 1.7)),
    dict(name="house-d", w=3, d=2, axis="x", jetty=0.0, plaster="lime",
         ground=dict(front=["wall_stone_window", "wall_door", "wall_stone_window"], right=["wall_stone_a", "wall_stone_window"],
                     back=["wall_stone_a", "wall_stone_b", "wall_stone_a"], left=["wall_stone_b", "wall_stone_a"]),
         upper=[], chimney=(2.9, 0.0)),
    dict(name="house-e", w=2, d=3, axis="y", jetty=0.40, plaster="sage",
         ground=dict(front=["wall_door", "wall_stone_window"], right=["wall_stone_b", "wall_stone_a", "wall_stone_b"], back=["wall_stone_a", "wall_stone_b"],
                     left=["wall_stone_a", "wall_stone_b", "wall_stone_window"]),
         upper=[dict(front=["wall_window", "wall_b"], right=["wall_c", "wall_a", "wall_c"], back=["wall_a", "wall_c"], left=["wall_a", "wall_window", "wall_b"])],
         chimney=(0.0, 2.2)),
    dict(name="house-f", w=3, d=2, axis="x", jetty=0.40, plaster="cream",
         ground=dict(front=["wall_stone_a", "wall_door", "wall_stone_window"], right=["wall_stone_b", "wall_stone_a"],
                     back=["wall_stone_a", "wall_stone_b", "wall_stone_a"], left=["wall_stone_a", "wall_stone_window"]),
         upper=[dict(front=["wall_window", "wall_c", "wall_window"], right=["wall_a", "wall_window"], back=["wall_a", "wall_c", "wall_a"], left=["wall_window", "wall_a"])],
         chimney=(2.8, 0.0)),
    dict(name="house-g", w=3, d=2, axis="x", jetty=0.0, plaster="cream", far=True,
         ground=dict(front=["wall_stone_window", "wall_door", "wall_stone_a"], right=["wall_stone_b", "wall_stone_a"], back=["wall_stone_a"] * 3, left=["wall_stone_a"] * 2),
         upper=[dict(front=["wall_window", "wall_a", "wall_window"], right=["wall_a", "wall_window"], back=["wall_a"] * 3, left=["wall_window", "wall_a"])],
         chimney=(2.8, 0.0)),
]
BY_NAME = {h["name"]: h for h in HOUSES}


def stand(h, s, d, turn=0.0, floor=None, side=1):
    """Where a house stands: its front on the line `d`, its floor at the street's height
    by its door and a step. `side` -1 is the left of the street."""
    deep = h["d"] * HALF
    x, y = at(s, d + side * deep)
    deg = heading(s) - (180.0 if side > 0 else 0.0) + turn
    return (x, y, floor, deg)


def door_s(h, s, side=1):
    """How far along the street a house's door is."""
    i = h["ground"]["front"].index("wall_door")
    lx = -h["w"] * HALF + HALF + CELL * i
    return s - side * lx


PLACED = {
    "house-a": stand(BY_NAME["house-a"], 6.0, EDGE, floor=rise(9.0) + 0.06),
    "house-b": stand(BY_NAME["house-b"], 15.2, EDGE + 0.15, turn=1.5, floor=rise(15.2) + 0.25),
    "house-c": stand(BY_NAME["house-c"], 24.6, EDGE + 1.0, turn=30.0, floor=rise(25.5) + 0.20),
    "house-d": stand(BY_NAME["house-d"], 2.5, -7.2, turn=-3.0, floor=TIER[2][2] - 0.10, side=-1),
    "house-e": stand(BY_NAME["house-e"], 23.0, -EDGE - 0.3, turn=-2.0, floor=rise(23.0) + 0.25, side=-1),
    "house-f": stand(BY_NAME["house-f"], 35.5, EDGE + 0.4, turn=-4.0, floor=rise(35.5) + 0.20),
}
_g = (-58.0, 66.0)
PLACED["house-g"] = (_g[0], _g[1], hills(*_g) + 0.3, 62.0)


def ring(w, d):
    """(side, number, x, y, degrees) of every wall, seen from outside from left to right."""
    hw, hd = w * HALF, d * HALF
    for i in range(w):
        yield "front", i, -hw + HALF + CELL * i, -hd, 0
    for i in range(d):
        yield "right", i, hw, -hd + HALF + CELL * i, 90
    for i in range(w):
        yield "back", i, hw - HALF - CELL * i, hd, 180
    for i in range(d):
        yield "left", i, -hw, hd - HALF - CELL * i, 270


def corners(w, d):
    hw, hd = w * HALF, d * HALF
    return [(hw, -hd, 0), (hw, hd, 90), (-hw, hd, 180), (-hw, -hd, 270)]


def parts_of(h):
    """A house as (part, x, y, z, degrees)."""
    w, d = h["w"], h["d"]
    out = []
    put = lambda part, x, y, z, deg: out.append((part, x, y, z, deg))
    for side, i, x, y, deg in ring(w, d):
        put("foundation", x, y, 0, deg)
        put(h["ground"][side][i], x, y, 0, deg)
    for x, y, deg in corners(w, d):
        put("foundation_corner", x, y, 0, deg)
        put("corner_stone", x, y, 0, deg)
    top, shift = CELL, 0.0
    for n, storey in enumerate(h["upper"]):
        step = h["jetty"] if n == 0 or h["w"] == 2 and h["d"] == 2 else 0.0
        shift -= step
        for side, i, x, y, deg in ring(w, d):
            put("beams" if side == "front" and step else "band", x, y + shift, top, deg)
            put(storey[side][i], x, y + shift, top + BAND, deg)
        for x, y, deg in corners(w, d):
            put("corner_timber", x, y + shift, top + BAND, deg)
        top += BAND + CELL
    hw, hd = w * HALF, d * HALF
    if h["axis"] == "y":
        runs = [(hw, -hd + HALF + CELL * i + shift, 90, i == d - 1, i == 0) for i in range(d)] + \
               [(-hw, hd - HALF - CELL * i + shift, 270, i == d - 1, i == 0) for i in range(d)]
        ends = [(0, -hd + shift, 0), (0, hd + shift, 180)]
        ridge = [(0, -hd + HALF + CELL * i + shift, 90) for i in range(d)]
        tip = [(0, -hd + shift - 0.12, 90), (0, hd + shift + 0.12, 90)]
    else:
        runs = [(-hw + HALF + CELL * i, -hd + shift, 0, i == w - 1, i == 0) for i in range(w)] + \
               [(hw - HALF - CELL * i, hd + shift, 180, i == w - 1, i == 0) for i in range(w)]
        ends = [(hw, shift, 90), (-hw, shift, 270)]
        ridge = [(-hw + HALF + CELL * i, shift, 0) for i in range(w)]
    for n, (x, y, deg, last, first) in enumerate(runs):
        put(("roof_a", "roof_b")[n % 2], x, y, top, deg)
        put("roof_edge", x, y, top, deg)
        a = math.radians(deg)
        ex, ey = HALF * math.cos(a), HALF * math.sin(a)
        if last:
            put("roof_verge_a", x + ex, y + ey, top, deg)
        if first:
            put("roof_verge_b", x - ex, y - ey, top, deg)
    for x, y, deg in ends:
        put("gable", x, y, top, deg)
    for x, y, deg in ridge:
        put("roof_ridge", x, y, top + RISE, deg)
    a = math.radians(ridge[0][2])
    for (x, y, deg), s in ((ridge[0], -1), (ridge[-1], 1)):   # the ridge's own last tiles, over the verges
        put("ridge_end_b" if s < 0 else "ridge_end_a", x + s * HALF * math.cos(a), y + s * HALF * math.sin(a), top + RISE, deg)
    cx, cy = h["chimney"]
    put("chimney", cx, cy + shift, top + RISE, 0)
    return out


TOP = {h["name"]: CELL + len(h["upper"]) * (BAND + CELL) for h in HOUSES}


# ---- light copies: a cell is one picture, a roof four faces ----

# Where each wall is on the two sheets of facades (four pictures each).
UPPER = {"wall_a": (0, 1), "wall_c": (0, 1), "wall_window": (1, 1), "wall_b": (0, 0), "gable": (1, 0)}
LOWER = {"wall_stone_a": (0, 1), "wall_stone_b": (0, 1), "wall_stone_window": (1, 1), "wall_door": (0, 0), "foundation": (1, 0)}


def facade_uv(part, x, z):
    """Where (x, z) of a ground floor cell lies on the sheet of facades."""
    u, v = LOWER[part]
    return (u / 2 + 0.008 + (x + HALF) / CELL * 0.484, v / 2 + 0.008 + z / CELL * 0.484)


def door_shade(z):
    k = 0.82 + 0.18 * z / CELL      # as a wall's quad: darker at its foot
    return (k, k, k)


def door_cut(m, p):
    """The door's cell of a console house, its picture cut round the doorway, with the reveal
    and the sill through the wall (issue #377)."""
    def face(points):
        m.face([p((x, 0.0, z)) for x, z in points], "low_lower", [facade_uv("wall_door", x, z) for x, z in points],
               [door_shade(z) for _, z in points], out=turn_dir(p, (0, -1, 0)), smooth=False)
    line = arch(DOOR_W, 4)
    for a, b in ((-HALF, -DOOR_W), (DOOR_W, HALF)):
        face([(a, 0.0), (b, 0.0), (b, DOOR_SPRING), (a, DOOR_SPRING)])
        face([(a, DOOR_SPRING), (b, DOOR_SPRING), (b, CELL), (a, CELL)])
    for (ax, az), (bx, bz) in zip(line[1:-1], line[2:-1]):
        face([(ax, az), (bx, bz), (bx, CELL), (ax, CELL)])
    for (ax, az), (bx, bz) in zip(line, line[1:]):
        inward = (-(ax + bx) / 2, 0.0, min(0.0, DOOR_SPRING - (az + bz) / 2))
        m.face([p((ax, 0.0, az)), p((bx, 0.0, bz)), p((bx, STONE_T, bz)), p((ax, STONE_T, az))], "low_flat",
               col=(0.46, 0.42, 0.37), out=turn_dir(p, inward), smooth=False)
    m.face([p((-DOOR_W, 0.0, 0.015)), p((DOOR_W, 0.0, 0.015)), p((DOOR_W, STONE_T, 0.015)), p((-DOOR_W, STONE_T, 0.015))],
           "low_flat", col=(0.40, 0.36, 0.32), out=(0, 0, 1), smooth=False)


def door_low():
    """The consoles' door leaf: the doorway's picture, as it was painted shut."""
    m = Mesh("street_door_low")
    line = arch(DOOR_W, 4)
    m.face([(x, 0.0, z) for x, z in line], "low_lower", [facade_uv("wall_door", x, z) for x, z in line],
           [door_shade(z) for _, z in line], out=(0, -1, 0), smooth=False)
    return m


# The sides of each house no camera of the walk can see (the street's end walls hold it to
# x -3.5..6.5, z -17..16.5): the consoles' copies leave them out.
UNSEEN = {"house-a": ("back",), "house-b": ("back", "left"), "house-c": ("back", "left"),
          "house-d": ("back",), "house-e": ("right",), "house-f": ("back", "left"), "house-g": ("back", "right")}


def light_house(h, name=None):
    """A house for the consoles and for the far hill: its silhouette, with the jetty and the
    eaves, and a picture of each wall."""
    m = Mesh(name or "street_" + h["name"].replace("-", "_") + "_low")
    w, d = h["w"], h["d"]
    hw, hd = w * HALF, d * HALF

    def quad(x, y, z, deg, part, high=CELL, out=0.0, foot=1.0, head=1.0):
        sheet, table = ("low_upper", UPPER) if part in UPPER else ("low_lower", LOWER)
        u, v = table[part]
        p = Place(x, y, z, deg)
        uv = [(u / 2 + 0.008, v / 2 + 0.008), (u / 2 + 0.492, v / 2 + 0.008), (u / 2 + 0.492, v / 2 + 0.492), (u / 2 + 0.008, v / 2 + 0.492)]
        m.face([p((-HALF, -out, 0)), p((HALF, -out, 0)), p((HALF, 0, high)), p((-HALF, 0, high))], sheet, uv,
               [(foot, foot, foot)] * 2 + [(head, head, head)] * 2, smooth=False)
    tint = PLASTER[h["plaster"]]
    unseen = UNSEEN.get(h["name"], ())
    for side, i, x, y, deg in ring(w, d):
        if side in unseen:
            continue
        if h.get("open") and h["ground"][side][i] == "wall_door":
            door_cut(m, Place(x, y, 0, deg))
        else:
            quad(x, y, 0, deg, h["ground"][side][i], foot=0.82)
        quad(x, y, -3.0, deg, "foundation", out=0.35, foot=0.6, head=0.82)
    top, shift = CELL, 0.0
    for n, storey in enumerate(h["upper"]):
        step = h["jetty"] if n == 0 or w == 2 and d == 2 else 0.0
        if step:
            dark = (0.34, 0.27, 0.22)
            y0, y1 = -hd + shift - step, -hd + shift
            m.face([(-hw, y0, top), (-hw, y1, top), (hw, y1, top), (hw, y0, top)], "low_flat", col=dark, out=(0, 0, -1), smooth=False)
        shift -= step
        n0 = len(m.faces)
        for side, i, x, y, deg in ring(w, d):
            if side not in unseen:
                quad(x, y + shift, top, deg, storey[side][i], high=CELL + BAND, foot=0.92, head=0.80)
        m.faces[n0:] = [(p, t, uv, [tuple(c[k] * tint[k] for k in range(3)) for c in cs], sm) for p, t, uv, cs, sm in m.faces[n0:]]
        top += BAND + CELL
    k = RISE / SPAN
    half = hw if h["axis"] == "y" else hd
    run = (hd if h["axis"] == "y" else hw) + 0.28
    turn = Place(0, shift, top, 90 if h["axis"] == "y" else 0)
    for s in (-1, 1):   # slopes, their undersides and their ends
        ridge_z, eave = RISE + 0.1, half + EAVE
        a, b = (s * eave, -EAVE * k + 0.02), (0.0, ridge_z)
        pts = [turn((-run, a[0], a[1])), turn((run, a[0], a[1])), turn((run, b[0], b[1])), turn((-run, b[0], b[1]))]
        L = math.hypot(eave, b[1] - a[1])
        uv = [(-run / 3, 0), (run / 3, 0), (run / 3, L / 3), (-run / 3, L / 3)]
        c = mul((0.90, 0.80, 0.76), 1.0)
        m.face(pts, "low_tiles", uv, [mul(c, 0.84)] * 2 + [c] * 2, smooth=False, out=turn_dir(turn, (0, s, 1)))
        m.face([add(p, (0, 0, -0.16)) for p in pts], "low_flat", col=(0.30, 0.24, 0.20), smooth=False, out=turn_dir(turn, (0, -s, -1)))
        m.face([pts[0], pts[1], add(pts[1], (0, 0, -0.16)), add(pts[0], (0, 0, -0.16))], "low_flat", col=(0.50, 0.30, 0.22), smooth=False, out=turn_dir(turn, (0, s, 0)))
        for e, j0, j1 in ((-1, 0, 3), (1, 1, 2)):
            m.face([pts[j0], pts[j1], add(pts[j1], (0, 0, -0.2)), add(pts[j0], (0, 0, -0.2))], "low_flat", col=(0.42, 0.32, 0.25), smooth=False, out=turn_dir(turn, (e, 0, 0)))
    for e in (-1, 1):
        q = (run - 0.28) * e
        u0, v0 = 0.5, 0.0
        tri = [(q, -half, 0), (q, half, 0), (q, 0, RISE)]
        for s in (-1, 1):
            pts = [turn((q, 0, 0)), turn((q, s * half, 0)), turn((q, 0, RISE))]
            uv = [(u0 + 0.008, v0 + 0.008), (u0 + 0.492, v0 + 0.008), (u0 + 0.008, v0 + 0.492)]
            m.face(pts, "low_upper", uv, [mul(tint, 0.9)] * 2 + [mul(tint, 0.72)], smooth=False, out=turn_dir(turn, (e, 0, 0)))
    cx, cy = h["chimney"]
    for side in range(4):
        p = Place(cx, cy + shift, top + RISE, 90 * side)
        m.face([p((-0.36, -0.36, -0.8)), p((0.36, -0.36, -0.8)), p((0.36, -0.36, 1.55)), p((-0.36, -0.36, 1.55))], "low_flat",
               col=[(0.46, 0.33, 0.28)] * 2 + [(0.34, 0.26, 0.23)] * 2, smooth=False)
    m.face([(cx - 0.36, cy + shift - 0.36, top + RISE + 1.55), (cx + 0.36, cy + shift - 0.36, top + RISE + 1.55),
            (cx + 0.36, cy + shift + 0.36, top + RISE + 1.55), (cx - 0.36, cy + shift + 0.36, top + RISE + 1.55)], "low_flat", col=(0.2, 0.17, 0.16), smooth=False)
    return m


def turn_dir(place, v):
    a, o = place(v), place((0, 0, 0))
    return tuple(a[i] - o[i] for i in range(3))


PLASTER = {"lime": (1.0, 0.96, 0.88), "ochre": (0.98, 0.83, 0.60), "rose": (0.96, 0.76, 0.66), "sage": (0.84, 0.86, 0.74), "cream": (1.0, 0.91, 0.72)}


def joints(d, s0, length_, far):
    """The s of every joint of a wall laid along the line `d` in pieces of `length_`: what
    `along` puts a piece between, for a run's path."""
    out, s = [s0], s0
    while True:
        a = at(s, d)
        e = s
        while math.hypot(at(e, d)[0] - a[0], at(e, d)[1] - a[1]) < length_:
            e += 0.01
        if e > far + 0.4:
            return out
        out.append(e)
        s = e


def along(d, s0, length_, far=None):
    """Places every `length_` metres along the line `d`, from s0 to `far`: (s, x, y, degrees),
    each in the middle of its stretch."""
    out, s = [], s0
    while True:
        a = at(s, d)
        e = s
        while math.hypot(at(e, d)[0] - a[0], at(e, d)[1] - a[1]) < length_:
            e += 0.01
        if e > far + 0.4:
            return out
        b = at(e, d)
        out.append(((s + e) / 2, (a[0] + b[0]) / 2, (a[1] + b[1]) / 2, math.degrees(math.atan2(b[1] - a[1], b[0] - a[0]))))
        s = e


def light_street(i, s0, s1):
    """A stretch of the street for the consoles: ground, cobbles and the retaining wall."""
    m = Mesh(f"street_low_{i}")
    near_ground(s0=s0, s1=s1, coarse=True, mesh=m)
    cobbles(s0=s0, s1=s1, coarse=True, mesh=m)
    for a, b, top in TIER:
        for s in steps(a, b, 2)[:-1]:
            e = s + (b - a) / 2
            if s0 - 0.01 <= (s + e) / 2 < s1:
                p, q = at(s, -EDGE), at(e, -EDGE)
                zs, ze = rise(s) - 0.3, rise(e) - 0.3
                u0, u1 = s / 3, e / 3
                m.face([(p[0], p[1], zs), (q[0], q[1], ze), (q[0], q[1], top + 0.13), (p[0], p[1], top + 0.13)], "stone",
                       [(u0, zs / 3), (u1, ze / 3), (u1, top / 3), (u0, top / 3)], [(0.66, 0.65, 0.58)] * 2 + [(0.96, 0.94, 0.86)] * 2,
                       out=(at(s, 0)[0] - p[0], at(s, 0)[1] - p[1], 0), smooth=False)
    near_zero(m)
    return m


def near_zero(m):
    """Each material's UVs moved by whole repeats, which a tiling texture doesn't show, until
    their middle is within one of 0: the N64's RSP reads them as s5.10, and a mesh with one
    past 32 repeats is the CPU's whole (`RspReject::TexturedMesh`)."""
    shift = {}
    for mat in {f[1] for f in m.faces}:
        uvs = [c for f in m.faces if f[1] == mat for c in f[2]]
        shift[mat] = tuple(math.floor((min(c[k] for c in uvs) + max(c[k] for c in uvs)) / 2) for k in (0, 1))
    m.faces = [(pts, mat, [(u - shift[mat][0], v - shift[mat][1]) for u, v in uv], cols, smooth_)
               for pts, mat, uv, cols, smooth_ in m.faces]


STRETCHES = [(-14.0, -5.0), (-5.0, 4.0), (4.0, 13.0), (13.0, 22.0), (22.0, 31.0), (31.0, 43.0)]


def worlds():
    """Every mesh that is not a part of the kit: name -> how it is made."""
    out = {"street_ground": near_ground, "street_cobbles": cobbles, "street_far": far_land, "street_sky": sky, "street_walk": walk_ground,
           "street_lawn": lawn_ground,
           "street_far_low": lambda: far_land("street_far_low", 50.0, 100.0, 16.0)}
    for i, (a, b) in enumerate(STRETCHES):
        out[f"street_low_{i}"] = lambda i=i, a=a, b=b: light_street(i, a, b)
    for h in HOUSES:
        out["street_" + h["name"].replace("-", "_") + "_low"] = lambda h=h: light_house(h)
    out["street_room_low"] = light_room
    out["street_door_low"] = door_low
    return out


def light_room():
    """House A's room for the consoles: what its doorway and its `inside` camera show. Its
    middle is the room's, its floor z = 0."""
    m = Mesh("street_room_low")
    r, h = 2.65, 3.06
    warm = (0.78, 0.66, 0.50)
    near_fire = lambda x, y, z: 0.74 + 0.60 * math.exp(-((x) ** 2 + (y - 2.2) ** 2 + (z - 0.6) ** 2) / 7.0)
    tone = lambda c: lambda p: tuple(min(1.0, c[k] * near_fire(*p) * (1.0, 0.92, 0.82)[k]) for k in range(3))

    def plane(us, vs, at_, mat, c, flip=False, uv=1.5):
        t = tone(c)
        m.sheet(us, vs, at_, mat, uv=lambda u, v: (u / uv, v / uv), col=lambda u, v: t(at_(u, v)), flip=flip, smooth=False)
    us = steps(-r, r, 4)
    plane(us, steps(-r, 3.0, 4), lambda x, y: (x, y, 0.0), "planks", (0.95, 0.82, 0.68))
    plane(us, steps(-r, 3.0, 4), lambda x, y: (x, y, h), "planks", (0.55, 0.46, 0.38), flip=True)
    plane(us, steps(0, h, 2), lambda x, z: (x, 2.95, z), "plaster", warm)
    plane(steps(-r, 2.95, 4), steps(0, h, 2), lambda y, z: (-r, y, z), "plaster", warm)
    plane(steps(-r, 2.95, 4), steps(0, h, 2), lambda y, z: (r, y, z), "plaster", warm, flip=True)
    door = -HALF   # the doorway, in the wall towards the street
    for a, b in ((-r, door - DOOR_W), (door + DOOR_W, r)):
        plane([a, b], [0.0, DOOR_SPRING, h], lambda x, z: (x, -r, z), "plaster", warm, flip=True)
    line = arch(DOOR_W, 4)[1:-1]
    for (ax, az), (bx, bz) in zip(line, line[1:]):
        points = [(door + ax, -r, az), (door + bx, -r, bz), (door + bx, -r, h), (door + ax, -r, h)]
        m.face(points, "plaster", [(x / 1.5, z / 1.5) for x, _, z in points], [tone(warm)(q) for q in points], out=(0, 1, 0), smooth=False)
    for x in (-1.9, -0.65, 0.65, 1.9):
        m.beam((x, -r, h - 0.10), (x, 2.95, h - 0.10), 0.18, 0.18, mat="low_flat", col=(0.30, 0.22, 0.16), seg=1, bevel=0.0, rough=0, ends=False)

    def box(c, size, col, glow=False):
        b = Mesh("b")
        b.stone(c, size, "low_flat", 0.0, 0.0, 1, col=col, skip="-z")
        for pts, mat, uv, cols, sm in b.faces:
            if max(max(p[i] for p in pts) - min(p[i] for p in pts) for i in range(3)) > 0.01 and len(pts) == 4:
                n = [max(p[i] for p in pts) - min(p[i] for p in pts) for i in range(3)]
                if sum(v > 0.01 for v in n) >= 2:
                    m.faces.append((pts, mat, uv, cols if glow else [tone(col)(p) for p in pts], False))
    for s in (-1, 1):
        box((s * 0.8, 2.55, 0.62), (0.34, 0.70, 1.25), (0.66, 0.58, 0.48))
    box((0, 2.5, 1.37), (2.1, 0.66, 0.24), (0.40, 0.29, 0.20))
    box((0, 2.62, 2.28), (1.9, 0.55, 1.6), (0.72, 0.62, 0.48))
    m.face([(-0.64, 2.90, 0), (0.64, 2.90, 0), (0.64, 2.90, 1.25), (-0.64, 2.90, 1.25)], "low_flat", col=[(1.0, 0.52, 0.16)] * 2 + [(0.16, 0.08, 0.05)] * 2, out=(0, -1, 0), smooth=False)
    box((1.25, -0.9, 0.74), (0.9, 1.9, 0.07), (0.72, 0.56, 0.38))
    for x in (0.9, 1.6):
        for y in (-1.7, -0.1):
            box((x, y, 0.36), (0.1, 0.1, 0.72), (0.40, 0.29, 0.20))
    for x, y, k in ((2.25, 2.0, 1.0), (1.72, 2.25, 0.82), (-2.2, 2.1, 0.9)):
        b = Mesh("barrel")
        b.lathe([(0.27 * k, 0), (0.345 * k, 0.46 * k), (0.27 * k, 0.92 * k), (0.0, 0.90 * k)], 7, "low_flat", col=(0.60, 0.44, 0.30), smooth=False)
        for pts, mat, uv, cols, sm in b.faces:
            pts = [add(p, (x, y, 0)) for p in pts]
            m.faces.append((pts, mat, uv, [tone((0.60, 0.44, 0.30))(p) for p in pts], sm))
    return m
