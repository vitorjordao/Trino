# The old street's kit (issue #361): one function per part, each giving a `Mesh`. Plain
# Python; `old_street.py` writes the `.glb` files. #370 turns the same parts into a kit file.
#
# The rules every part keeps:
# - a cell is 3 m wide and 3 m high, parts snap by 1.5 m, foundations go 4 m down;
# - a wall runs along x from -1.5 to 1.5, its outside looks along -y at y = 0 and its
#   thickness is behind it; its origin is the middle of its foot;
# - a corner's origin is the corner: the building is at x < 0, y > 0;
# - a border another part meets (x = -1.5 and 1.5, the foot and the top) has no bumps;
# - a socket is named for its side, `snap.left` (x = -), `snap.right`, `snap.top`,
#   `snap.bottom`..., faces away from the part, and the kit says which of which kinds join.
import math

from old_street_mesh import (Mesh, Place, TILE, add, fbm, mul, newell, noise2, rnd, smooth, spread, steps, unit)

CELL, HALF = 3.0, 1.5
DEEP = 4.0                       # how far a foundation goes down
STONE_T, TIMBER_T = 0.35, 0.20   # wall thickness
POST = -HALF + 0.15             # where a timber wall's own post stands: clear of the border the next one meets
BAND = 0.30                      # the floor's beams, between two storeys
RISE, SPAN = 3.5, 3.0            # a roof's half: over 3 m, up 3.5 m (49 degrees)
EAVE = 0.5                       # how far a roof passes its wall

OAK = (0.60, 0.48, 0.38)
OAK_PALE = (0.86, 0.74, 0.62)
# Dressed stone wears the trim sheet, which holds its color: this only tones it down.
DRESSED = (0.91, 0.88, 0.87)
RUBBLE = (0.96, 0.92, 0.86)
CLAY = (0.90, 0.80, 0.76)
IRON = (0.16, 0.15, 0.15)
INSIDE = (0.80, 0.72, 0.60)


def bump(x, z, top, seed, amp=0.035, side=0.35):
    """How far a rubble face stands out: nothing at the borders a neighbour meets."""
    e = smooth(0, side, HALF - abs(x)) * smooth(0, 0.3, z) * smooth(0, 0.3, top - z)
    return amp * e * (0.35 + fbm(x * 1.7 + seed * 3.1, z * 1.7, seed))


# No mason lets a stone stand out of the dressed work: this far from a part's two ends (the
# quoins reach 0.6 m along a house's walls, a wall's piers less), and a joint's width from
# frames and the plinth.
QUOIN, PIER, JOINT = 0.66, 0.30, 0.06


def rubble(m, seed, top=CELL, keep=None, inside=True, xs=None, zs=None, stones=7, foot=0.0, col=RUBBLE, clear=(), end=QUOIN):
    xs = xs or steps(-HALF, HALF, 12)
    zs = zs or steps(foot, top, 12)

    def tone(x, z):
        k = 1.0 + 0.16 * fbm(x * 0.7 + seed, z * 0.7, seed + 5)
        w = 0.05 * fbm(x * 0.5, z * 0.5 + seed, seed + 9)
        return (col[0] * k * (1 + w), col[1] * k, col[2] * k * (1 - w))

    m.sheet(xs, zs, lambda x, z: (x, -bump(x, z - foot, top - foot, seed), z), "stone", keep,
            uv=lambda x, z: (x / TILE["stone"], z / TILE["stone"]), col=tone)
    if inside:
        def soot(x, z):
            k = 0.72 + 0.28 * smooth(0, 0.5, z) * smooth(0, 0.7, top - z)
            return tuple(c * k for c in INSIDE)
        m.sheet(xs, zs, lambda x, z: (x, STONE_T, z), "plaster", keep,
                uv=lambda x, z: (x / 3, z / 3), col=soot, flip=True)
    for i in range(stones):   # stones that stand out of the face, the texture going on over them
        for t in range(12):
            w, h = spread(0.24, 0.46, seed, i, t, 1), spread(0.13, 0.24, seed, i, t, 2)
            x = spread(-HALF + end + w / 2, HALF - end - w / 2, seed, i, t, 3)
            z = spread(foot + h / 2 + 0.14, top - h, seed, i, t, 4)
            framed = any(x + w / 2 > a and x - w / 2 < b and z + h / 2 > c and z - h / 2 < d for a, b, c, d in clear)
            if not framed and (not keep or all(keep(x + a * w * 0.75, z + b * h * 0.9) for a in (-1, 0, 1) for b in (-1, 0, 1))):
                m.stone((x, 0.02, z), (w, 0.14 + spread(0, 0.05, seed, i, 5), h), "stone", 0.035, 0.012,
                        seed * 31 + i, skip="+y", col=tone(x, z))
                break


# ---- ground floor: stone ----

def wall_stone(seed=1, name="wall_stone_a"):
    m = Mesh(name)
    rubble(m, seed)
    sides(m, CELL)
    return m


def sides(m, top):
    """A wall's sockets: the kit (`kits/old_street.kit.ron`) joins them."""
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("top", (0, 0, top), "up")
    m.socket("bottom", (0, 0, 0), "down")


DOOR_W, DOOR_SPRING = 0.60, 1.60    # half the door's width; where its arch starts


def arch_top(x, r=DOOR_W):
    return DOOR_SPRING + math.sqrt(max(0.0, r * r - x * x))


def wall_door():
    """A round-headed stone doorway. The leaf is a part of its own, at `snap.hinge`."""
    m = Mesh("wall_door")
    r = DOOR_W + 0.13
    keep = lambda x, z: not (abs(x) < r and z < (DOOR_SPRING + math.sqrt(max(0, r * r - x * x)) if z > DOOR_SPRING else 9))
    reach = DOOR_W + 0.38 + JOINT   # the jambs' and the arch's stones, and a joint
    rubble(m, 4, keep=keep, xs=steps(-HALF, HALF, 24), zs=steps(0, CELL, 24), stones=5,
           clear=[(-reach, reach, 0.0, DOOR_SPRING + reach)])
    deep = STONE_T + 0.09
    z = 0.0
    for i in range(5):
        h = [0.34, 0.27, 0.36, 0.30, 0.33][i]
        for s in (-1, 1):
            w = [0.36, 0.24][(i + (s > 0)) % 2] + spread(-0.02, 0.02, i, s + 1, 8)
            m.stone((s * (DOOR_W + w / 2), deep / 2 - 0.06, z + h / 2), (w, deep, h - 0.012), bevel=0.025,
                    jitter=0.01, seed=40 + i * 2 + (s > 0), col=DRESSED)
        z += h
    n = 9
    for i in range(n):
        a = math.pi * (i + 0.5) / n
        key = i == n // 2
        ring, out = 0.27 + (0.07 if key else 0.0), 0.02 if key else 0.0
        R = DOOR_W + ring / 2
        m.stone((math.cos(a) * R, deep / 2 - 0.06 - out / 2, DOOR_SPRING + math.sin(a) * R),
                (ring, deep + out, math.pi * (DOOR_W + 0.13) / n - 0.012), bevel=0.022, jitter=0.008, seed=60 + i,
                tilt=math.degrees(a), col=DRESSED)
    m.stone((0, 0.02, -0.03), (1.42, 0.62, 0.14), bevel=0.03, jitter=0.01, seed=77, col=mul(DRESSED, 0.9))
    sides(m, CELL)
    m.mark("hinge", (-DOOR_W - 0.005, 0.17, 0.05), 0)
    m.mark("portal", (0, STONE_T / 2, 1.1), 0)
    return m


LEAF_W = 2 * DOOR_W + 0.01    # a shut leaf meets both jambs and the arch


def leaf_top(x):
    """The shut leaf's height at x, from its hinge: under the arch."""
    return arch_top(x - DOOR_W - 0.005, DOOR_W + 0.005) - 0.055


def backing(m, y, out):
    """Dark wood inside a shut leaf, seen only in the gaps between its boards."""
    xs = steps(0.01, LEAF_W - 0.01, 6)
    m.sheet(xs, [0.0, 1.0], lambda x, v: (x, y, -0.005 + v * (leaf_top(x) - 0.005)), "planks",
            col=lambda x, v: (0.22, 0.17, 0.13), flip=out > 0)


def door_leaf():
    """Six boards, two iron straps, a ring. Its origin is the hinge at its foot, the leaf shut."""
    m = Mesh("door_leaf")
    W, t = LEAF_W, 0.055
    n = 6
    for i in range(n):
        x0, x1 = W * i / n + 0.004, W * (i + 1) / n - 0.004
        top = leaf_top
        k = spread(0.72, 1.0, i, 301)
        c = mul((0.80, 0.66, 0.52), k)
        xs = steps(x0, x1, 2)
        for y, flip in ((0.0, False), (t, True)):
            off = spread(0, 0.006, i, 302)
            m.sheet(xs, [0.0, 1.0], lambda x, v: (x, y + (off if y == 0 else -off), -0.01 + v * (top(x) + 0.01)), "planks",
                    uv=lambda x, v: (v * 1.4 + rnd(i, 4), (x - x0) / (x1 - x0) / 12 + i / 12), col=lambda x, v: c, flip=flip)
        m.face([(x0, 0, top(x0)), (xs[1], 0, top(xs[1])), (x1, 0, top(x1)), (x1, t, top(x1)), (xs[1], t, top(xs[1])),
                (x0, t, top(x0))], "planks", col=mul(c, 0.7), out=(0, 0, 1))
    backing(m, t / 2, out=-1)
    for x, out in ((0.004, (-1, 0, 0)), (W - 0.004, (1, 0, 0))):
        z = leaf_top(x)
        m.face([(x, 0, -0.01), (x, t, -0.01), (x, t, z), (x, 0, z)], "planks", col=(0.5, 0.42, 0.34), out=out)
    for z in (0.42, 1.52):
        m.beam((0.0, -0.012, z), (W * 0.86, -0.012, z), 0.055, 0.022, up=(0, -1, 0), mat="iron", bevel=0.004, seg=2,
               rough=0.001, col=IRON, taper=0.6, seed=int(z * 10))
        for i in range(5):
            m.stone((0.08 + i * 0.2, -0.028, z), (0.022, 0.014, 0.022), "iron", 0.006, 0.0, i, col=mul(IRON, 1.3), skip="+y")
        m.beam((0.05, t + 0.03, z), (W - 0.05, t + 0.03, z), 0.13, 0.05, up=(0, -1, 0), mat="timber", col=OAK, seg=1, seed=8)
    for i in range(10):   # the ring handle
        a, b = 2 * math.pi * i / 10, 2 * math.pi * (i + 1) / 10
        c = (W - 0.14, -0.022, 1.0)
        m.beam(add(c, (0.055 * math.cos(a), 0, 0.055 * math.sin(a))), add(c, (0.055 * math.cos(b), 0, 0.055 * math.sin(b))),
               0.014, 0.014, up=(0, -1, 0), mat="iron", col=IRON, seg=1, bevel=0.003, rough=0, ends=False)
    m.mark("hinge", (0, 0, 0), 180)
    return m


def door_leaf_in():
    """The shut leaf from the room: its boards and the two ledges. The room's own face of the
    door (issue #377), drawn while the street is not."""
    m = Mesh("door_leaf_in")
    n = 6
    for i in range(n):
        # The end boards run into the reveal: no slit of light round the shut door.
        x0, x1 = LEAF_W * i / n + (0.004 if i else -0.012), LEAF_W * (i + 1) / n - (0.004 if i < n - 1 else -0.012)
        c = mul((0.80, 0.66, 0.52), spread(0.72, 1.0, i, 303))
        m.sheet(steps(x0, x1, 2), [0.0, 1.0], lambda x, v: (x, 0.0, -0.05 + v * (leaf_top(x) + 0.08)), "planks",
                uv=lambda x, v: (v * 1.4 + rnd(i, 5), (x - x0) / (x1 - x0) / 12 + i / 12), col=lambda x, v: c, flip=True)
    backing(m, -0.008, out=1)
    for z in (0.42, 1.52):
        m.beam((0.05, 0.022, z), (LEAF_W - 0.05, 0.022, z), 0.13, 0.04, up=(0, -1, 0), mat="timber", col=OAK, seg=1, seed=9)
    return m


def arch(r, n=8):
    """The outline of a round-headed doorway of half width r, from its left foot to its right:
    (x, z) on the doorway's middle."""
    return [(-r, 0.0)] + [(-r * math.cos(math.pi * i / n), DOOR_SPRING + r * math.sin(math.pi * i / n)) for i in range(n + 1)] + [(r, 0.0)]


def door_dark():
    """What fills a shut doorway while the room behind it loads: the portal's stand-in. Its
    origin is the portal's middle, 1.12 m up."""
    m = Mesh("door_dark")
    m.face([(x, 0.0, z - 1.12) for x, z in arch(DOOR_W, 6)], "low_flat", col=(0.0, 0.0, 0.0), out=(0, -1, 0), smooth=False)
    return m


ROOM_TOP = CELL + BAND      # the room's walls reach the boards over them
REVEAL = DOOR_W + 0.005     # half the doorway's width from inside: hidden behind the street's jambs from outside


PROUD = 0.10                # how deep a room's surround stones are: 7 cm of it before the plaster
SURROUND = (DRESSED[0] * 0.80, DRESSED[1] * 0.78, DRESSED[2] * 0.76)


def room_wall(window=False, doorway=False):
    """One cell of the room's own wall, in the frame of the stone wall it lines (x along it, y
    into the house): plaster 2 cm inside that wall's inner face, so neither is drawn for the
    other, and what the room shows of its window or door."""
    m = Mesh("room_wall")
    y = STONE_T + 0.02
    wx, w0, w1 = 0.40, 1.15, 2.10

    def soot(x, z):
        k = 0.72 + 0.28 * smooth(0, 0.5, z) * smooth(0, 0.7, CELL - z)
        return tuple(c * k for c in INSIDE)

    # Each face has a twin behind it that looks out: a shadow map takes a face from the
    # side it looks to, and the sun comes from the street.
    behind = y - 0.008

    def plaster(xs, keep=None):
        for at, flip in ((y, True), (behind, False)):
            m.sheet(xs, zs, lambda x, z: (x, at, z), "plaster", keep, uv=lambda x, z: (x / 3, z / 3), col=soot, flip=flip)
    # One list of heights for every cell, so neighbours share their edges' corners.
    zs = [0.0, 0.3, 0.6, 0.9, 1.1, DOOR_SPRING, 2.15, 2.4, 2.7, CELL, ROOM_TOP]
    if doorway:
        plaster(steps(-HALF, -REVEAL, 4))
        plaster(steps(REVEAL, HALF, 4))
        xs = [-REVEAL * math.cos(math.pi * i / 8) for i in range(9)]
        over = lambda x: arch_top(x, REVEAL)
        levels = [z for z in zs if z > arch_top(0.0, REVEAL)]
        rise = lambda x, j: over(x) if j == 0 else levels[j - 1]
        for at, flip in ((y, True), (behind, False)):
            m.sheet(xs, list(range(len(levels) + 1)), lambda x, j: (x, at, rise(x, j)), "plaster",
                    uv=lambda x, j: (x / 3, rise(x, j) / 3), col=lambda x, j: soot(x, rise(x, j)), flip=flip)
        # The reveal, from the wall's face back to the leaf.
        line = arch(REVEAL)
        for (ax, az), (bx, bz) in zip(line, line[1:]):
            inward = (-(ax + bx) / 2, 0.0, min(0.0, DOOR_SPRING - (az + bz) / 2))
            m.face([(ax, 0.28, az), (bx, 0.28, bz), (bx, y, bz), (ax, y, az)], "dressed", col=mul(DRESSED, 0.85), out=inward)
        # Cut stone round it, as the street side has: the jambs in turn long and short, the arch.
        z = 0.0
        for i, h in enumerate((0.34, 0.27, 0.36, 0.30, 0.33)):
            for s in (-1, 1):
                w = [0.36, 0.24][(i + (s > 0)) % 2]
                m.stone((s * (REVEAL + w / 2), y + 0.025, z + h / 2), (w, PROUD, h - 0.012), bevel=0.022, jitter=0.006,
                        seed=400 + i * 2 + (s > 0), col=SURROUND, skip="-y")
            z += h
        for i in range(9):
            a = math.pi * (i + 0.5) / 9
            ring = 0.27 + (0.07 if i == 4 else 0.0)
            R = REVEAL + ring / 2
            m.stone((math.cos(a) * R, y + 0.025, DOOR_SPRING + math.sin(a) * R), (ring, PROUD, math.pi * (REVEAL + 0.13) / 9 - 0.012),
                    bevel=0.022, jitter=0.006, seed=420 + i, tilt=math.degrees(a), col=SURROUND, skip="-y")
    elif window:
        x, z0, z1 = wx + 0.02, w0 - 0.05, w1 + 0.05
        keep = hole(-x, x, z0, z1)
        plaster([-HALF, -1.0, -x, 0.0, x, 1.0, HALF], keep)
        for s in (-1, 1):
            m.face([(s * x, 0.22, z0), (s * x, y, z0), (s * x, y, z1), (s * x, 0.22, z1)], "plaster", col=mul(INSIDE, 0.9), out=(-s, 0, 0))
        for z, up in ((z0, 1), (z1, -1)):
            m.face([(-x, 0.22, z), (x, 0.22, z), (x, y, z), (-x, y, z)], "plaster", col=mul(INSIDE, 0.9), out=(0, 0, up))
        glass = Mesh("glass")
        panes(glass, -wx, wx, w0, w1, 0.0, 4, 5, inside=False)
        m.join(glass, Place(0.0, 0.20, 0.0, 180.0, mirror=True))
        m.stone((0, y + 0.025, w0 - 0.10), (1.16, PROUD, 0.18), bevel=0.022, jitter=0.006, seed=440, col=SURROUND, skip="-y")
        m.stone((0, y + 0.025, w1 + 0.15), (1.30, PROUD, 0.26), bevel=0.022, jitter=0.006, seed=441, col=SURROUND, skip="-y")
        for s in (-1, 1):
            for i in range(3):
                w = [0.27, 0.17][(i + (s > 0)) % 2]
                h = (w1 - w0) / 3
                m.stone((s * (x + w / 2), y + 0.025, w0 + h * (i + 0.5)), (w, PROUD, h - 0.012), bevel=0.022, jitter=0.006,
                        seed=442 + i * 2 + (s > 0), col=SURROUND, skip="-y")
    else:
        plaster(steps(-HALF, HALF, 8))
    return m


def room_walls():
    """House A's room from inside (issue #377): with the door shut the street is not drawn, so
    the room has its own front and side walls. Its origin is the room's middle, on its floor."""
    m = Mesh("room_walls")
    m.join(room_wall(doorway=True), Place(-HALF, -CELL, 0.0, 0.0))
    m.join(room_wall(), Place(HALF, -CELL, 0.0, 0.0))
    for i, y in enumerate((-HALF, HALF)):
        m.join(room_wall(window=i == 1), Place(CELL, y, 0.0, 90.0))
        m.join(room_wall(window=i == 0), Place(-CELL, -y, 0.0, 270.0))
    # A lid over the ceiling, inside the storey above, where nothing sees it: boards alone are
    # too thin a caster at their edges, and the low sun came in under them.
    top, r = ROOM_TOP + 0.6, CELL - STONE_T - 0.03
    corners = [(-r, -r), (r, -r), (r, CELL), (-r, CELL)]
    m.face([(x, y, top) for x, y in corners], "timber", col=mul(OAK, 0.35), out=(0, 0, 1))
    for (ax, ay), (bx, by) in zip(corners, corners[1:] + corners[:1]):
        m.face([(ax, ay, CELL), (bx, by, CELL), (bx, by, top), (ax, ay, top)], "timber", col=mul(OAK, 0.35),
               out=((ax + bx) / 2, (ay + by) / 2, 0))
    # Under the floor's boards: with the street not drawn, their gaps would show the sky.
    m.face([(-CELL, -CELL, -0.06), (CELL, -CELL, -0.06), (CELL, CELL, -0.06), (-CELL, CELL, -0.06)], "timber",
           col=mul(OAK, 0.35), out=(0, 0, 1))
    # Over the back wall's two timber panels, up to the boards.
    for x in (-HALF, HALF):
        m.face([(x - HALF, CELL - 0.02, CELL - 0.02), (x + HALF, CELL - 0.02, CELL - 0.02), (x + HALF, CELL - 0.02, ROOM_TOP),
                (x - HALF, CELL - 0.02, ROOM_TOP)], "timber", col=mul(OAK, 0.7), out=(0, -1, 0))
    return m


def hole(x0, x1, z0, z1):
    return lambda x, z: not (x0 < x < x1 and z0 < z < z1)


def panes(m, x0, x1, z0, z1, y, cols=4, rows=6, inside=True):
    """Leaded glass in a timber frame, dark from the street."""
    for face, flip in ((y, False),) + (((y + 0.018, True),) if inside else ()):
        m.sheet([x0, (x0 + x1) / 2, x1], steps(z0, z1, 3), lambda x, z: (x, face, z), "glass",
                col=lambda x, z: mul((0.20, 0.25, 0.28), 0.8 + 0.5 * (z - z0) / (z1 - z0)), flip=flip)
    f = 0.055
    # Where bars cross, one family stands over a centimetre behind the other: no faces in one plane.
    for a, b in (((x0, y, z0), (x0, y, z1)), ((x1, y, z0), (x1, y, z1)), (((x0 + x1) / 2, y, z0), ((x0 + x1) / 2, y, z1))):
        m.beam(a, b, f, 0.06, up=(0, -1, 0), seg=1, bevel=0.008, rough=0.001, col=mul(OAK, 0.9), seed=int(a[0] * 100) + 7, ends=False)
    for z in (z0, z1):
        m.beam((x0, y + 0.012, z), (x1, y + 0.012, z), f, 0.06, up=(0, -1, 0), seg=1, bevel=0.008, rough=0.001, col=mul(OAK, 0.9), seed=int(z * 100), ends=False)
    lead = (0.24, 0.24, 0.25)
    for i in range(1, cols):
        x = x0 + (x1 - x0) * i / cols
        if abs(x - (x0 + x1) / 2) > 0.01:
            m.beam((x, y - 0.020, z0 + f / 2), (x, y - 0.020, z1 - f / 2), 0.012, 0.012, up=(0, -1, 0), mat="iron", seg=1, bevel=0.003, rough=0, col=lead, ends=False)
    for i in range(1, rows):
        z = z0 + (z1 - z0) * i / rows
        m.beam((x0 + f / 2, y - 0.008, z), (x1 - f / 2, y - 0.008, z), 0.012, 0.012, up=(0, -1, 0), mat="iron", seg=1, bevel=0.003, rough=0, col=lead, ends=False)


def wall_stone_window():
    """A small window in the stone: a lintel, a sill and jambs of cut stone."""
    m = Mesh("wall_stone_window")
    x, z0, z1 = 0.40, 1.15, 2.10
    rubble(m, 9, keep=hole(-x - 0.1, x + 0.1, z0 - 0.1, z1 + 0.15), xs=steps(-HALF, HALF, 24), zs=steps(0, CELL, 24), stones=5,
           clear=[(-x - 0.27 - JOINT, x + 0.27 + JOINT, z0 - 0.18 - JOINT, z1 + 0.27 + JOINT)])
    deep = STONE_T + 0.08
    m.stone((0, deep / 2 - 0.10, z0 - 0.09), (1.16, deep + 0.05, 0.18), jitter=0.01, seed=101, col=DRESSED)
    m.stone((0, deep / 2 - 0.055, z1 + 0.13), (1.30, deep, 0.27), jitter=0.012, seed=102, col=DRESSED)
    for s in (-1, 1):
        for i in range(3):
            w = [0.27, 0.17][(i + (s > 0)) % 2]
            h = (z1 - z0) / 3
            m.stone((s * (x + w / 2), deep / 2 - 0.05, z0 + h * (i + 0.5)), (w, deep, h - 0.01), bevel=0.022, jitter=0.008,
                    seed=110 + i * 2 + (s > 0), col=DRESSED)
    panes(m, -x, x, z0, z1, 0.16, 4, 5)
    sides(m, CELL)
    return m


def corner_stone():
    """Quoins, long and short in turn."""
    m = Mesh("corner_stone")
    z, i = 0.0, 0
    while z < CELL - 0.05:
        h = min(spread(0.25, 0.36, i, 200), CELL - z)
        if CELL - z - h < 0.15:
            h = CELL - z
        a, b = (0.56, 0.32) if i % 2 == 0 else (0.32, 0.56)
        a, b = a + spread(-0.05, 0.05, i, 201), b + spread(-0.05, 0.05, i, 202)
        o = 0.035 + spread(0, 0.02, i, 203)
        m.stone((o - a / 2, b / 2 - o, z + h / 2), (a, b, h - 0.012), jitter=0.011, seed=210 + i, col=DRESSED)
        z, i = z + h, i + 1
    m.socket("top", (0, 0, CELL), "up")
    m.socket("bottom", (0, 0, 0), "down")
    return m


# ---- foundations ----

def batter(z):
    """How far a foundation stands out at depth z (negative)."""
    return 0.07 + 0.11 * -z


def foundation():
    """Rough stone 4 m down, wider as it goes: a house stands on any slope the kit meets."""
    m = Mesh("foundation")
    xs, zs = steps(-HALF, HALF, 10), steps(-DEEP, 0, 14)

    def at(x, z):
        e = smooth(0, 0.35, HALF - abs(x)) * smooth(0, 0.3, -z)
        return (x, -batter(z) - 0.07 * e * (0.3 + fbm(x * 1.4, z * 1.4, 33)), z)

    def tone(x, z):
        k = (0.80 + 0.14 * fbm(x * 0.8, z * 0.8, 35)) * (0.80 + 0.20 * smooth(-1.2, -0.1, z))
        return mul((0.94, 0.92, 0.86), k)
    m.sheet(xs, zs, at, "stone", uv=lambda x, z: (x / 3, z / 3), col=tone)
    x = -HALF
    i = 0
    while x < HALF - 0.01:   # the course the wall stands on
        w = min(spread(0.42, 0.72, i, 230), HALF - x)
        if HALF - x - w < 0.3:
            w = HALF - x
        end = x == -HALF or x + w > HALF - 0.01   # the border the next part meets: true, and a hair off it
        m.stone((x + w / 2, 0.05, -0.075), (w - (0.008 if end else 0.012), 0.36, 0.20), jitter=0.002 if end else 0.008, seed=240 + i,
                col=mul(DRESSED, 0.95), skip="+y")
        x, i = x + w, i + 1
    for i in range(9):
        w, h = spread(0.3, 0.55, i, 250), spread(0.18, 0.3, i, 251)
        px, pz = spread(-HALF + QUOIN + w / 2, HALF - QUOIN - w / 2, i, 252), -0.5 - 3.2 * (i + 0.5) / 9
        m.stone((px, -batter(pz) + 0.02, pz), (w, 0.20, h), "stone", 0.045, 0.015, 260 + i, col=tone(px, pz), skip="+y")
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("top", (0, 0, 0), "up")
    return m


def foundation_corner():
    m = Mesh("foundation_corner")
    z, i = 0.04, 0
    while z > -DEEP + 0.05:
        h = spread(0.30, 0.42, i, 270)
        a, b = (0.70, 0.46) if i % 2 == 0 else (0.46, 0.70)
        o = batter(z - h / 2) + 0.045
        m.stone((o - a / 2, b / 2 - o, z - h / 2), (a, b, h - 0.012), bevel=0.04, jitter=0.018, seed=280 + i,
                col=mul(DRESSED, 0.80 + 0.12 * smooth(-1.5, 0, z)))
        z, i = z - h, i + 1
    m.socket("top", (0, 0, 0), "up")
    return m


# ---- upper floors: timber ----

def iso(m, us, vs, f, P, mat, uv, col, depth):
    """The part of a grid where f > 0, its border cut along f = 0 and given `depth` of
    thickness: plaster broken off a wall."""
    for i in range(len(us) - 1):
        for j in range(len(vs) - 1):
            c = [(us[i], vs[j]), (us[i + 1], vs[j]), (us[i + 1], vs[j + 1]), (us[i], vs[j + 1])]
            v = [f(*p) for p in c]
            poly, cut = [], []
            for k in range(4):
                p, q, a, b = c[k], c[(k + 1) % 4], v[k], v[(k + 1) % 4]
                if a > 0:
                    poly.append(p)
                if (a > 0) != (b > 0):
                    t = a / (a - b)
                    e = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t)
                    poly.append(e)
                    cut.append((e, a > 0))
            if len(poly) >= 3:
                m.face([P(*p) for p in poly], mat, [uv(*p) for p in poly], [col(*p) for p in poly])
            if len(cut) == 2:
                (a, leaving), (b, _) = cut
                if not leaving:
                    a, b = b, a
                A, B = P(*a), P(*b)
                C, D = (B[0], B[1] + depth, B[2]), (A[0], A[1] + depth, A[2])
                m.face([A, D, C, B], mat, [uv(*a), uv(*a), uv(*b), uv(*b)], [mul(col(*p), 0.8) for p in (a, a, b, b)], smooth=False)


def frame(m, seed, studs=(0.0,), rail=1.35, braces=True):
    """The timbers every upper wall has: foot and top plates, a post at its left, studs.

    Post, studs, rail and braces are each over a centimetre thinner than the one before, in
    front and behind: where two cross, no two faces lie in one plane."""
    m.beam((-HALF, 0.05, 0.10), (HALF, 0.05, 0.10), 0.21, 0.20, up=(0, 0, 1), bend=(0.0, 0.0), col=OAK, seed=seed, ends=False)
    m.beam((-HALF, 0.05, 2.90), (HALF, 0.05, 2.90), 0.21, 0.20, up=(0, 0, 1), col=OAK, seed=seed + 1, ends=False)
    m.beam((POST, 0.061, 0.2), (POST, 0.061, 2.8), 0.20, 0.214, up=(0, -1, 0), bend=(0.02, 0), col=OAK, seed=seed + 2, ends=False)
    for i, x in enumerate(studs):
        m.beam((x + spread(-0.03, 0.03, seed, i), 0.061, 0.2), (x + spread(-0.03, 0.03, seed, i, 1), 0.061, 2.8), 0.17, 0.188,
               up=(0, -1, 0), bend=(spread(-0.05, 0.05, seed, i, 2), 0), col=OAK, seed=seed + 3 + i, ends=False)
    if rail:
        xs = [-HALF] + list(studs) + [HALF]
        for i, (a, b) in enumerate(zip(xs, xs[1:])):
            z = rail + spread(-0.05, 0.05, seed, i, 3)
            m.beam((a + 0.08, 0.061, z), (b - 0.08, 0.061, z + spread(-0.03, 0.03, seed, i, 4)), 0.16, 0.162, up=(0, -1, 0),
                   bend=(0.0, 0), col=OAK, seed=seed + 20 + i, ends=False)
    if braces:
        for s in (-1, 1):   # curved braces, from the foot by the posts up to the rail's middle
            m.beam((s * 1.36, 0.061, 0.24), (s * 0.32, 0.061, 1.30), 0.17, 0.136, up=(0, -1, 0), bend=(0.13 * s, 0), seg=6,
                   col=OAK, seed=seed + 30 + s, ends=False)


def under(x, z, seed):
    """Plaster's tone: shade under the top plate, rain and dirt, damp at the foot."""
    k = 1.0 - 0.22 * smooth(0.55, 0.0, 2.8 - z) - 0.10 * smooth(0.5, 0.0, z - 0.2)
    k *= 1.0 + 0.08 * fbm(x * 0.9 + seed, z * 0.55, seed + 70)
    s = max(0.0, fbm(x * 5.0 + seed, z * 0.35, seed + 71)) * smooth(0.2, 2.6, z)
    k *= 1.0 - 0.22 * s
    w = 0.04 * fbm(x * 0.6, z * 0.6, seed + 72)
    return (k * (1 + w), k, k * (1 - 1.4 * w - 0.05 * s))


def infill(m, seed, keep=None, broken=None, xs=None, zs=None):
    xs, zs = xs or steps(-HALF, HALF, 10), zs or steps(0.1, 2.9, 10)

    def P(x, z):
        e = smooth(0, 0.3, HALF - abs(x)) * smooth(0, 0.3, z - 0.1) * smooth(0, 0.3, 2.9 - z)
        return (x, 0.022 - 0.018 * e * fbm(x * 1.5, z * 1.5, seed + 80), z)
    uv = lambda x, z: (x / 3, z / 3)
    brick = lambda x, z: (x / TILE["brick"], z / TILE["brick"])
    col = lambda x, z: under(x, z, seed)
    if broken:
        iso(m, steps(-HALF, HALF, 42), steps(0.1, 2.9, 40), broken, P, "plaster", uv,
            lambda x, z: mul(under(x, z, seed), 0.86 + 0.14 * smooth(0.0, 0.35, broken(x, z))), 0.035)
        m.sheet(steps(0.12 - HALF, HALF - 0.12, 6), steps(0.1, 2.9, 6), lambda x, z: (x, 0.052, z), "brick", uv=brick,
                keep=lambda x, z: any(broken(x + a * 0.25, z + b * 0.24) < 0.05 for a in (-1, 0, 1) for b in (-1, 0, 1)),
                col=lambda x, z: mul((0.95, 0.88, 0.82), 0.9 + 0.2 * fbm(x, z, seed + 6)))
        for i in range(14):   # loose bricks, a little out of the face
            x, z = -1.45 + 0.225 * int(rnd(seed, i, 41) * 13) + 0.1, 0.14 + 0.0748 * 2 * int(rnd(seed, i, 42) * 18)
            if all(broken(x + a * 0.14, z + b * 0.07) < -0.03 for a in (-1, 1) for b in (-1, 1)):
                m.stone((x, 0.05, z), (0.205, 0.035 + 0.02 * rnd(seed, i, 43), 0.062), "brick", 0.008, 0.004, seed + i, skip="+y")
    else:
        m.sheet(xs, zs, P, "plaster", keep, uv=uv, col=col)
    m.sheet(steps(-HALF, HALF, 4) if not keep else xs, steps(0.0, CELL, 4) if not keep else [0.0, *zs, CELL], lambda x, z: (x, TIMBER_T, z),
            "plaster", keep, uv=uv, col=lambda x, z: mul(INSIDE, 0.8 + 0.2 * smooth(0, 0.6, CELL - z)), flip=True)


def wall(seed=11, name="wall_a"):
    m = Mesh(name)
    frame(m, seed)
    infill(m, seed)
    sides(m, CELL)
    return m


def wall_b():
    """The plaster has come off: the brick behind shows."""
    m = Mesh("wall_b")
    frame(m, 23, studs=(0.34,), rail=1.62, braces=False)

    def broken(x, z):
        d = math.hypot((x + 0.55) / 0.85, (z - 0.95) / 0.72) - 1.0
        e = math.hypot((x - 1.0) / 0.34, (z - 2.25) / 0.42) - 1.0
        # Whole plaster by the borders: a hole cut by a part's seam reads as a seam.
        return min(d, e * 0.8) * 0.7 + 0.34 * fbm(x * 2.6, z * 2.6, 55, 4) + 0.02 + smooth(0.3, 0.0, HALF - abs(x))
    infill(m, 23, broken=broken)
    sides(m, CELL)
    return m


def wall_c():
    """Close studs: no braces, the timbers stand near each other."""
    m = Mesh("wall_c")
    frame(m, 37, studs=(-0.92, -0.33, 0.30, 0.90), rail=None, braces=False)
    m.beam((-1.42, 0.048, 1.52), (1.45, 0.048, 1.46), 0.15, 0.12, up=(0, -1, 0), col=OAK, seed=39, ends=False)
    infill(m, 37)
    sides(m, CELL)
    return m


def shutter(m, hinge, w, h, deg, seed, s):
    """A board shutter swung open on its `hinge`; `s`: which side it opens to."""
    p = Place(hinge[0], hinge[1], hinge[2], deg)
    q = Mesh("shutter")
    n = 4
    for i in range(n):
        a, b = s * w * i / n, s * w * (i + 1) / n
        c = mul((0.62, 0.72, 0.66), spread(0.72, 1.0, seed, i))
        q.stone(((a + b) / 2, 0, h / 2), (abs(b - a) - 0.006, 0.026, h - 0.02 * rnd(seed, i, 2)), "planks", 0.004, 0.002, seed + i, col=c)
    for z in (0.17 * h, 0.83 * h):
        q.stone((s * w / 2, 0.025, z), (w * 0.94, 0.028, 0.09), "planks", 0.005, 0.002, seed + 9, col=(0.48, 0.55, 0.50))
        q.stone((s * w * 0.4, -0.022, z), (w * 0.8, 0.008, 0.035), "iron", 0.002, 0.0, seed, col=IRON)
    m.join(q, p)


def wall_window():
    m = Mesh("wall_window")
    x, z0, z1 = 0.52, 1.02, 2.20
    m.beam((-HALF, 0.05, 0.10), (HALF, 0.05, 0.10), 0.21, 0.20, col=OAK, seed=50, ends=False)
    m.beam((-HALF, 0.05, 2.90), (HALF, 0.05, 2.90), 0.21, 0.20, col=OAK, seed=51, ends=False)
    m.beam((POST, 0.06, 0.2), (POST, 0.06, 2.8), 0.20, 0.20, up=(0, -1, 0), bend=(0.02, 0), col=OAK, seed=52, ends=False)
    for s in (-1, 1):
        m.beam((s * (x + 0.09), 0.05, 0.2), (s * (x + 0.07), 0.05, 2.8), 0.17, 0.21, up=(0, -1, 0), bend=(0.015 * s, 0), col=OAK, seed=53 + s, ends=False)
        m.beam((s * 1.38, 0.07, 0.24), (s * (x + 0.20), 0.07, 1.34), 0.16, 0.15, up=(0, -1, 0), bend=(0.10 * s, 0), seg=6, col=OAK, seed=56 + s, ends=False)
        m.beam((s * 1.42, 0.065, 1.46), (s * (x + 0.16), 0.065, 1.42), 0.15, 0.15, up=(0, -1, 0), col=OAK, seed=59 + s, ends=False)
    m.beam((-x - 0.24, -0.02, z0 - 0.07), (x + 0.24, -0.02, z0 - 0.07), 0.32, 0.12, col=mul(OAK, 1.1), seed=62)
    m.beam((-x - 0.02, 0.03, z1 + 0.08), (x + 0.02, 0.03, z1 + 0.08), 0.22, 0.17, col=OAK, seed=63, ends=False)
    m.beam((0, 0.06, 0.2), (0, 0.06, z0 - 0.14), 0.16, 0.16, up=(0, -1, 0), col=OAK, seed=64, ends=False)
    xs = [-1.5, -1.25, -1.0, -0.8, -x, -0.17, 0.17, x, 0.8, 1.0, 1.25, 1.5]
    zs = [0.1, 0.4, 0.7, z0, 1.4, 1.8, z1, 2.5, 2.9]
    infill(m, 61, keep=hole(-x, x, z0, z1), xs=xs, zs=zs)
    panes(m, -x, x, z0, z1, 0.075)
    shutter(m, (-x - 0.03, -0.075, z0 + 0.01), 0.52, z1 - z0 - 0.02, 14, 70, -1)
    shutter(m, (x + 0.03, -0.075, z0 + 0.01), 0.52, z1 - z0 - 0.02, -27, 80, 1)
    sides(m, CELL)
    return m


def corner_timber():
    """A corner post and the brackets that carry the plate."""
    m = Mesh("corner_timber")
    m.beam((-0.07, 0.07, 0.0), (-0.07, 0.07, CELL), 0.27, 0.27, up=(0, -1, 0), col=mul(OAK, 1.04), seed=90, bevel=0.03, seg=6)
    # The block over the band below: wider than the post, so a post under it shares no plane.
    m.beam((-0.07, 0.07, -BAND - 0.06), (-0.07, 0.07, 0.02), 0.31, 0.31, up=(0, -1, 0), col=mul(OAK, 1.04), seed=89, bevel=0.035, seg=1, rough=0.0)
    m.beam((-0.80, 0.03, 2.82), (-0.16, 0.03, 2.16), 0.13, 0.13, up=(0, -1, 0), bend=(-0.07, 0), seg=5, col=OAK, seed=91, ends=False)
    m.beam((-0.03, 0.80, 2.82), (-0.03, 0.16, 2.16), 0.13, 0.13, up=(1, 0, 0), bend=(0.07, 0), seg=5, col=OAK, seed=92, ends=False)
    m.socket("top", (0, 0, CELL), "up")
    m.socket("bottom", (0, 0, 0), "down")
    return m


def beams():
    """The ends of a floor's beams under a storey that stands out, 0.3 m high: put its
    origin on the upper wall's plane, at the top of the lower one."""
    m = Mesh("beams")
    for i in range(5):
        x = -1.2 + 0.6 * i + spread(-0.03, 0.03, i, 120)
        m.beam((x, -0.10 - spread(0, 0.05, i, 121), 0.10), (x, 0.75, 0.10), 0.17, 0.19, col=OAK_PALE if i % 3 == 1 else OAK, seed=122 + i, seg=2, bevel=0.03)
    m.beam((-HALF, 0.02, 0.245), (HALF, 0.02, 0.245), 0.24, 0.11, col=mul(OAK, 1.05), seed=130, ends=False)
    dark = (0.42, 0.36, 0.30)
    m.sheet([-HALF, 0, HALF], [0.10, 0.75], lambda x, y: (x, y, 0.205), "planks", flip=True, col=lambda x, y: dark)
    m.face([(-HALF, 0.45, 0.0), (HALF, 0.45, 0.0), (HALF, 0.45, BAND), (-HALF, 0.45, BAND)], "plaster", col=(0.5, 0.46, 0.4))
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("top", (0, 0, BAND), "up")
    m.socket("bottom", (0, 0, 0), "down")
    return m


def band():
    """The timber between two storeys where the upper one does not stand out, 0.3 m high."""
    m = Mesh("band")
    m.beam((-HALF, 0.06, BAND / 2), (HALF, 0.06, BAND / 2), 0.26, BAND - 0.02, col=mul(OAK, 1.02), seed=131, seg=5, bevel=0.03, ends=False)
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("top", (0, 0, BAND), "up")
    m.socket("bottom", (0, 0, 0), "down")
    return m


def floor():
    """Boards on beams: a floor from above, a ceiling from below. Its top is z = 0."""
    m = Mesh("floor")
    n = 11
    for i in range(n):
        y = -HALF + CELL * (i + 0.5) / n
        cut = 0.3 if i in (0, n - 1) else spread(-0.9, 0.9, i, 140)
        for a, b, k in ((-HALF, cut, 0), (cut, HALF, 1)):
            c = mul((0.84, 0.74, 0.62), spread(0.74, 1.0, i, k, 141))
            lift = 0.0 if i in (0, n - 1) else spread(-0.004, 0.004, i, 142)   # the same at both borders
            m.stone(((a + b) / 2, y, -0.02 + lift), (b - a - 0.006, CELL / n - 0.008, 0.04), "planks", 0.006, 0.001,
                    143 + i * 2 + k, skip="-z", col=c)
    m.sheet([-HALF, 0, HALF], [-HALF, 0, HALF], lambda x, y: (x, y, -0.035), "planks", flip=True, col=lambda x, y: (0.52, 0.44, 0.35))
    for i in range(4):
        x = -1.125 + 0.75 * i
        m.beam((x, -HALF, -0.135), (x, HALF, -0.135), 0.16, 0.20, col=mul(OAK, 0.9), seed=160 + i, ends=False)
    for kind, p, d in (("left", (-HALF, 0, 0), 180), ("right", (HALF, 0, 0), 0), ("front", (0, -HALF, 0), 270), ("back", (0, HALF, 0), 90)):
        m.socket(kind, p, d)
    return m


def gable():
    """Two cells wide: the triangle under a roof's end, boarded at its top."""
    m = Mesh("gable")
    k = RISE / SPAN
    edge = lambda x: RISE - abs(x) * k
    collar = 1.75
    for s in (-1, 1):
        xs = steps(0, 3.0, 12)

        def P(x, t, s=s):
            z = min(collar, edge(x)) * t
            return (s * x, 0.022 - 0.014 * fbm(x * 1.5 * s, z * 1.5, 300) * smooth(0, 0.3, z), z)
        m.sheet(xs, steps(0, 1, 6), P, "plaster", uv=lambda x, t, s=s: (s * x / 3, min(collar, edge(x)) * t / 3),
                keep=lambda x, t: not (x < 0.5 and 0.42 < t * collar < 1.58) and min(collar, edge(x)) * t > 0.0,
                col=lambda x, t, s=s: mul(under(s * x, 0.3 + min(collar, edge(x)) * t, 301), 0.72 + 0.28 * smooth(0.0, 0.5, (edge(x) - min(collar, edge(x)) * t))), flip=s < 0)
        over = 0.05 + 0.014 * (s > 0)   # they cross at the apex
        m.beam((s * 2.95, over, 0.02), (s * 0.02, over, RISE - 0.10), 0.20, 0.17, up=(0, -1, 0), bend=(-0.03 * s, 0), seg=6, col=OAK, seed=310 + s, ends=False)
        m.beam((s * 1.55, 0.06, 0.12), (s * 1.02, 0.06, 1.70), 0.17, 0.16, up=(0, -1, 0), bend=(0.08 * s, 0), seg=5, col=OAK, seed=313 + s, ends=False)
        m.beam((s * 0.60, 0.05, 0.15), (s * 0.58, 0.05, 1.70), 0.17, 0.19, up=(0, -1, 0), col=OAK, seed=316 + s, ends=False)
    m.beam((-3.0, 0.05, 0.10), (3.0, 0.05, 0.10), 0.22, 0.22, bend=(0, 0.02), seg=6, col=OAK, seed=320, ends=False)
    m.beam((-1.5, 0.0, collar), (1.5, 0.0, collar), 0.22, 0.19, seg=5, bend=(0, 0.015), col=OAK, seed=321, ends=False)
    n = 13   # boards over the collar
    for i in range(n):
        x0, x1 = -1.5 + 3.0 * i / n, -1.5 + 3.0 * (i + 1) / n
        xm = (x0 + x1) / 2
        z = edge(max(abs(x0), abs(x1))) if x0 * x1 >= 0 else edge(0)
        h = edge(xm) - collar
        if h < 0.05:
            continue
        m.stone((xm, 0.035, collar + h / 2), (x1 - x0 - 0.008, 0.035, h), "planks", 0.005, 0.004, 330 + i, skip="+y",
                col=mul((0.66, 0.56, 0.47), spread(0.74, 1.0, i, 331)))
    m.sheet([-0.5, 0, 0.5], [0.42, 1.0, 1.58], lambda x, z: (x, 0.10, z), "glass", col=lambda x, z: (0.10, 0.10, 0.11))
    panes(m, -0.5, 0.5, 0.46, 1.56, 0.07, 4, 5, inside=False)
    m.beam((-0.78, 0.0, 0.40), (0.78, 0.0, 0.40), 0.30, 0.11, col=mul(OAK, 1.1), seed=340)
    m.face([(-2.95, TIMBER_T, 0), (2.95, TIMBER_T, 0), (0, TIMBER_T, RISE - 0.05)], "plaster", col=mul(INSIDE, 0.6), out=(0, 1, 0))
    m.socket("bottom", (0, 0, 0), "down")
    return m


# ---- roofs ----

PITCH = math.atan2(RISE, SPAN)
SLOPE = (SPAN + EAVE) / math.cos(PITCH)
COURSES = 16      # two repeats of the tile texture, eight rows each
TILE_W = 0.25     # and twelve tiles across 3 m


def on_roof(x, s, h, sags=1.0):
    """A point of a roof: x along it, s metres up the slope from the eave, h over its rafters.
    The middle of each 3 m sags."""
    c, n = math.cos(PITCH), math.sin(PITCH)
    sag = -0.055 * sags * (1.0 - min(1.0, (x / HALF) ** 2)) * smooth(0.3, SLOPE, s)
    return (x, -EAVE + s * c - h * n, -EAVE * RISE / SPAN + s * n + h * c + sag)


def tiled(m, x0, x1, seed, first=0, last=COURSES, loose=1.0, sags=1.0):
    """Courses of tiles, each tile a piece of its own: a lower edge with thickness, a little
    lifted, slipped or turned."""
    e = SLOPE / COURSES
    n = round((x1 - x0) / TILE_W)
    for i in range(first, last):
        for k in range(n):
            a, b = x0 + (x1 - x0) * k / n, x0 + (x1 - x0) * (k + 1) / n
            key = (seed, i, k)
            # A tile at a roof's end lies the same in every roof and verge: their borders meet.
            end = (k == 0 and x0 in (-HALF, 0.0)) or (k == n - 1 and x1 == HALF)
            lie = (7, i, 0) if end else key
            slip = spread(-0.014, 0.014, *lie, 1) * loose - (0.06 if not end and rnd(*key, 9) > 0.985 and loose else 0)
            lift, turn = spread(0.0, 0.014, *lie, 2) * loose, 0.0 if end else spread(-0.007, 0.007, *key, 3) * loose
            s0, s1 = e * i - 0.02 + slip, e * (i + 1) + 0.03
            low = 0.118 + lift
            t = spread(0.74, 1.06, *key, 4) * (1.0 + 0.16 * fbm(a * 0.6, i * 0.22, seed + 7))
            w = spread(-0.05, 0.05, *key, 5)
            moss = max(0.0, fbm(a * 0.9 + 9, i * 0.3, seed + 12)) * 0.55
            c = (CLAY[0] * t * (1 + w) * (1 - 0.42 * moss), CLAY[1] * t * (1 - 0.06 * moss), CLAY[2] * t * (1 - w) * (1 - 0.40 * moss))
            A, B = on_roof(a + 0.003, s0 + turn, low, sags), on_roof(b - 0.003, s0 - turn, low, sags)
            C, D = on_roof(b - 0.003, s1, 0.082, sags), on_roof(a + 0.003, s1, 0.082, sags)
            u0, u1, v0, v1 = a / 3.0, b / 3.0, i / 8.0 + 0.004, (i + 1) / 8.0
            m.face([A, B, C, D], "tiles", [(u0, v0), (u1, v0), (u1, v1), (u0, v1)], [c, c, mul(c, 0.80), mul(c, 0.80)], smooth=False)
            E, F = on_roof(a + 0.003, s0 + turn, low - 0.034, sags), on_roof(b - 0.003, s0 - turn, low - 0.034, sags)
            m.face([E, F, B, A], "tiles", [(u0, v0), (u1, v0), (u1, v0 + 0.012), (u0, v0 + 0.012)], mul(c, 0.62), smooth=False)


def roof(seed=1, name="roof_a"):
    """Half a roof, 3 m long, from its eave to the ridge; its origin is the wall's under it."""
    m = Mesh(name)
    tiled(m, -HALF, HALF, seed)
    under_ = lambda x, s: on_roof(x, s, 0.07)
    m.sheet([-HALF, -0.75, 0, 0.75, HALF], [0, SLOPE], under_, "planks", col=lambda x, s: (0.25, 0.2, 0.17))
    m.sheet([-HALF, -0.75, 0, 0.75, HALF], [0, 0.9, SLOPE], lambda x, s: on_roof(x, s, 0.045), "planks", flip=True,
            col=lambda x, s: (0.55, 0.46, 0.37))
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("eave", (0, 0, 0), "down")
    m.socket("ridge", (0, SPAN, RISE), "up")
    return m


def roof_edge():
    """What is seen of a roof from the street under it: the rafters' ends, a board, and the
    first tiles, which hang past it."""
    m = Mesh("roof_edge")
    for i in range(5):
        x = -1.2 + 0.6 * i
        a, b = on_roof(x, 0.03, -0.03), on_roof(x, 1.0, -0.03)
        m.beam(a, b, 0.11, 0.13, col=OAK, seed=350 + i, seg=1, bevel=0.02)
    a, b = on_roof(-HALF, 0.0, 0.03), on_roof(HALF, 0.0, 0.03)
    m.beam(a, b, 0.05, 0.15, col=mul(OAK, 1.1), seed=356, seg=4, bend=(0, -0.02), ends=False)
    n = 12
    for i in range(n + 1):   # a row under the first, showing between its tiles: a half at each end
        end = i in (0, n)
        x = -HALF + TILE_W * i + (TILE_W / 4 if i == 0 else -TILE_W / 4 if i == n else 0.0)
        j = 0 if end else i
        p = on_roof(x, -0.055 + spread(-0.01, 0.01, j, 360), 0.082)
        q = on_roof(x, 0.30, 0.082)
        c = mul(CLAY, spread(0.62, 0.95, i, 361))
        m.beam(p, q, (TILE_W / 2 if end else TILE_W) - 0.012, 0.028, mat="tiles", col=c, seg=1, bevel=0.006, rough=0.0, seed=362 + j,
               ends=not end)
    m.socket("eave", (0, 0, 0), "down")
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    return m


def verge(name, flip):
    """A roof's end past the gable, 0.25 m: two more tiles of each course, the board under
    them and the plates' ends. `a` goes on a roof's +x end, `b` on its -x end."""
    q = Mesh("end")
    tiled(q, 0.0, 0.25, 3, sags=0.0)
    for h, k, down in ((0.07, 0.25, False), (0.045, 0.5, True)):
        q.sheet([0.0, 0.25], [0, SLOPE], lambda x, s: on_roof(x, s, h, 0.0), "planks", flip=down, col=lambda x, s: (k, k * 0.84, k * 0.68))
    a, b = on_roof(0.245, -0.05, 0.0, 0.0), on_roof(0.245, SLOPE, 0.0, 0.0)
    q.beam(a, b, 0.045, 0.23, up=(0, -math.sin(PITCH), math.cos(PITCH)), seg=7, col=mul(OAK, 1.15), seed=370)
    for y, z, w, seed in ((0.12, 0.02, 0.16, 371), (1.62, 1.72, 0.15, 372)):
        q.beam((-0.02, y, z), (0.30, y, z), w, w, col=OAK, seed=seed, seg=1)
    m = Mesh(name)
    m.join(q, Place(mirror=flip))
    m.socket("right" if flip else "left", (0, 0, 0), 0 if flip else 180)
    return m


RIDGE_Z = 0.03


def roof_ridge():
    """Half-round tiles in mortar along 3 m of ridge. Its origin is on the rafters' meeting."""
    m = Mesh("roof_ridge")
    n = 8
    for i in range(n):
        x0, x1 = -HALF + CELL * i / n - 0.03, -HALF + CELL * (i + 1) / n + 0.02
        c = mul(CLAY, spread(0.72, 1.08, i, 380))
        r0, r1 = 0.180 + spread(0, 0.01, i, 381), 0.158
        for j in range(6):
            a0, a1 = math.pi * (j / 6) , math.pi * ((j + 1) / 6)
            pts = []
            for x, r, a in ((x0, r0, a0), (x1, r1, a0), (x1, r1, a1), (x0, r0, a1)):
                sag = -0.055 * (1.0 - min(1.0, (x / HALF) ** 2))
                pts.append((x, math.cos(a) * r, RIDGE_Z + math.sin(a) * r * 0.95 + sag))
            u = i * 0.25
            m.face(pts, "tiles", [(u, j / 24 + 0.02), (u + 0.12, j / 24 + 0.02), (u + 0.12, j / 24 + 0.06), (u, j / 24 + 0.06)], c,
                   out=(0, math.cos((a0 + a1) / 2), math.sin((a0 + a1) / 2)))
        sag = -0.055 * (1.0 - min(1.0, (x0 / HALF) ** 2))
        m.face([(x0, math.cos(math.pi * j / 6) * r0, RIDGE_Z + math.sin(math.pi * j / 6) * r0 * 0.95 + sag) for j in range(7)], "tiles",
               col=mul(c, 0.6), out=(-1, 0, 0))
        for s in (-1, 1):   # bedded in mortar, which runs on from tile to tile without lapping
            ends = (-HALF + CELL * i / n, -HALF + CELL * (i + 1) / n)
            sags = [-0.055 * (1.0 - min(1.0, (x / HALF) ** 2)) for x in ends]
            m.face([(ends[0], s * 0.150, RIDGE_Z + 0.01 + sags[0]), (ends[1], s * 0.150, RIDGE_Z + 0.01 + sags[1]), (ends[1], s * 0.172, RIDGE_Z - 0.12 + sags[1]), (ends[0], s * 0.172, RIDGE_Z - 0.12 + sags[0])],
                   "tiles", [(u, 0.02), (u + 0.12, 0.02), (u + 0.12, 0.05), (u, 0.05)], (0.62, 0.60, 0.56), out=(0, s, 0.2), smooth=False)
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    m.socket("bottom", (0, 0, 0), "down")
    return m


def ridge_end(name, flip):
    """The ridge's last tile, over the verge, and the mortar that closes it. `a` goes on the
    +x end, `b` on the -x end."""
    q = Mesh("end")
    c = mul(CLAY, 0.92)
    R = lambda r: [(math.cos(math.pi * j / 6) * r, RIDGE_Z + math.sin(math.pi * j / 6) * r * 0.95) for j in range(7)]
    a, b = R(0.158), R(0.185)
    for j in range(6):
        q.face([(-0.02, *a[j]), (0.30, *b[j]), (0.30, *b[j + 1]), (-0.02, *a[j + 1])], "tiles",
               [(0.0, j / 24 + 0.02), (0.11, j / 24 + 0.02), (0.11, j / 24 + 0.06), (0.0, j / 24 + 0.06)], c, out=(0, a[j][0] + a[j + 1][0], 1))
    q.face([(0.285, *p) for p in b], "dressed", col=mul(DRESSED, 0.7), out=(1, 0, 0))
    for s in (-1, 1):   # the ridge's mortar bed runs on, edge to edge at the socket
        q.face([(0.0, s * 0.150, RIDGE_Z + 0.01), (0.27, s * 0.150, RIDGE_Z + 0.01), (0.27, s * 0.172, RIDGE_Z - 0.12), (0.0, s * 0.172, RIDGE_Z - 0.12)],
               "tiles", [(0.0, 0.02), (0.11, 0.02), (0.11, 0.05), (0.0, 0.05)], (0.62, 0.60, 0.56), out=(0, s, 0.2), smooth=False)
    q.beam((0.245, 0, -0.34), (0.245, 0, 0.10), 0.16, 0.05, up=(1, 0, 0), col=mul(OAK, 1.15), seg=1, seed=399)
    m = Mesh(name)
    m.join(q, Place(mirror=flip))
    m.socket("right" if flip else "left", (0, 0, 0), 0 if flip else 180)
    return m


def chimney():
    """A brick stack; its origin is where it meets the roof's ridge."""
    m = Mesh("chimney")
    w = 0.36
    for k in range(4):
        p = Place(0, 0, 0, 90 * k)
        q = Mesh("side")
        q.sheet(steps(-w, w, 3), steps(-1.4, 1.5, 8), lambda x, z: (x, -w, z), "brick", uv=lambda x, z, k=k: (x / TILE["brick"] + k * 0.48, z / TILE["brick"]),
                col=lambda x, z: mul((0.86, 0.80, 0.76), (1.0 - 0.45 * smooth(0.6, 1.5, z)) * (0.9 + 0.1 * noise2(x * 4, z * 4, k))))
        m.join(q, p)
    for z, o, h in ((1.02, 0.03, 0.10), (1.50, 0.06, 0.16)):
        m.stone((0, 0, z), (2 * (w + o), 2 * (w + o), h), "brick" if h < 0.15 else "dressed", 0.02, 0.01, 390, col=(0.62, 0.57, 0.52))
    m.lathe([(0.15, 1.55), (0.13, 1.95), (0.15, 1.97), (0.10, 1.97), (0.10, 1.6)], 9, "tiles", col=(0.66, 0.56, 0.52), center=(0.02, 0.01, 0))
    return m


# ---- the street ----

STEP_N, STEP_H, STEP_D = 8, 1.5 / 8, 0.30


def stair():
    """1.5 m up in eight worn steps towards +y. Its origin is the middle of the first step's foot."""
    m = Mesh("stair")
    for i in range(STEP_N):
        y, z = i * STEP_D, i * STEP_H
        cut = spread(-0.35, 0.35, i, 400)
        for a, b, k in ((-0.75, cut, 0), (cut, 0.75, 1)):
            m.stone(((a + b) / 2, y + 0.22, z + STEP_H / 2 - 0.01), (b - a - 0.008, 0.46, STEP_H + 0.02), bevel=0.025, jitter=0.009,
                    seed=401 + i * 2 + k, col=mul(DRESSED, 0.94), skip="+y-z")
    run, top = STEP_N * STEP_D, STEP_N * STEP_H
    for s in (-1, 1):
        q = Mesh("cheek")

        def at(u, v, s=s):
            z = -0.9 + v * (0.9 + max(0.0, (u / run) * top))
            return (s * (0.772 + 0.008 * fbm(u * 2, z * 2, 410)), u, z)
        q.sheet(steps(0, run + 0.1, 8), steps(0, 1, 6), at, "stone", uv=lambda u, v: (u / 3, at(u, v)[2] / 3), col=lambda u, v: mul(RUBBLE, 0.7 + 0.3 * v), flip=s < 0)
        m.join(q)
    return m


def kerb():
    """1.5 m of kerb: three or four stones, no two alike. The street is at -y, its top at z = 0.12."""
    m = Mesh("kerb")
    x, i = -0.75, 0
    for w in (0.46, 0.38, 0.66):
        end = i != 1   # the two stones at the borders lie true: the next length meets them
        y, z = (0.11, 0.0) if end else (0.11 + spread(-0.012, 0.012, i, 420), spread(-0.01, 0.01, i, 421))
        m.stone((x + w / 2, y, z), (w - (0.008 if end else 0.014), 0.24, 0.26), bevel=0.035, jitter=0.002 if end else 0.012, seed=422 + i,
                col=mul(DRESSED, 0.84), skip="-z", deg=0.0 if end else spread(-1.5, 1.5, i, 423))
        x, i = x + w, i + 1
    m.socket("left", (-0.75, 0, 0), 180)
    m.socket("right", (0.75, 0, 0), 0)
    return m


def capstones(m, x0, x1, y, z, deep, seed, h=0.13, col=DRESSED):
    x, i = x0, 0
    while x < x1 - 0.01:
        w = min(spread(0.34, 0.62, seed, i), x1 - x)
        if x1 - x - w < 0.25:
            w = x1 - x
        end = i == 0 or x + w > x1 - 0.01   # the border the next length meets: true, and a hair off it
        out, more = (0.0, 0.0) if end else (spread(-0.015, 0.015, seed, i, 1), spread(-0.03, 0.03, seed, i, 2))
        m.stone((x + w / 2, y + out, z + h / 2), (w - (0.008 if end else 0.012), deep + more, h), bevel=0.035,
                jitter=0.002 if end else 0.014, seed=seed * 7 + i, col=mul(col, spread(0.86, 1.0, seed, i, 3)),
                tilt=0.0 if end else spread(-1.2, 1.2, seed, i, 4))
        x, i = x + w, i + 1


def garden_wall():
    """3 m of low wall, 1.15 m high, rough on both sides, capped; its middle is at y = 0."""
    m = Mesh("garden_wall")
    top, t = 1.05, 0.19
    for s in (-1, 1):
        q = Mesh("face")
        rubble(q, 430 + s, top=top, inside=False, xs=steps(-HALF, HALF, 10), zs=steps(-0.8, top, 7), stones=6, foot=-0.8, end=PIER)
        m.join(q, Place(0, s * t, 0, 0 if s < 0 else 180))
    capstones(m, -HALF, HALF, 0, top - 0.01, 0.50, 433)
    m.socket("left", (-HALF, 0, 0), 180)
    m.socket("right", (HALF, 0, 0), 0)
    return m


def garden_corner():
    """A pier of cut stones with a cap: a garden wall's corner or its end."""
    m = Mesh("garden_corner")
    z, i = -0.8, 0
    while z < 1.25:
        h = spread(0.24, 0.33, i, 440)
        a, b = (0.58, 0.50) if i % 2 else (0.50, 0.58)
        m.stone((0, 0, z + h / 2), (a, b, h - 0.012), jitter=0.014, seed=441 + i, col=mul(DRESSED, 0.92), deg=spread(-2, 2, i, 442))
        z, i = z + h, i + 1
    m.stone((0, 0, z + 0.06), (0.70, 0.70, 0.14), jitter=0.014, seed=455, col=DRESSED)
    m.stone((0, 0, z + 0.22), (0.44, 0.44, 0.20), bevel=0.10, jitter=0.014, seed=456, col=mul(DRESSED, 0.95))
    return m


HOLD = 2.6   # how high a retaining wall holds the earth


def lean(z):
    return 0.10 * (HOLD - z) / HOLD * 2.0


def retaining_segment(seed=460, name="retaining_a"):
    """1.5 m of a wall that holds the earth behind it: 2.6 m high, 1.2 m more in the ground,
    leaning back. Its foot is z = 0, its face y = 0 at the top."""
    m = Mesh(name)
    xs, zs = steps(-0.75, 0.75, 7), steps(-1.2, HOLD, 15)

    def at(x, z):
        e = smooth(0, 0.25, 0.75 - abs(x))
        return (x, -lean(z) - 0.06 * e * (0.3 + fbm(x * 1.8 + seed, z * 1.8, seed)), z)

    def tone(x, z):
        k = (0.94 + 0.16 * fbm(x * 0.8 + seed, z * 0.8, seed + 1)) * (0.68 + 0.32 * smooth(-0.1, 0.7, z))
        g = max(0.0, fbm(x * 1.1 + seed, z * 1.1, seed + 2)) * 0.25 + 0.25 * smooth(0.5, 0.0, z)
        return (0.96 * k * (1 - 0.5 * g), 0.94 * k, 0.86 * k * (1 - 0.6 * g))
    u0 = (seed % 7) * 0.5
    m.sheet(xs, zs, at, "stone", uv=lambda x, z: (x / 3 + u0, z / 3), col=tone)
    for i in range(6):
        w, h = spread(0.26, 0.5, seed, i, 1), spread(0.16, 0.28, seed, i, 2)
        x, z = spread(-0.75 + PIER + w / 2, 0.75 - PIER - w / 2, seed, i, 3), 0.15 + 2.2 * (i + rnd(seed, i, 4)) / 6
        m.stone((x, -lean(z) + 0.02, z), (w, 0.15, h), "stone", 0.045, 0.014, seed + i, col=tone(x, z), skip="+y")
    m.face([(-0.75, 0.45, HOLD), (0.75, 0.45, HOLD), (0.75, 0, HOLD), (-0.75, 0, HOLD)], "stone", out=(0, 0, 1))
    m.face([(-0.75, 0.45, HOLD - 0.9), (0.75, 0.45, HOLD - 0.9), (0.75, 0.45, HOLD), (-0.75, 0.45, HOLD)], "stone", out=(0, 1, 0))
    for s in (-1, 1):   # what a step in the run shows of its neighbour's side
        m.face([(s * 0.75, -lean(HOLD - 0.9), HOLD - 0.9), (s * 0.75, 0.45, HOLD - 0.9), (s * 0.75, 0.45, HOLD), (s * 0.75, 0, HOLD)], "stone", out=(s, 0, 0), col=(0.8, 0.78, 0.7))
    m.socket("left", (-0.75, 0, 0), 180)
    m.socket("right", (0.75, 0, 0), 0)
    m.socket("top", (0, 0, HOLD), "up")
    return m


def retaining_cap():
    """1.5 m of flat stones over a retaining wall; its origin is the wall's top."""
    m = Mesh("retaining_cap")
    capstones(m, -0.75, 0.75, 0.20, -0.01, 0.60, 480, h=0.14)
    m.socket("left", (-0.75, 0, 0), 180)
    m.socket("right", (0.75, 0, 0), 0)
    m.socket("bottom", (0, 0, 0), "down")
    return m


def retaining_end():
    """The pier a retaining wall ends in; its origin is the end of the wall's foot."""
    m = Mesh("retaining_end")
    z, i = -1.2, 0
    while z < HOLD + 0.2:
        h = spread(0.28, 0.40, i, 490)
        a, b = (0.74, 0.62) if i % 2 else (0.62, 0.74)
        o = lean(max(0, min(z, HOLD)))
        m.stone((0, 0.18 - o * 0.7, z + h / 2), (a, b, h - 0.012), bevel=0.04, jitter=0.016, seed=491 + i, col=mul(DRESSED, 0.80 + 0.12 * smooth(0, 1.5, z)))
        z, i = z + h, i + 1
    m.stone((0, 0.16, z + 0.07), (0.86, 0.86, 0.16), jitter=0.016, seed=510, col=DRESSED)
    return m


# ---- dressing ----

def barrel():
    m = Mesh("barrel")
    H, r0, r1, n = 0.92, 0.27, 0.345, 16
    prof = [(r0 + (r1 - r0) * math.sin(math.pi * t) ** 0.8, H * t) for t in steps(0, 1, 6)]
    for i in range(n):   # staves
        a0, a1 = 2 * math.pi * (i + 0.03) / n, 2 * math.pi * (i + 0.97) / n
        c = mul((0.86, 0.70, 0.52), spread(0.74, 1.04, i, 520))
        for j, ((ra, za), (rb, zb)) in enumerate(zip(prof, prof[1:])):
            pts = [(ra * math.cos(a0), ra * math.sin(a0), za), (ra * math.cos(a1), ra * math.sin(a1), za),
                   (rb * math.cos(a1), rb * math.sin(a1), zb), (rb * math.cos(a0), rb * math.sin(a0), zb)]
            u, v = (za / 2.4, zb / 2.4), (i / 12, i / 12 + 0.05)
            m.face(pts, "planks", [(u[0], v[0]), (u[0], v[1]), (u[1], v[1]), (u[1], v[0])], c)
    core = [(r * 0.985, z) for r, z in prof]
    m.lathe(core, n, "iron", col=(0.10, 0.08, 0.07))
    for t in (0.07, 0.24, 0.76, 0.93):
        r = r0 + (r1 - r0) * math.sin(math.pi * t) ** 0.8
        z = H * t
        m.lathe([(r + 0.002, z - 0.028), (r + 0.011, z - 0.024), (r + 0.011, z + 0.024), (r + 0.002, z + 0.028)], n, "iron", col=mul(IRON, 1.4))
    k = 7
    for i in range(k):   # the head, sunk a little
        y0, y1 = -r0 * 0.96 + 2 * r0 * 0.96 * i / k, -r0 * 0.96 + 2 * r0 * 0.96 * (i + 1) / k - 0.004
        w = lambda y: math.sqrt(max(0.0, (r0 * 0.96) ** 2 - y * y))
        m.face([(-w(y0), y0, H - 0.035), (w(y0), y0, H - 0.035), (w(y1), y1, H - 0.035), (-w(y1), y1, H - 0.035)], "planks",
               col=mul((0.84, 0.70, 0.54), spread(0.7, 1.0, i, 530)), out=(0, 0, 1)) if w(y0) + w(y1) > 0.02 else None
    return m


def plank():
    m = Mesh("plank")
    m.beam((-1.1, 0, 0.02), (1.1, 0, 0.02), 0.21, 0.04, mat="planks", col=(0.86, 0.76, 0.64), bend=(0.0, 0.012), seg=5, bevel=0.006, seed=540)
    return m


def wheel(m, c, r, seed, n=12):
    rim = []
    for i in range(n):
        a = 2 * math.pi * i / n
        rim.append((c[0], c[1] + r * math.cos(a), c[2] + r * math.sin(a)))
    for i in range(n):
        m.beam(rim[i], rim[(i + 1) % n], 0.065, 0.085, up=(1, 0, 0), col=mul(OAK_PALE, 0.86), seg=1, bevel=0.01, rough=0.002, seed=seed + i, ends=False)
    R = r + 0.036
    for i in range(n * 2):
        a, b = math.pi * i / n, math.pi * (i + 1) / n
        pts = [(c[0] + s * 0.03, c[1] + R * math.cos(t), c[2] + R * math.sin(t)) for s, t in ((-1, a), (1, a), (1, b), (-1, b))]
        m.face(pts, "iron", col=mul(IRON, 1.5), out=(0, math.cos((a + b) / 2), math.sin((a + b) / 2)))
    for i in range(8):
        a = 2 * math.pi * (i + 0.5) / 8
        m.beam(c, (c[0], c[1] + r * 0.97 * math.cos(a), c[2] + r * 0.97 * math.sin(a)), 0.05, 0.045, up=(1, 0, 0), col=mul(OAK_PALE, 0.9), seg=1,
               bevel=0.01, rough=0.002, seed=seed + 20 + i, ends=False)
    m.beam((c[0] - 0.11, c[1], c[2]), (c[0] + 0.11, c[1], c[2]), 0.16, 0.16, col=OAK, seg=1, bevel=0.045, rough=0.0, seed=seed + 40)


def cart():
    """A two-wheeled hand cart, resting on its shafts; it points along -y."""
    m = Mesh("cart")
    q = Mesh("body")
    for i in range(7):
        x = -0.45 + 0.15 * i
        q.beam((x, -0.95, 0.60), (x, 0.95, 0.60), 0.142, 0.035, mat="planks", col=mul((0.84, 0.74, 0.60), spread(0.74, 1.0, i, 560)), seg=2, bevel=0.005, rough=0.003, seed=560 + i)
    for s in (-1, 1):
        q.beam((s * 0.50, -1.95, 0.52), (s * 0.48, 1.0, 0.54), 0.08, 0.09, col=OAK_PALE, seg=5, bend=(0.03 * s, 0.02), seed=570 + s)
        for j, z in enumerate((0.70, 0.86)):
            q.beam((s * 0.545, -0.92, z), (s * 0.55, 0.92, z), 0.03, 0.135, mat="planks", col=mul((0.82, 0.70, 0.56), spread(0.8, 1, j, s + 2)), seg=2, bevel=0.005, rough=0.004, seed=573 + j)
        for y in (-0.85, 0.0, 0.85):
            q.beam((s * 0.515, y, 0.52), (s * 0.525, y, 0.98), 0.05, 0.05, up=(0, 1, 0), col=OAK, seg=1, seed=576)
    for j, z in enumerate((0.70, 0.86)):
        q.beam((-0.53, 0.94, z), (0.53, 0.94, z), 0.03, 0.135, mat="planks", col=(0.72, 0.62, 0.5), seg=1, bevel=0.005, rough=0.003, seed=580 + j)
    q.beam((-0.74, 0.12, 0.50), (0.74, 0.12, 0.50), 0.09, 0.09, col=OAK, seg=1, seed=583)
    for s in (-1, 1):
        wheel(q, (s * 0.69, 0.12, 0.50), 0.46, 590 + 50 * s)
    a = math.radians(-9)
    def tip(p):
        y, z = p[1] - 0.12, p[2] - 0.5
        return (p[0], 0.12 + y * math.cos(a) - z * math.sin(a), 0.5 + y * math.sin(a) * -1 + z * math.cos(a))
    for pts, mat, uv, cols, s in q.faces:
        m.faces.append(([tip(p) for p in pts], mat, uv, cols, s))
    return m


def table():
    m = Mesh("table")
    for i in range(4):
        y = -0.33 + 0.22 * i
        m.beam((-0.95, y, 0.76), (0.95, y, 0.76), 0.212, 0.05, mat="planks", col=mul((0.90, 0.76, 0.58), spread(0.8, 1, i, 620)), seg=3, bevel=0.008, rough=0.003, seed=620 + i)
    for s in (-1, 1):
        for t in (-1, 1):
            m.beam((s * 0.80, t * 0.34, 0.0), (s * 0.72, t * 0.26, 0.74), 0.09, 0.09, up=(0, 1, 0), col=OAK, seg=1, seed=630 + s + 2 * t)
        m.beam((s * 0.75, -0.34, 0.68), (s * 0.75, 0.34, 0.68), 0.06, 0.09, col=OAK, seg=1, seed=640 + s)
    m.beam((-0.76, 0, 0.18), (0.76, 0, 0.18), 0.06, 0.08, col=OAK, seg=2, seed=643)
    return m


def stool():
    m = Mesh("stool")
    m.beam((-0.55, 0, 0.44), (0.55, 0, 0.44), 0.26, 0.05, mat="planks", col=(0.84, 0.70, 0.54), seg=2, bevel=0.01, seed=650)
    for s in (-1, 1):
        for t in (-1, 1):
            m.beam((s * 0.48, t * 0.13, 0.0), (s * 0.40, t * 0.07, 0.42), 0.05, 0.05, up=(0, 1, 0), col=OAK, seg=1, seed=651 + s + 2 * t)
    return m


def lantern():
    """An iron lantern on a bracket; it hangs 0.35 m out of the wall behind it (y = 0)."""
    m = Mesh("lantern")
    m.beam((0, 0.02, 0.28), (0, -0.40, 0.34), 0.03, 0.03, mat="iron", col=IRON, seg=3, bend=(0, 0.04), bevel=0.005, rough=0)
    m.beam((0, 0.0, 0.02), (0, -0.26, 0.355), 0.02, 0.02, up=(1, 0, 0), mat="iron", col=IRON, seg=3, bend=(0.03, 0), bevel=0.004, rough=0)
    m.stone((0, -0.012, 0.17), (0.085, 0.055, 0.44), "iron", 0.008, 0.0, 2, col=IRON)   # the plate both bars stand in
    m.beam((0, -0.35, 0.37), (0, -0.35, 0.235), 0.012, 0.012, up=(1, 0, 0), mat="iron", col=IRON, seg=1, bevel=0.002, rough=0)
    c = (0, -0.35, 0)
    for k in range(4):
        x, y = (0.075, 0.075, -0.075, -0.075)[k], (0.075, -0.075, -0.075, 0.075)[k]
        m.beam((x, c[1] + y, -0.16), (x * 1.15, c[1] + y * 1.15, 0.12), 0.014, 0.014, up=(1, 0, 0), mat="iron", col=IRON, seg=1, bevel=0.002, rough=0, ends=False)
    m.stone((0, c[1], -0.17), (0.19, 0.19, 0.025), "iron", 0.006, 0, 1, col=IRON)
    for k in range(4):
        a, b = math.pi / 4 + k * math.pi / 2, math.pi / 4 + (k + 1) * math.pi / 2
        m.face([(0.15 * math.cos(a), c[1] + 0.15 * math.sin(a), 0.12), (0.15 * math.cos(b), c[1] + 0.15 * math.sin(b), 0.12), (0, c[1], 0.25)], "iron", col=mul(IRON, 1.3), smooth=False)
    m.mark("flame", (0, c[1], -0.04), 0)
    return m


def lantern_glow():
    """The lantern's lit glass: a draw of its own, so its material can shine."""
    m = Mesh("lantern_glow")
    for k in range(4):
        a, b = math.pi / 4 + k * math.pi / 2, math.pi / 4 + (k + 1) * math.pi / 2
        r0, r1 = 0.098, 0.113
        m.face([(r0 * math.cos(a), -0.35 + r0 * math.sin(a), -0.155), (r0 * math.cos(b), -0.35 + r0 * math.sin(b), -0.155),
                (r1 * math.cos(b), -0.35 + r1 * math.sin(b), 0.118), (r1 * math.cos(a), -0.35 + r1 * math.sin(a), 0.118)], "glass", col=(1.0, 0.86, 0.60), smooth=False)
    return m


# The leaf sheet has four pictures: ivy and a tree's leaves above, two tufts of grass below.
IVY, BOUGH, TUFT_A, TUFT_B = (0.0, 0.5), (0.5, 0.5), (0.0, 0.0), (0.5, 0.0)


def card(m, place, pts, picture, c, foot=0.64):
    u, v = picture
    uv = [(u + 0.01, v + 0.01), (u + 0.49, v + 0.01), (u + 0.49, v + 0.49), (u + 0.01, v + 0.49)]
    low = (c * foot, c * foot * 1.04, c * foot * 0.96)
    m.face([place(p) for p in pts], "leaf", uv, [low, low, (c, c, c * 0.94), (c, c, c * 0.94)])


def ivy_card():
    """Ivy on a wall at y = 0: 2.4 m high, leaves over leaves."""
    m = Mesh("ivy_card")
    m.leaves = (0.0, 1.2, 0.9)
    n, h = 11, 2.4
    for i in range(n):
        x, z = spread(-0.55, 0.55, 700, i, 1), h * (i + 0.5) / n
        k = 1.0 - 0.5 * abs(z / h - 0.35)
        w = 1.1 * k
        p = Place(x * k, -0.03 - 0.07 * rnd(700, i, 3), z - w / 2, spread(-12, 12, 700, i, 2))
        pts = [(-w / 2, 0, 0), (w / 2, -0.04, 0), (w / 2, -0.10 * rnd(700, i, 4), w), (-w / 2, -0.10 * rnd(700, i, 5), w)]
        card(m, p, pts, IVY, spread(0.72, 1.0, 700, i, 6), 0.72)
    return m


def grass_card():
    """A tuft for a wall's foot: four cards crossed."""
    m = Mesh("grass_card")
    m.leaves = (0.0, 0.0, -0.5)
    w, h = 0.66, 0.44
    for i in range(4):
        k = spread(0.75, 1.1, 720, i, 3)
        p = Place(spread(-0.14, 0.14, 720, i, 4), spread(-0.08, 0.08, 720, i, 5), -0.03, 45.0 * i + spread(-14, 14, 720, i, 2))
        card(m, p, [(-w / 2, 0, 0), (w / 2, 0, 0), (w / 2, -0.08, h * k), (-w / 2, -0.08, h * k)], (TUFT_A, TUFT_B)[i % 2], spread(0.74, 1.0, 720, i, 6))
    return m


def tree():
    """An old apple tree: a leaning trunk, limbs, and boughs of leaves as cards."""
    m = Mesh("tree")
    m.leaves = (0.16, 0.05, 2.3)
    bark = (0.62, 0.54, 0.46)
    m.beam((0, 0, -0.3), (0.16, 0.05, 1.7), 0.34, 0.32, up=(0, -1, 0), bend=(0.10, 0.03), seg=5, bevel=0.10, seed=800, col=bark, taper=0.72, rough=0.02, ends=False)
    tips = []
    for i in range(7):
        a = 2 * math.pi * i / 7 + spread(-0.3, 0.3, 801, i)
        r, z = spread(0.9, 1.6, 801, i, 1), spread(2.7, 4.2, 801, i, 2)
        tip = (0.16 + r * math.cos(a), 0.05 + r * math.sin(a), z)
        m.beam((0.15, 0.05, 1.55), tip, 0.17, 0.16, up=(0, -1, 0) if abs(math.sin(a)) < 0.7 else (1, 0, 0), bend=(0.12, -0.14), seg=3, bevel=0.05, seed=802 + i, col=bark, taper=0.3, rough=0.012, ends=False)
        tips.append(tip)
    tips += [(0.2, 0.0, 4.5), (-0.3, 0.5, 3.9), (0.7, -0.4, 4.0)]
    for i, t in enumerate(tips):
        for j in range(6):
            c = add(t, tuple(spread(-0.62, 0.62, 820, i, j, k) * (1, 1, 0.75)[k] for k in range(3)))
            w = spread(0.95, 1.45, 820, i, j, 4)
            tilt = spread(-0.5, 0.5, 820, i, j, 5) * w
            p = Place(c[0], c[1], c[2] - w / 2, spread(0, 360, 820, i, j, 6))
            k = (0.62 + 0.38 * smooth(2.4, 4.6, c[2])) * spread(0.84, 1.0, 820, i, j, 7)
            card(m, p, [(-w / 2, -tilt / 2, 0), (w / 2, -tilt / 2, 0), (w / 2, tilt / 2, w), (-w / 2, tilt / 2, w)], BOUGH, k, 0.82)
    return m


def bush():
    """A round bush for a garden's edge: leaves only."""
    m = Mesh("bush")
    m.leaves = (0.0, 0.0, -0.4)
    for i in range(16):
        a, r = 2 * math.pi * rnd(840, i, 1), 0.5 * math.sqrt(rnd(840, i, 2))
        w = spread(0.6, 0.95, 840, i, 3)
        z = spread(0.0, 0.55, 840, i, 4) * (1 - r)
        k = 0.66 + 0.34 * z / 0.55
        card(m, Place(r * math.cos(a), r * math.sin(a), z - 0.08, spread(0, 360, 840, i, 5)),
             [(-w / 2, 0, 0), (w / 2, 0, 0), (w / 2, -0.16, w * 0.9), (-w / 2, -0.16, w * 0.9)], (IVY, BOUGH)[i % 2], k, 0.66)
    return m


def hearth():
    """A stone fireplace against a wall at y = 0, its breast up to the ceiling; it stands out 0.7 m (-y)."""
    m = Mesh("hearth")
    soot = (0.14, 0.12, 0.11)
    for s in (-1, 1):
        z, i = 0.0, 0
        while z < 1.18:
            h = spread(0.24, 0.34, i, s + 2, 850)
            h = h if 1.25 - z - h > 0.12 else 1.25 - z
            m.stone((s * 0.80, -0.36, z + h / 2), ((0.36, 0.30)[i % 2], 0.72, h - 0.01), jitter=0.01, seed=851 + 2 * i + (s > 0), col=mul(DRESSED, 0.80), skip="+y")
            z, i = z + h, i + 1
    m.beam((-1.06, -0.44, 1.37), (1.06, -0.44, 1.37), 0.66, 0.24, col=OAK, seed=870, seg=4, bevel=0.03)
    m.sheet([-0.95, 0, 0.95], [1.49, 2.2, 3.05], lambda x, z: (x, -0.62 + 0.10 * (z - 1.49), z), "plaster", col=lambda x, z: mul(INSIDE, 0.95 - 0.2 * smooth(0.4, 0.0, z - 1.49)))
    for s in (-1, 1):
        m.face([(s * 0.95, 0, 1.49), (s * 0.95, -0.62, 1.49), (s * 0.95, -0.46, 3.05), (s * 0.95, 0, 3.05)], "plaster", col=mul(INSIDE, 0.8), out=(s, 0, 0))
    m.sheet([-0.64, 0, 0.64], [0, 0.6, 1.25], lambda x, z: (x, -0.06, z), "brick", col=lambda x, z: mul((0.34, 0.28, 0.25), 1.0 - 0.5 * z / 1.25))
    m.stone((0, -0.45, 0.02), (1.30, 0.9, 0.10), jitter=0.008, seed=871, col=mul(DRESSED, 0.55), skip="-z")
    for i, (x, y, d) in enumerate(((-0.12, -0.30, 14), (0.10, -0.36, -20), (0.0, -0.28, 76))):
        a = math.radians(d)
        q = (0.27 * math.cos(a), 0.27 * math.sin(a))
        m.beam((x - q[0], y - q[1], 0.12 + 0.07 * (i == 2)), (x + q[0], y + q[1], 0.13 + 0.09 * (i == 2)), 0.10, 0.10, col=mul(soot, 1.6), seg=2, bevel=0.03, seed=880 + i)
    m.mark("flame", (0, -0.34, 0.30), 0)
    return m


def embers():
    """What glows in the hearth: a draw of its own."""
    m = Mesh("embers")
    for i in range(9):
        m.stone((spread(-0.24, 0.24, i, 890), -0.32 + spread(-0.12, 0.12, i, 891), 0.085), (0.11, 0.10, 0.05), "iron", 0.015, 0.012, 892 + i, skip="-z",
                col=(1.0, spread(0.35, 0.62, i, 893), spread(0.06, 0.2, i, 894)), deg=spread(0, 90, i, 895))
    return m


# The kit: a part's name, what it is, and how it is made.
PARTS = {
    "foundation": foundation, "foundation_corner": foundation_corner,
    "wall_stone_a": wall_stone, "wall_stone_b": lambda: wall_stone(6, "wall_stone_b"), "wall_stone_window": wall_stone_window, "wall_door": wall_door,
    "door_leaf": door_leaf, "door_leaf_in": door_leaf_in, "door_dark": door_dark, "room_walls": room_walls, "corner_stone": corner_stone,
    "wall_a": wall, "wall_b": wall_b, "wall_c": wall_c, "wall_window": wall_window, "corner_timber": corner_timber,
    "beams": beams, "band": band, "floor": floor, "gable": gable,
    "roof_a": roof, "roof_b": lambda: roof(2, "roof_b"), "roof_edge": roof_edge, "roof_verge_a": lambda: verge("roof_verge_a", False), "roof_verge_b": lambda: verge("roof_verge_b", True), "roof_ridge": roof_ridge, "ridge_end_a": lambda: ridge_end("ridge_end_a", False), "ridge_end_b": lambda: ridge_end("ridge_end_b", True), "chimney": chimney,
    "stair": stair, "kerb": kerb, "garden_wall": garden_wall, "garden_corner": garden_corner,
    "retaining_a": retaining_segment, "retaining_b": lambda: retaining_segment(473, "retaining_b"), "retaining_cap": retaining_cap, "retaining_end": retaining_end,
    "barrel": barrel, "plank": plank, "cart": cart, "table": table, "stool": stool, "lantern": lantern, "lantern_glow": lantern_glow,
    "hearth": hearth, "embers": embers, "ivy_card": ivy_card, "grass_card": grass_card, "tree": tree, "bush": bush,
}
