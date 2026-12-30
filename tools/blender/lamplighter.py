# The lamplighter: three models of one character, built from nothing.
#
#   blender --background --factory-startup --python tools/blender/lamplighter.py [-- pc 3ds n64]
#
# Writes assets/shared/models/lamplighter/lamplighter{,_3ds,_n64}.glb after the
# drawing in art/lamplighter/ (sheet.png, sheet.json; the sections of
# lamplighter_sheet.py). One skeleton table, one clip table; each console model
# keeps a subset of the joints and the clips are re-expressed on it.
#
# Space: meters, Z up, the character looks at -Y, its left hand is at +X. Every
# bone is built with an identity rest rotation, so a pose is a rotation in the
# character's own axes and `S R S` (S = mirror in X) is the other side's.
import bpy, json, math, os, sys
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
OUT = os.path.join(ROOT, "assets", "shared", "models", "lamplighter")
FPS = 20

SKIN, SKIN_D, LIP = (222, 168, 132), (190, 126, 98), (210, 142, 116)
HAIR, HAIR_D = (158, 74, 44), (130, 57, 37)
COAT, COAT_D, LINING = (52, 82, 100), (36, 58, 76), (32, 50, 62)
AMBER, AMBER_D = (222, 152, 62), (178, 112, 44)
SHIRT, SHIRT_D, TROUSERS = (232, 220, 192), (196, 180, 150), (92, 74, 66)
BOOT, BOOT_D = (58, 46, 44), (40, 32, 32)
STRAP, BRASS = (138, 88, 52), (226, 186, 88)
WHITE, IRIS, INK, MOUTH = (246, 242, 234), (70, 112, 96), (38, 28, 34), (92, 34, 36)

S = np.diag([-1.0, 1.0, 1.0])
D = np.array([0.7071, 0.0, -0.7071])   # along the left arm of the A pose
N = np.array([0.7071, 0.0, 0.7071])    # out of the back of the left hand
Y = np.array([0.0, 1.0, 0.0])


def v3(*a):
    return np.array(a, float)


def smooth(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * (3 - 2 * x)


def table(rows, x):
    """Columns 1.. of `rows` at x (column 0, ascending), smoothly."""
    r = np.asarray(rows, float)
    x = min(max(x, r[0, 0]), r[-1, 0])
    i = min(max(int(np.searchsorted(r[:, 0], x)) - 1, 0), len(r) - 2)
    h = r[i + 1, 0] - r[i, 0]
    t = (x - r[i, 0]) / h
    d = np.gradient(r[:, 1:], r[:, 0], axis=0)
    a, b = r[i, 1:], r[i + 1, 1:]
    return ((2 * t**3 - 3 * t**2 + 1) * a + (t**3 - 2 * t**2 + t) * h * d[i]
            + (3 * t**2 - 2 * t**3) * b + (t**3 - t**2) * h * d[i + 1])


def rot(axis, deg):
    a = np.asarray(axis, float)
    a = a / np.linalg.norm(a)
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    k = np.array([[0, -a[2], a[1]], [a[2], 0, -a[0]], [-a[1], a[0], 0]])
    return np.eye(3) + s * k + (1 - c) * k @ k


def rx(a): return rot((1, 0, 0), a)
def ry(a): return rot((0, 1, 0), a)
def rz(a): return rot((0, 0, 1), a)


# ---------------------------------------------------------------- skeleton

EYE_X = v3(math.cos(math.radians(20)), math.sin(math.radians(20)), 0)
EYE_F = v3(math.sin(math.radians(20)), -math.cos(math.radians(20)), 0)
EYE_R, EYE_A = 0.024, 0.040   # radius across the lids' axis, half length along it
EYE_C = v3(0.043, -0.0945, 1.615) - EYE_F * EYE_R
SHOULDER, ELBOW, WRIST = v3(.180, .010, 1.395), v3(.378, .015, 1.202), v3(.555, .005, 1.025)
HIP, KNEE, ANKLE = v3(.092, 0, .930), v3(.100, -.005, .500), v3(.106, .018, .090)
CHAINS = [36, 72, 112, 156]    # azimuth of the coat's chains, left side
SWAY = CHAINS                  # and the way each one swings, set per tier
FINGERS = [("idx", -.031, .072, .0091), ("mid", -.0103, .083, .0094), ("rin", .0103, .077, .0091), ("pin", .031, .060, .0085)]
KNUCKLE = 0.625                # x of the knuckles on the arm's axis


def on_arm(x):
    """The arm's axis at x: a straight line down the A pose."""
    y = np.interp(x, [.18, .378, .555, .684], [.010, .015, .005, -.004])
    return v3(x, y, 1.58 - x)


COAT_ROWS = [(.470, .246, .196, .018), (.740, .218, .168, .012), (.930, .190, .140, .006), (1.065, .152, .110, .002),
             (1.150, .160, .114, 0), (1.250, .176, .124, 0), (1.335, .182, .120, .004), (1.396, .164, .100, .010),
             (1.422, .120, .084, .012), (1.440, .080, .072, .012)]


def coat_point(a, z, lift=0.0):
    crx, cry, cy = table(COAT_ROWS, z)
    a = math.radians(a)
    return v3((crx + lift) * math.sin(a), cy - (cry + lift) * math.cos(a), z)


def skeleton():
    j = {}

    def one(name, parent, p):
        j[name] = (parent, np.asarray(p, float))

    def two(name, parent, p):
        for side, m in (("_l", np.eye(3)), ("_r", S)):
            par = parent + side if parent + "_l" in j else parent
            one(name + side, par, m @ np.asarray(p, float))

    one("hips", None, (0, 0, .95))
    one("spine", "hips", (0, .01, 1.07))
    one("chest", "spine", (0, .01, 1.22))
    one("neck", "chest", (0, .014, 1.455))
    one("head", "neck", (0, .010, 1.530))
    one("jaw", "head", (0, .020, 1.575))
    one("lip_up", "head", (0, -.100, 1.549))
    one("lip_lo", "jaw", (0, -.100, 1.540))
    two("corner", "head", (.024, -.095, 1.546))
    for n in ("eye", "lidh", "lid", "lidlo"):
        two(n, "head", EYE_C)
    two("browin", "head", (.024, -.105, 1.650))
    two("browout", "head", (.066, -.080, 1.650))
    two("clav", "chest", (.035, .010, 1.400))
    two("armh", "clav", SHOULDER)
    two("arm", "clav", SHOULDER)
    two("elbh", "arm", ELBOW)
    two("fore", "arm", ELBOW)
    two("wrih", "fore", WRIST)
    two("hand", "fore", WRIST)
    for n, off, ln, _ in FINGERS:
        base = on_arm(KNUCKLE) * v3(1, 0, 1) + Y * off
        two(n + "1", "hand", base)
        two(n + "2", n + "1", base + D * ln * .45)
    two("thu1", "hand", (.586, -.036, .992))
    two("thu2", "thu1", (.596, -.058, .966))
    two("thih", "hips", HIP)
    two("thi", "hips", HIP)
    two("kneh", "thi", KNEE)
    two("shi", "thi", KNEE)
    two("foot", "shi", ANKLE)
    two("toe", "foot", (.116, -.085, .030))
    for i, a in enumerate(CHAINS):
        two(f"sk{i}a", "hips", coat_point(a, 1.000))
        two(f"sk{i}b", f"sk{i}a", coat_point(a, .740))
    one("pouch", "hips", (.205, .022, .995))
    two("coat", "hips", (.10, 0, 1.000))   # the N64's coat halves
    return j


JOINTS = skeleton()
KEEP = {
    "pc": [n for n in JOINTS if not n.startswith("coat")],
    "3ds": ["hips", "spine", "chest", "head", "jaw", "browin_l", "browin_r", "lid_l", "lid_r",
            "arm_l", "arm_r", "fore_l", "fore_r", "hand_l", "hand_r", "mid1_l", "mid1_r",
            "thi_l", "thi_r", "shi_l", "shi_r", "foot_l", "foot_r"]
           + [f"sk{i}a_{s}" for i in range(4) for s in "lr"],
    "n64": ["chest", "head", "arm_l", "arm_r", "fore_l", "fore_r", "thi_l", "thi_r", "shi_l", "shi_r", "coat_l", "coat_r"],
}
HALF = {"armh": ("clav", "arm"), "elbh": ("arm", "fore"), "wrih": ("fore", "hand"), "thih": ("hips", "thi"),
        "kneh": ("thi", "shi"), "lidh": ("head", "lid")}


def collapse(w, tier):
    """A vertex's weights on the joints this tier keeps."""
    keep, out = set(KEEP[tier]), {}

    def put(n, k):
        if n in keep:
            out[n] = out.get(n, 0) + k
            return
        base, side = (n[:-2], n[-2:]) if n[-2:] in ("_l", "_r") else (n, "")
        if base in HALF:
            for m in HALF[base]:
                put(m + side if m + side in JOINTS else m, k / 2)
        elif tier == "n64" and base[:2] == "sk":
            put("coat" + side, k)
        elif n in ("hips", "spine") and tier == "n64":
            put("chest", k)
        else:
            put(JOINTS[n][0], k)

    for n, k in w.items():
        put(n, k)
    top = sorted(out.items(), key=lambda e: -e[1])[:{"pc": 4, "3ds": 2, "n64": 1}[tier]]
    t = sum(k for _, k in top)
    return {n: k / t for n, k in top}


def mirror_w(w):
    f = {"_l": "_r", "_r": "_l"}
    return {(n[:-2] + f[n[-2:]] if n[-2:] in f else n): k for n, k in w.items()}


def mix(a, b, t):
    out = {k: v * (1 - t) for k, v in a.items()}
    for k, v in b.items():
        out[k] = out.get(k, 0) + v * t
    return {k: v for k, v in out.items() if v > 1e-4}


def bend(t, a, half, b):
    """Part of the way t from joint a to b, through the one that turns half."""
    t = min(max(t, 0), 1)
    return mix({a: 1}, {half: 1}, t * 2) if t < .5 else mix({half: 1}, {b: 1}, t * 2 - 1)


def torso_w(z):
    if z < 1.10:
        return mix({"hips": 1}, {"spine": 1}, smooth((z - 1.01) / .09))
    return mix({"spine": 1}, {"chest": 1}, smooth((z - 1.10) / .14))


def coat_w(a, z):
    """The coat at azimuth a (degrees, 0 = front, + = left) and height z."""
    w = torso_w(z)
    if z >= 1.055:
        return w
    side = "_l" if a >= 0 else "_r"
    a = abs(a)
    c = CHAINS
    if a <= c[0]:
        around = [(0, 1.0)]
    elif a >= c[-1]:  # across the back seam the two sides share
        k = .5 + .5 * (180 - a) / (180 - c[-1])
        around = [(3, k)]
        other = 1 - k
    else:
        i = max(k for k in range(3) if a >= c[k])
        t = (a - c[i]) / (c[i + 1] - c[i])
        around = [(i, 1 - t), (i + 1, t)]
    f = smooth((.80 - z) / .12)
    ch = {}
    for i, k in around:
        ch[f"sk{i}a{side}"] = k * (1 - f)
        ch[f"sk{i}b{side}"] = k * f
    if a > c[-1]:
        o = "_r" if side == "_l" else "_l"
        ch[f"sk3a{o}"], ch[f"sk3b{o}"] = other * (1 - f), other * f
    return mix(w, {k: v for k, v in ch.items() if v > 1e-4}, smooth((1.055 - z) / .07))


def arm_w(p):
    """Sleeve and shoulder: how far along the arm's axis."""
    t = float(np.dot(p - SHOULDER, D))
    body = mix(torso_w(p[2]), {"clav_l": 1}, smooth((p[0] - .05) / .10) * smooth((p[2] - 1.24) / .10))
    # Along the arm, but no further than x says: the armpit is below the
    # shoulder, not down the arm, and stays with the body.
    k = min(max(min((t + .055) / .125, (p[0] - .150) / .085), 0), 1)
    if k < .5:
        return mix(body, {"armh_l": 1}, k * 2)
    w = bend(k, "clav_l", "armh_l", "arm_l")
    e = float(np.dot(p - ELBOW, D))
    return w if e < -.05 else bend((e + .040) / .080, "arm_l", "elbh_l", "fore_l")


def fore_w(p):
    e, w = float(np.dot(p - ELBOW, D)), float(np.dot(p - WRIST, D))
    if e < .06:
        return bend((e + .040) / .080, "arm_l", "elbh_l", "fore_l")
    return bend((w + .025) / .050, "fore_l", "wrih_l", "hand_l")


def leg_w(p):
    if p[2] > .70:
        return bend((.965 - p[2]) / .13, "hips", "thih_l", "thi_l")
    if p[2] > .30:
        return bend((KNEE[2] + .055 - p[2]) / .11, "thi_l", "kneh_l", "shi_l")
    return {"shi_l": 1}


# ------------------------------------------------------------------- mesh

class Mesh:
    def __init__(self):
        self.v, self.w, self.f, self.c = [], [], [], []

    def vert(self, p, w):
        self.v.append(np.asarray(p, float))
        self.w.append(w(self.v[-1]) if callable(w) else w)
        return len(self.v) - 1

    def ring(self, pts, w):
        return [self.vert(p, w) for p in pts]

    def paint(self, col, ids):
        """A face's color: one, by its center, or by its corners (`soft`)."""
        if getattr(col, "soft", False):
            return [col(self.v[i]) for i in ids]
        return col(sum(self.v[i] for i in ids) / len(ids)) if callable(col) else col

    def face(self, ids, col, ref, inside=False):
        """A face turned away from the point `ref` (towards it when inside)."""
        ids = [i for k, i in enumerate(ids) if i != ids[k - 1]]
        if len(ids) < 3:
            return
        p = [self.v[i] for i in ids]
        n = sum(np.cross(p[k] - p[0], p[k + 1] - p[0]) for k in range(1, len(p) - 1))
        c = sum(p) / len(p)
        if (np.dot(n, c - ref) < 0) != inside:
            ids = ids[::-1]
        self.f.append(tuple(ids))
        self.c.append(self.paint(col, ids))

    def bridge(self, a, b, col, closed=True, inside=False, ref=None, flip=None):
        """A strip of quads between two rings, wound as one: most of its faces
        turn away from `ref`, or `flip` says how. Returns that, for the next."""
        if ref is None:
            ref = (sum(self.v[i] for i in a) / len(a) + sum(self.v[i] for i in b) / len(b)) / 2
        n = len(a)
        quads = [(a[i], a[(i + 1) % n], b[(i + 1) % n], b[i]) for i in range(n if closed else n - 1)]
        if flip is None:
            vote = 0
            for q in quads:
                p = [self.v[i] for i in q]
                c = np.cross(p[2] - p[0], p[3] - p[1])
                vote += float(np.dot(c, sum(p) / 4 - ref)) / (np.linalg.norm(c) + 1e-9)
            flip = (vote < 0) != inside
        for i, q in enumerate(quads):
            q = [x for k, x in enumerate(q) if x != q[k - 1]]
            if len(q) > 2:
                self.f.append(tuple(q[::-1] if flip else q))
                cl = col[i] if isinstance(col, list) else col
                self.c.append(self.paint(cl, self.f[-1]))
        return flip

    def cap(self, r, tip, w, col, ref):
        t = self.vert(tip, w)
        for i in range(len(r)):
            self.face([r[i], r[(i + 1) % len(r)], t], col, ref)

    def loft(self, rings, w, col, closed=True, cap0=None, cap1=None, inside=False):
        ids = [self.ring(r, w) for r in rings]
        for k in range(len(ids) - 1):
            self.bridge(ids[k], ids[k + 1], col[k] if isinstance(col, list) else col, closed, inside)
        mid = [sum(r) / len(r) for r in rings]
        mid = mid if len(mid) > 1 else [2 * mid[0] - cap1, 2 * mid[0] - cap1]   # a spike: one ring and a tip
        c = lambda k: col[k] if isinstance(col, list) else col
        if cap0 is not None:
            self.cap(ids[0], cap0, w, c(0), mid[1])
        if cap1 is not None:
            self.cap(ids[-1], cap1, w, c(-1), mid[-2])
        return ids

    def sprout(self, loop, rows, w, col, even=.6, soft=None):
        """Grow a tube out of a loop of existing vertices, matched by angle.
        rows: (center, u, v, ru, rv); a last row with ru = 0 closes it.
        soft: (fraction, bulge along u) of a ring half way to the first row."""
        c, u, v, _, _ = rows[0]
        c = sum(self.v[i] for i in loop) / len(loop)      # not the tube's center: it can lie outside the loop
        ang = np.array([math.atan2(np.dot(self.v[i] - c, v), np.dot(self.v[i] - c, u)) for i in loop])
        ang = np.unwrap(ang)
        n = len(loop)
        turn = 1 if ang[-1] > ang[0] else -1
        uni = turn * np.arange(n) * 2 * math.pi / n
        uni += np.mean(ang - uni)
        way = rows[1][0] - rows[0][0]
        # The first faces look along the tube as much as away from it.
        behind = rows[0][0] - way / np.linalg.norm(way) * max(rows[0][3], rows[0][4]) * 1.3
        last, prev = loop, None
        for k, (c, u, v, ru, rv) in enumerate(rows):
            cl = col[k] if isinstance(col, list) else col
            if ru == 0:
                t = self.vert(c, w)
                for i in range(n):
                    self.face([last[i], last[(i + 1) % n], t], cl, prev)
                break
            f = min(1.0, even + k * .25)
            a = ang * (1 - f) + uni * f
            pts = [c + u * ru * math.cos(x) + v * rv * math.sin(x) for x in a]
            if k == 0 and soft:
                part, bulge = soft
                half = self.ring([self.v[i] * (1 - part) + q * part + u * bulge * max(0, math.cos(x)) for i, q, x in zip(last, pts, a)], w)
                self.bridge(last, half, cl, ref=behind)
                last = half
            r = self.ring(pts, w)
            mid = behind if prev is None else (c + prev) / 2
            self.bridge(last, r, cl, ref=mid)
            last, prev = r, c
        return last

    def mirror(self, start_v, start_f):
        """The other side of everything added since the marks."""
        n = len(self.v) - start_v
        for i in range(n):
            self.v.append(S @ self.v[start_v + i])
            self.w.append(mirror_w(self.w[start_v + i]))
        for i in range(start_f, len(self.f)):
            self.f.append(tuple(k + n if k >= start_v else k for k in reversed(self.f[i])))
            self.c.append(self.c[i][::-1] if isinstance(self.c[i], list) else self.c[i])

    def tris(self):
        return sum(len(f) - 2 for f in self.f)


def ellipse(c, u, v, ru, rv, n, phase=0.0):
    return [c + u * ru * math.cos(t) + v * rv * math.sin(t)
            for t in (phase + 2 * math.pi * k / n for k in range(n))]


def tube(m, rows, w, col, n, side=Y, cap0=False, cap1=True):
    """A tapered tube along points (p, r_side, r_other)."""
    p = [np.asarray(r[0], float) for r in rows]
    rings = []
    for k, (q, ra, rb) in enumerate(rows):
        t = p[min(k + 1, len(p) - 1)] - p[max(k - 1, 0)]
        t = t / np.linalg.norm(t)
        s = np.asarray(side, float) - t * np.dot(side, t)
        s /= np.linalg.norm(s)
        rings.append(ellipse(p[k], s, np.cross(t, s), ra, rb, n))
    if cap1:
        rings, tip = rings[:-1], p[-1]
    m.loft(rings, w, col, cap0=p[0] - (p[1] - p[0]) * .15 if cap0 else None, cap1=tip if cap1 else None)


# ------------------------------------------------------------------- head

HEAD = [(1.504, .046, -.084, .062, .035), (1.512, .055, -.093, .066, .032), (1.530, .067, -.099, .074, .025),
        (1.5445, .075, -.102, .082, .020), (1.565, .084, -.106, .089, .010), (1.590, .090, -.107, .096, 0),
        (1.615, .094, -.108, .100, 0), (1.642, .0955, -.107, .107, 0), (1.670, .096, -.104, .112, 0),
        (1.700, .088, -.095, .108, 0), (1.725, .074, -.078, .096, 0), (1.745, .048, -.048, .068, 0),
        (1.757, .020, -.012, .030, 0)]
NOSE = [(1.568, .002), (1.574, .016), (1.581, .025), (1.590, .020), (1.602, .012), (1.615, .006), (1.632, .001)]


def head_point(a, z, detail=True):
    hrx, yf, yb, lift = table(HEAD, z)
    t = math.radians(a)
    p = v3(hrx * math.sin(t), (yf + yb) / 2 - (yb - yf) / 2 * math.cos(t), z + lift * (1 - math.cos(t)) / 2)
    if not detail or abs(a) > 95:
        return p
    x, g = abs(p[0]), lambda x0, z0, sx, sz: math.exp(-((abs(p[0]) - x0) / sx) ** 2 - ((z - z0) / sz) ** 2)
    d = 0.0
    if 1.566 < z < 1.632:
        wide = np.interp(z, [1.57, 1.585, 1.60, 1.63], [.0125, .0115, .0085, .0075])
        d += float(table(NOSE, max(z, 1.568))[0]) * math.exp(-(x / wide) ** 4)
    d += -.008 * g(.043, 1.613, .024, .018) + .003 * g(.045, 1.652, .03, .008) + .003 * g(.056, 1.574, .02, .016)
    d += .005 * g(0, 1.513, .018, .010) + .003 * g(0, 1.545, .024, .012) - .002 * g(0, 1.527, .02, .006)
    return p + v3(math.sin(t), -math.cos(t), 0) * d


def face_at(x, z, lift=0.0, detail=True):
    """The face's surface straight behind (x, z)."""
    a = math.degrees(math.asin(max(-1, min(1, x / table(HEAD, z)[0]))))
    p = head_point(a, z, detail)
    return v3(x, p[1] - lift, z)


def jaw_w(a, z, k=1.0):
    j = smooth((1.556 - z) / .020) * smooth((108 - abs(a)) / 60) * k
    return mix({"head": 1}, {"jaw": 1}, j)


def eye_surface(u, v, grow):
    """A point of the ellipsoid the lids slide on: u outwards, v up."""
    r2 = (EYE_R + grow) ** 2 * (1 - (u / (EYE_A + grow)) ** 2) - v * v
    return EYE_C + EYE_X * u + v3(0, 0, v) + EYE_F * math.sqrt(max(r2, 0))


COLS = [0, 5, 11, 20, 29, 38, 47, 60, 75, 90, 105, 122, 140, 160, 180]
RING = [-a for a in COLS[-2:0:-1]] + COLS     # -160 .. 180
ROWS = [1.504, 1.512, 1.526, 1.5445, 1.5625, 1.571, 1.580, 1.590, 1.607, 1.624, 1.642, 1.656, 1.675, 1.700, 1.725, 1.745, 1.757]


def head_pc(m):
    n = len(RING)
    ref = v3(0, .008, 1.62)
    grid = [[m.vert(head_point(a, z), jaw_w(a, z)) for a in RING] for z in ROWS]
    col = {a: i for i, a in enumerate(RING)}

    def hole(r0, r1, a0, a1):
        cells = {(r, c) for r in range(r0, r1) for c in range(col[a0], col[a1])}
        lo, hi = col[a0], col[a1]
        loop = ([grid[r0][c] for c in range(lo, hi)] + [grid[r][hi] for r in range(r0, r1)]
                + [grid[r1][c] for c in range(hi, lo, -1)] + [grid[r][lo] for r in range(r1, r0, -1)])
        return cells, loop

    eye_l, loop_l = hole(ROWS.index(1.590), ROWS.index(1.642), 11, 47)
    eye_r, loop_r = hole(ROWS.index(1.590), ROWS.index(1.642), -47, -11)
    mouth, loop_m = hole(ROWS.index(1.526), ROWS.index(1.5625), -20, 20)
    skip = eye_l | eye_r | mouth

    def skin(p):
        blush = math.exp(-((abs(p[0]) - .064) / .020) ** 2 - ((p[2] - 1.573) / .013) ** 2) if p[1] < -.03 else 0
        return tuple(int(a + (b - a) * blush * .55) for a, b in zip(SKIN, (232, 140, 116)))

    skin.soft = True
    for r in range(len(ROWS) - 1):
        for c in range(n):
            if (r, c) not in skip:
                k = (c + 1) % n
                m.face([grid[r][c], grid[r][k], grid[r + 1][k], grid[r + 1][c]], skin, ref)
    m.cap(grid[-1], v3(0, .010, 1.760), {"head": 1}, SKIN, ref)
    # Under the jaw and down the neck, in one skin.
    prev = grid[0]
    for z, zl, nrx, yf, yb, k in ((1.499, .031, .047, -.060, .062, .7), (1.492, .030, .046, -.040, .062, .25),
                                  (1.465, .010, .046, -.036, .062, 0), (1.440, 0, .048, -.038, .064, 0), (1.405, 0, .054, -.042, .066, 0)):
        ids = []
        for a in RING:
            t = math.radians(a)
            p = v3(nrx * math.sin(t), (yf + yb) / 2 - (yb - yf) / 2 * math.cos(t), z + zl * (1 - math.cos(t)) / 2)
            w = mix({"head": 1}, {"jaw": 1}, k * smooth((108 - abs(a)) / 60))
            w = mix(w, {"neck": 1}, smooth((1.525 - p[2]) / .04)) if k < .5 else w
            ids.append(m.vert(p, mix(w, {"chest": 1}, smooth((1.45 - z) / .04))))
        m.bridge(prev, ids, skin, ref=v3(0, .012, z))
        prev = ids

    v0, f0 = len(m.v), len(m.f)
    eye_pc(m, loop_l)
    # The right eye: the same rings mirrored, sewn to the right hole.
    nv = len(m.v) - v0
    for i in range(nv):
        m.v.append(S @ m.v[v0 + i])
        m.w.append(mirror_w(m.w[v0 + i]))
    left_to_right = {a: b for a in loop_l for b in loop_r if np.allclose(S @ m.v[a], m.v[b], atol=1e-6)}
    for i in range(f0, len(m.f)):
        m.f.append(tuple(k + nv if k >= v0 else left_to_right[k] for k in reversed(m.f[i])))
        m.c.append(m.c[i][::-1] if isinstance(m.c[i], list) else m.c[i])
    mouth_pc(m, loop_m)

    v0, f0 = len(m.v), len(m.f)
    brow = []
    for k in range(7):
        t = k / 6
        x = .018 + .057 * t
        z = 1.647 + .010 * math.sin(t * 2.4) - .004 * t
        h = .0046 * (1 - .55 * t)
        w = mix({"browin_l": 1}, {"browout_l": 1}, t)
        out, back = face_at(x, z, .0035), face_at(x, z, -.002)
        brow.append(m.ring([out + v3(0, 0, h), out - v3(0, 0, h), back - v3(0, 0, h * 1.2), back + v3(0, 0, h * 1.2)], w))
    for a, b in zip(brow, brow[1:]):
        m.bridge(a, b, HAIR_D)
    for r, o in ((brow[0], brow[1]), (brow[-1], brow[-2])):
        m.face(r, HAIR_D, m.v[o[0]])
    # Ear.
    ear = [((.082, .014, 1.560), .008, .006), ((.090, .017, 1.578), .013, .009), ((.096, .022, 1.602), .018, .010),
           ((.098, .026, 1.622), .016, .009), ((.094, .026, 1.638), .008, .005)]
    rows = [(v3(*p), a, b) for p, a, b in ear]
    tube(m, rows, {"head": 1}, SKIN, 8, cap0=True)
    m.mirror(v0, f0)


def eye_pc(m, loop):
    """Lids that slide on an ellipsoid, sewn to the hole in the face."""
    c = sum(m.v[i] for i in loop) / len(loop)
    ts = []
    for i in loop:
        d = m.v[i] - v3(.043, c[1], 1.616)
        ts.append(math.atan2(d[2] / .026, d[0] / .025))
    up = v3(0, 0, 1)

    def ring(hu, vu, vl, grow, frac, skin=0.0):
        ids = []
        for i, t in zip(loop, ts):
            s, co = math.sin(t), math.cos(t)
            u, v = hu * co + .001, (vu if s > 0 else vl) * s + .0015 * co
            p = eye_surface(u, v, grow)
            if skin:
                q = face_at(p[0], p[2])
                p = p * (1 - skin) + q * skin
            k = abs(s) ** .8 * frac
            w = bend(k, "head", "lidh_l", "lid_l") if s > 0 else mix({"head": 1}, {"lidlo_l": 1}, k)
            ids.append(m.vert(p, w))
        return ids

    hole = v3(.040, .02, 1.615)
    crease = ring(.0300, .0225, .0190, .0040, .12, .45)
    fold = ring(.0265, .0190, .0155, .0036, .55)
    edge = ring(.0238, .0158, .0128, .0020, 1)
    tuck = ring(.0222, .0128, .0116, .0004, 1)
    f = m.bridge(loop, crease, SKIN, ref=hole)
    m.bridge(crease, fold, SKIN, flip=f)
    m.bridge(fold, edge, SKIN, flip=f)
    n = len(loop)
    m.bridge(edge, tuck, [INK if math.sin((ts[i] + ts[(i + 1) % n]) / 2) > -.1 or abs(ts[i] - ts[(i + 1) % n]) > 3 else SKIN_D
                          for i in range(n)], flip=f)
    # The eyeball's front: pupil, iris, white, and a light.
    w = {"eye_l": 1}
    k = 14
    def disc(ru, rv, du=0.0, dv=0.0, grow=0.0):
        return m.ring([eye_surface(-.0030 + du + ru * math.cos(2 * math.pi * i / k), dv + rv * math.sin(2 * math.pi * i / k), grow)
                       for i in range(k)], w)
    mid = m.vert(eye_surface(-.0030, 0, 0), w)
    r0, r1, r2 = disc(.0062, .0068), disc(.0122, .0136), disc(.0205, .0190, .004)
    r3 = disc(.0255, .0205, .003)
    for i in range(k):
        m.face([r0[i], r0[(i + 1) % k], mid], INK, hole)
    m.bridge(r0, r1, IRIS, ref=hole)
    m.bridge(r1, r2, WHITE, ref=hole)
    m.bridge(r2, r3, WHITE, ref=hole)
    hl = m.ring([eye_surface(-.0080 + .0030 * math.cos(math.pi * i / 3), .0052 + .0030 * math.sin(math.pi * i / 3), .0007)
                 for i in range(6)], w)
    m.face(hl, WHITE, hole)


def mouth_pc(m, loop):
    zc = 1.5445
    ts = [math.atan2((m.v[i][2] - zc) / .018, m.v[i][0] / .027) for i in loop]

    def ring(hw, up, lo, deep, own):
        ids = []
        for t in ts:
            s, co = math.sin(t), math.cos(t)
            x = hw * math.copysign(abs(co) ** .9, co)
            z = zc + 9 * x * x + (up if s > 0 else lo) * s
            p = face_at(x, z, 0) + v3(0, deep, 0)
            c = abs(co) ** 3
            lip = {"lip_up": 1} if s > .02 else {"lip_lo": 1} if s < -.02 else {"head": 1}
            w = mix(lip, {"corner_l" if co > 0 else "corner_r": 1}, c)
            ids.append(m.vert(p, mix(jaw_w(0, z), w, own)))
        return ids

    ref = v3(0, .02, zc)
    outer = ring(.0255, .0062, .0078, -.0005, .7)
    edge = ring(.0235, .0007, .0009, .0012, 1)
    f = m.bridge(loop, outer, SKIN, ref=ref)
    m.bridge(outer, edge, LIP, flip=f)
    front = v3(0, -.4, zc)
    inner = ring(.0215, .0008, .0010, .0070, 1)
    bag = ring(.0190, .0120, .0120, .0220, .6)
    m.bridge(edge, inner, MOUTH, flip=f)
    m.bridge(inner, bag, MOUTH, flip=f)
    m.face(bag, INK, front, inside=True)
    teeth = [[face_at(x, 1.5475 + dz + 4 * x * x) + v3(0, .0085, 0) for x in np.linspace(-.016, .016, 5)] for dz in (0, .006)]
    a, b = m.ring(teeth[0], {"head": 1}), m.ring(teeth[1], {"head": 1})
    m.bridge(a, b, WHITE, closed=False, ref=v3(0, .1, zc))


# ------------------------------------------------------------------- hair

HAIRCAP = [(1.540, .078, -.02, .106), (1.590, .100, -.06, .122), (1.650, .109, -.108, .130), (1.690, .108, -.117, .128),
           (1.712, .102, -.111, .122), (1.735, .087, -.093, .108), (1.754, .068, -.071, .088), (1.772, .040, -.038, .056),
           (1.782, .012, -.005, .022)]
HAIRLINE = [(0, 1.682), (30, 1.680), (50, 1.674), (68, 1.662), (80, 1.622), (90, 1.632), (104, 1.640), (116, 1.606),
            (134, 1.566), (152, 1.552), (180, 1.548)]
def cap_point(a, z, lift=0.0):
    hrx, yf, yb = table(HAIRCAP, z)
    t = math.radians(a)
    return v3((hrx + lift) * math.sin(t), (yf + yb) / 2 - ((yb - yf) / 2 + lift) * math.cos(t), z)


def lying(a, da, z0, z1, wide, lift=.004):
    """A lock that leaves the cap's surface at z0 and ends in a point at z1."""
    at = lambda t, up: tuple(cap_point(a + da * t * t, z0 + (z1 - z0) * t, up))
    return (HAIR, [(at(0, -.007), wide * .8, .007), (at(.33, lift), wide, .008), (at(.68, lift), wide * .72, .007), (at(1, -.002), 0, 0)])


LOCKS = [lying(*r) for r in ((-52, -14, 1.738, 1.612, .021), (-33, -12, 1.748, 1.632, .021), (-14, -11, 1.752, 1.644, .021), (5, -9, 1.752, 1.648, .021),
                             (24, 4, 1.750, 1.640, .021), (44, 14, 1.742, 1.620, .021))] + [
    # The two loose ones: one over the brow, one behind the right ear.
    (HAIR_D, [(tuple(cap_point(a, z, up)), r, k) for a, z, up, r, k in ((8, 1.772, -.004, .012, .008), (12, 1.752, .007, .013, .008), (19, 1.716, .011, .011, .007), (25, 1.676, .011, .007, .005), (28, 1.638, .004, 0, 0))]),
    (HAIR_D, [(tuple(cap_point(a, z, up)), r, .009) for a, z, up, r in ((-112, 1.735, -.004, .013), (-124, 1.690, .009, .015), (-132, 1.630, .014, .012), (-136, 1.580, .010, .006))]
     + [(tuple(cap_point(-138, 1.545, .004)), 0, 0)]),
]
NAPE = [lying(*r) for r in ((112, 4, 1.650, 1.578, .017), (-112, -4, 1.650, 1.578, .017), (123, 4, 1.632, 1.546, .019), (-123, -4, 1.632, 1.546, .019), (134, 3, 1.620, 1.536, .019), (-134, -3, 1.620, 1.536, .019),
                            (158, 3, 1.610, 1.522, .020), (-158, -3, 1.610, 1.522, .020), (181, 0, 1.608, 1.518, .020))]


def hair(m, cols, rows, sides, jag=.007, locks=LOCKS, under=True):
    ref, w = v3(0, .008, 1.64), {"head": 1}
    rim = [float(table(HAIRLINE, abs(a))[0]) - (jag if i % 2 else 0) for i, a in enumerate(cols)]
    prev = m.ring([cap_point(a, z, -.012) for a, z in zip(cols, rim)], w)
    for k, g in enumerate(rows):
        r = m.ring([cap_point(a, z + (1.781 - z) * g) for a, z in zip(cols, rim)], w)
        if k == 0 and not under:
            pass
        elif k == 0:
            m.bridge(prev, r, HAIR_D, ref=v3(0, .008, 1.75))
        else:
            m.bridge(prev, r, HAIR, ref=ref)
        prev = r
    m.cap(prev, v3(0, .008, 1.786), w, HAIR, ref)
    for col, rows_ in locks:
        p0, p1 = np.array(rows_[0][0]), np.array(rows_[1][0])
        out = v3(p1[0], p1[1] - .01, 0)
        side = np.cross(out, p1 - p0)
        tube(m, rows_, w, col, sides, side=side)


# ------------------------------------------------------------------- body

def coat_pc(m):
    half = [24, 29, 38, 50, 65, 75, 85, 95, 105, 115, 130, 146, 163]
    cols = [-a for a in half] + [180] + half[::-1]        # from the right edge round the back to the left one
    cols = [-a for a in half] + [-180] + half[::-1]
    zs = [1.440, 1.422, 1.396, 1.365, 1.332, 1.300, 1.265, 1.210, 1.150, 1.105, 1.068, 1.054, 1.000, .940, .880, .820, .770,
          .720, .660, .600, .540, .487, .470]
    band = (zs.index(1.396), zs.index(1.265))

    def weight(a, z, p):
        if abs(p[0]) > .10 and z > 1.22:
            w = arm_w(v3(abs(p[0]), p[1], p[2]))
            return w if p[0] > 0 else mirror_w(w)
        return coat_w(a if a != -180 else 180, z)

    def color(r, c):
        z = (zs[r] + zs[r + 1]) / 2
        if c in (0, len(cols) - 2):
            return AMBER
        if z < .487 or 1.054 < z < 1.068:
            return COAT_D
        return COAT

    outer = [[m.vert(p, weight(a, z, p)) for a in cols for p in [coat_point(a, z)]] for z in zs]
    inner = [[m.vert(p, weight(a, z, p)) for a in cols for p in [coat_point(a, z, -.006)]] for z in zs]
    holes = {}
    for sgn in (1, -1):
        a = cols.index(65 * sgn)
        b = cols.index(115 * sgn)
        holes[sgn] = (min(a, b), max(a, b))
    for r in range(len(zs) - 1):
        ref = v3(0, .01, (zs[r] + zs[r + 1]) / 2)
        for c in range(len(cols) - 1):
            if band[0] <= r < band[1] and any(lo <= c < hi for lo, hi in holes.values()):
                continue
            q = lambda g: [g[r][c], g[r][c + 1], g[r + 1][c + 1], g[r + 1][c]]
            m.face(q(outer), color(r, c), ref)
            if zs[r] < 1.09 or c < 3 or c >= len(cols) - 4:
                m.face(q(inner), LINING, ref, inside=True)
        for c, o in ((0, 1), (len(cols) - 1, len(cols) - 2)):
            m.face([outer[r][c], inner[r][c], inner[r + 1][c], outer[r + 1][c]], AMBER, (m.v[outer[r][o]] + m.v[inner[r + 1][o]]) / 2)
    for c in range(len(cols) - 1):
        m.face([outer[-1][c], outer[-1][c + 1], inner[-1][c + 1], inner[-1][c]], COAT_D, v3(0, 0, 1))
    # Sleeves grown out of the holes.
    for sgn, (lo, hi) in holes.items():
        r0, r1 = band
        loop = ([outer[r0][c] for c in range(lo, hi)] + [outer[r][hi] for r in range(r0, r1)]
                + [outer[r1][c] for c in range(hi, lo, -1)] + [outer[r][lo] for r in range(r1, r0, -1)])
        rows = []
        M = np.eye(3) if sgn > 0 else S
        table_ = [(.244, .062, .068), (.262, .060, .065), (.281, .058, .063), (.300, .057, .061),
                  (.322, .056, .060), (.324, .062, .066), (.343, .062, .066), (.361, .062, .066), (.361, .053, .057), (.330, .046, .050)]
        for x, ra, rb in table_:
            drop = 0
            rows.append((M @ (on_arm(x) - v3(0, 0, drop)), M @ N, Y, ra, rb))
        cs = [COAT] * 5 + [AMBER_D, AMBER, AMBER, AMBER_D, LINING]
        wfn = arm_w if sgn > 0 else (lambda p: mirror_w(arm_w(S @ p)))
        # The last rings turn back inside: they need their own facing.
        end = m.sprout(loop, rows[:8], wfn, cs[:8], even=.35, soft=(.5, .014))
        c1, c2 = rows[8], rows[9]
        a = np.unwrap([math.atan2(np.dot(m.v[i] - c1[0], c1[2]) / c1[4], np.dot(m.v[i] - c1[0], c1[1]) / c1[3]) for i in end])
        lip = m.ring([c1[0] + c1[1] * c1[3] * math.cos(t) + c1[2] * c1[4] * math.sin(t) for t in a], wfn)
        deep = m.ring([c2[0] + c2[1] * c2[3] * math.cos(t) + c2[2] * c2[4] * math.sin(t) for t in a], wfn)
        m.bridge(end, lip, AMBER_D, ref=M @ on_arm(.30))
        m.bridge(lip, deep, LINING, inside=True)


def arm_pc(m):
    """The bare forearm and the hand, one skin from the sleeve to the fingertips."""
    prof = [(.335, .038, .040), (.350, .040, .042), (.378, .039, .042), (.420, .041, .040), (.490, .033, .031), (.545, .0265, .0225),
            (.562, .0260, .0230), (.580, .0215, .0330), (.604, .0185, .0410), (.622, .0140, .0415)]
    xs = [.332, .352, .364, .376, .388, .402, .425, .460, .500, .540, .552, .563, .574, .584, .596, .608, KNUCKLE]
    ring_ids = []
    for x in xs:
        c = on_arm(x)
        rn, rw = table(prof, min(x, .622))
        top, bot = [], []
        for i in range(13):
            t = math.radians(172 - i * 164 / 12)
            e = smooth((x - .560) / .06)
            yy = (1 - e) * rw * math.cos(t) + e * (-.0415 + i * .083 / 12)
            nn = (1 - e) * rn * math.sin(t) + e * max(rn * (1 - .30 * abs(i - 6) ** 3 / 216) * (.92 if i % 3 == 0 and 0 < i < 12 else 1), .004)
            back = .005 * math.exp(-((x - .372) / .012) ** 2) * max(0, math.cos(t))   # the point of the elbow
            top.append(c + Y * (yy + back) + N * nn)
            bot.append(c + Y * (yy + back) - N * nn * (1 + .15 * e))
        ring_ids.append(m.ring(top + bot[::-1], fore_w))
    # The thumb leaves through the side at i = 0: columns 0, 1 and their backs 25, 24.
    a, b, c = xs.index(.574), xs.index(.584), xs.index(.596)
    n = 26
    for k in range(len(xs) - 1):
        ref = (on_arm(xs[k]) + on_arm(xs[k + 1])) / 2
        for i in range(n):
            if a <= k < c and i in (0, 24, 25):
                continue
            j = (i + 1) % n
            m.face([ring_ids[k][i], ring_ids[k][j], ring_ids[k + 1][j], ring_ids[k + 1][i]], SKIN, ref)
    A, B, C = ring_ids[a], ring_ids[b], ring_ids[c]
    loop = [A[1], A[0], A[25], A[24], B[24], C[24], C[25], C[0], C[1], B[1]]
    path = [(.590, -.044, .986), (.596, -.053, .974), (.600, -.060, .963), (.603, -.065, .953), (.606, -.070, .941), (.608, -.073, .930)]
    rad = [(.0125, .0140), (.0115, .0120), (.0108, .0112), (.0104, .0106), (.0092, .0095), (.0062, .0065)]
    way = v3(.018, -.040, -.044)
    way /= np.linalg.norm(way)
    u = N - way * np.dot(N, way)
    u /= np.linalg.norm(u)
    v = np.cross(way, u)
    rows = [(v3(*p), u, v, r0, r1) for p, (r0, r1) in zip(path, rad)] + [(v3(.6095, -.075, .923), u, v, 0, 0)]

    def thumb_w(p):
        t = float(np.dot(p - v3(.586, -.036, .992), way))
        return mix({"hand_l": 1}, mix({"thu1_l": 1}, {"thu2_l": 1}, smooth((t - .026) / .012)), smooth((t + .006) / .016))
    m.sprout(loop, rows, thumb_w, SKIN, even=.3)
    # Fingers: each takes four columns of the knuckle ring and their backs.
    last = ring_ids[-1]
    for f, (name, off, ln, r) in enumerate(FINGERS):
        i = f * 3
        loop = [last[i + k] for k in range(4)] + [last[25 - i - k] for k in range(3, -1, -1)]
        base = on_arm(KNUCKLE) * v3(1, 0, 1) + Y * off

        def finger_w(p, name=name, ln=ln, base=base):
            t = float(np.dot(p - base, D))
            return mix({"hand_l": 1}, mix({f"{name}1_l": 1}, {f"{name}2_l": 1}, smooth((t / ln - .38) / .14)), smooth((t + .004) / .012))
        rows = [(base + D * ln * t, N, Y, r * k, r * k * .98) for t, k in
                ((.10, 1.05), (.30, 1.0), (.40, 1.03), (.50, 1.02), (.72, .94), (.90, .80), (.97, .52))]
        m.sprout(loop, rows + [(base + D * ln, N, Y, 0, 0)], finger_w, SKIN, even=.5)


BOOT_RINGS = [  # front y, z; back y, z; half width
    ((-.064, .378), (.084, .378), .069), ((-.063, .358), (.084, .358), .068), ((-.055, .290), (.083, .290), .062),
    ((-.046, .215), (.082, .215), .057), ((-.043, .140), (.080, .135), .050), ((-.052, .100), (.086, .078), .049),
    ((-.072, .096), (.094, .034), .049), ((-.092, .090), (.078, .003), .049), ((-.112, .083), (.015, .000), .051),
    ((-.133, .074), (-.045, .000), .053), ((-.153, .063), (-.090, .000), .052), ((-.170, .049), (-.130, .001), .045),
    ((-.181, .033), (-.160, .004), .029)]


def boot(m, n, rings, w):
    ids = []
    for (fy, fz), (by, bz), hw in rings:
        f, b = v3(0, fy, fz), v3(0, by, bz)
        c, half = (f + b) / 2, (f - b) / 2
        x = .103 + .017 * smooth((.10 - c[1]) / .25) * smooth((.12 - c[2]) / .06)
        pts = []
        for k in range(n):
            t = 2 * math.pi * k / n
            s, co = math.sin(t), math.cos(t)
            flat = 2 / 2.6
            p = c + half * math.copysign(abs(co) ** flat, co) + v3(x + hw * math.copysign(abs(s) ** flat, s), 0, 0)
            pts.append(p * v3(1, 1, 1) if p[2] > 0 else p * v3(1, 1, 0))
        ids.append(m.ring(pts, w))
    col = lambda p: BOOT_D if p[2] < .014 or p[2] > .358 else BOOT
    for a, b in zip(ids, ids[1:]):
        m.bridge(a, b, col)
    m.cap(ids[-1], v3(.121, -.186, .017), w, col, v3(.115, -.10, .03))
    top = m.ring([m.v[i] * v3(1, 1, 1) + (v3(.103, .010, .378) - m.v[i]) * v3(.16, .16, 0) - v3(0, 0, .010) for i in ids[0]], w)
    m.bridge(ids[0], top, BOOT_D, ref=v3(.103, .01, 0))


def foot_w(p):
    if p[2] > .20:
        return {"shi_l": 1}
    w = mix({"shi_l": 1}, {"foot_l": 1}, smooth((.155 - p[2]) / .075))
    return mix(w, {"toe_l": 1}, smooth((-.065 - p[1]) / .04))


TROUSER = [(.330, .0540, .0600, .012), (.500, .0560, .0610, -.006), (.760, .0780, .0860, 0), (.930, .0880, .0960, .004)]


def legs_pc(m, n, zs, boot_n, boot_rings):
    rings = []
    for z in zs:
        r0, r1, y = table(TROUSER, z)
        x = np.interp(z, [.33, .5, .76, .93], [.103, .100, .095, .092])
        rings.append(ellipse(v3(x, y, z), v3(1, 0, 0), Y, r0, r1, n))
    rings[0] = ellipse(v3(.080, .004, .955), v3(1, 0, 0), Y, .062, .078, n)     # hidden in the hips
    m.loft(rings, leg_w, TROUSERS)
    boot(m, boot_n, boot_rings, foot_w)


def front_pc(m):
    """What the open coat shows: trousers' top, belt, shirt, neckerchief."""
    full = lambda z, a, b, y, n: ellipse(v3(0, y, z), v3(1, 0, 0), Y, a, b, n)
    hips = [(1.012, .140, .098, 0), (.960, .152, .105, .002), (.915, .150, .099, .004), (.885, .120, .084, .004), (.862, .070, .058, .004)]
    m.loft([full(z, a, b, y, 20) for z, a, b, y in hips],
           lambda p: bend((.95 - p[2]) / .3 if p[0] > 0 else 0, "hips", "thih_l", "thi_l") if p[0] > .05 else
           bend((.95 - p[2]) / .3, "hips", "thih_r", "thi_r") if p[0] < -.05 else {"hips": 1},
           TROUSERS, cap1=v3(0, .004, .855))
    tw = lambda p: torso_w(p[2])
    belt = [(1.010, .145, .104, 0), (1.047, .139, .101, 0)]
    m.loft([full(z, a, b, y, 24) for z, a, b, y in belt], tw, STRAP)
    buckle = [v3(x, -.1085, z) for x, z in ((-.021, 1.011), (.021, 1.011), (.021, 1.046), (-.021, 1.046))]
    b0 = m.ring(buckle, tw)
    b1 = m.ring([p + v3(0, .012, 0) for p in buckle], tw)
    m.face(b0, BRASS, v3(0, 0, 1.03))
    m.bridge(b0, b1, AMBER_D, ref=v3(0, -.104, 1.028))
    arc = [-44, -34, -24, -13, -2, 2, 13, 24, 34, 44]
    rows = [(1.000, .138, .097, 0), (1.070, .130, .094, 0), (1.120, .134, .097, -.001), (1.180, .143, .102, -.002), (1.240, .150, .106, -.001),
            (1.290, .154, .107, 0), (1.345, .146, .100, .003), (1.390, .122, .086, .006), (1.425, .080, .066, .010), (1.440, .060, .058, .010)]
    ids = [m.ring([v3(a * math.sin(math.radians(t)), y - b * math.cos(math.radians(t)), z) for t in arc], tw) for z, a, b, y in rows]
    for p, q in zip(ids, ids[1:]):
        m.bridge(p, q, [SHIRT_D if i == 4 else SHIRT for i in range(9)], closed=False, ref=(m.v[p[0]] + m.v[q[-1]]) / 2 + v3(0, .05, 0))
    neck_w = lambda p: mix({"chest": 1}, {"neck": 1}, smooth((p[2] - 1.44) / .04))
    m.loft([full(z, a, b, y, 18) for z, a, b, y in ((1.418, .078, .072, .004), (1.440, .072, .069, .005), (1.462, .062, .062, .007),
                                                  (1.472, .054, .054, .009), (1.462, .046, .046, .010))], neck_w, [AMBER, AMBER, AMBER, AMBER_D])
    tube(m, [(v3(0, -.060, 1.452), .016, .010), (v3(0, -.080, 1.436), .021, .011), (v3(.003, -.097, 1.402), .026, .009), (v3(.005, -.108, 1.372), .018, .007),
             (v3(.006, -.112, 1.338), 0, 0)], {"chest": 1}, AMBER, 8, side=v3(1, 0, 0), cap0=True)
    # The coat's collar, open at the throat.
    cols = [-48, -60, -80, -105, -130, -155, -180, 155, 130, 105, 80, 60, 48]
    rr = [(1.420, .112, .086, .012), (1.445, .087, .080, .015), (1.474, .083, .079, .020), (1.482, .082, .079, .021)]
    pt = lambda a, r, l: v3((r[1] + l) * math.sin(math.radians(a)), r[3] - (r[2] + l) * math.cos(math.radians(a)), r[0])
    out = [m.ring([pt(a, r, 0) for a in cols], neck_w) for r in rr]
    inn = [m.ring([pt(a, r, -.006) for a in cols], neck_w) for r in rr]
    for k in range(3):
        c = v3(0, .015, rr[k][0])
        m.bridge(out[k], out[k + 1], AMBER if k == 2 else COAT, closed=False, ref=c)
        m.bridge(inn[k], inn[k + 1], LINING, closed=False, ref=c, inside=True)
        for e, o in ((0, 1), (-1, -2)):
            m.face([out[k][e], out[k + 1][e], inn[k + 1][e], inn[k][e]], AMBER, m.v[out[k][o]])
    m.bridge(out[3], inn[3], AMBER, closed=False, ref=v3(0, .015, 1.40))
    for z in (1.310, 1.220, 1.130):
        c, a = coat_point(37, z, .001), math.radians(37)
        o = v3(math.sin(a), -math.cos(a), 0)
        s = v3(math.cos(a), math.sin(a), 0)
        r = m.ring(ellipse(c, s, v3(0, 0, 1), .010, .010, 8), tw)
        r2 = m.ring(ellipse(c + o * .005, s, v3(0, 0, 1), .008, .008, 8), tw)
        m.bridge(r, r2, AMBER_D, ref=c)
        m.cap(r2, c + o * .0075, tw, BRASS, c)


STRAP_PATH = [(-62, 1.408), (-44, 1.375), (-26, 1.310), (-6, 1.235), (18, 1.150), (45, 1.065), (72, 1.000), (90, .985),
              (112, 1.010), (140, 1.090), (168, 1.195), (196, 1.290), (222, 1.365), (246, 1.408)]


def strap(m, n, lift, wide=.021, thick=.007, nearest=True):
    body = len(m.v)
    key = [(-.108, .012, 1.427)] + [tuple(coat_point(a, z)) for a, z in STRAP_PATH] + [(-.108, .012, 1.427)]
    p = np.array(key)
    run = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(p, axis=0), axis=1))])
    fine = [table(np.column_stack([run, p]), s) for s in np.linspace(0, run[-1], n + 1)[:-1]]
    src = np.array(m.v[:body])
    rings = []
    for k, q in enumerate(fine):
        t = fine[(k + 1) % n] - fine[k - 1]
        t /= np.linalg.norm(t)
        o = q - v3(0, .006, q[2])
        if q[2] > 1.37:
            o = o * (1 - smooth((q[2] - 1.37) / .05)) + v3(-.02, 0, .1) * smooth((q[2] - 1.37) / .05)
        o -= t * np.dot(o, t)
        o /= np.linalg.norm(o)
        s = np.cross(t, o)
        near = np.argsort(np.sum((src - q) ** 2, 1))[:3] if nearest else []
        w = {}
        for i in near:
            for j, x in m.w[i].items():
                if j[:3] in ("arm", "cla"):
                    j = "chest" if j[:3] == "arm" else j
                w[j] = w.get(j, 0) + x / 3
        if not nearest:
            w = torso_w(q[2])
        c = q + o * lift
        rings.append(m.ring([c - s * wide, c - s * wide + o * thick, c + s * wide + o * thick, c + s * wide], w))
    for k in range(n):
        a, b = rings[k], rings[(k + 1) % n]
        ref = sum(m.v[i] for i in a + b) / 8 
        for i in range(3):
            m.face([a[i], a[i + 1], b[i + 1], b[i]], STRAP, ref)


def pouch(m, n):
    w = {"pouch": 1}
    rows = [(.868, .016, .034), (.876, .024, .048), (.905, .029, .055), (.935, .030, .056), (.958, .029, .055), (.968, .029, .055),
            (.990, .024, .050), (1.000, .014, .038)]
    rings = []
    for z, a, b in rows:
        pts = []
        for k in range(n):
            t = 2 * math.pi * k / n
            f = lambda q: math.copysign(abs(q) ** .72, q)
            pts.append(v3(.229 + a * f(math.cos(t)), .021 + b * f(math.sin(t)), z))
        rings.append(pts)
    cs = [STRAP] * 4 + [BRASS] + [STRAP] * 2
    m.loft(rings, w, cs, cap0=v3(.229, .021, .866), cap1=v3(.229, .021, 1.002))


def build_pc():
    m = Mesh()
    coat_pc(m)
    strap(m, 42, .003)
    front_pc(m)
    pouch(m, 12)
    v0, f0 = len(m.v), len(m.f)
    arm_pc(m)
    legs_pc(m, 14, [.925, .880, .820, .740, .650, .580, .545, .522, .500, .478, .455, .420, .345], 14, BOOT_RINGS)
    m.mirror(v0, f0)
    head_pc(m)
    cols = list(range(-170, 190, 10))
    hair(m, cols, [0, .16, .36, .56, .74, .88, .96], 6, locks=LOCKS + NAPE)
    return m


# --------------------------------------------------------- console models

def build_low(tier):
    """The same character from the same tables, with the console's rings."""
    n64 = tier == "n64"
    m = Mesh()
    # Coat: body, then the skirt; on the N64 the skirt is two rigid halves.
    half = [24, 70, 115, 180] if n64 else [24, 31, 62, 95, 135, 180]
    cols = [-a for a in half] + half[-2::-1]
    top = [1.440, 1.396, 1.265, .985] if n64 else [1.440, 1.415, 1.380, 1.300, 1.200, 1.062]
    skirt = [1.085, .470] if n64 else [1.062, .860, .670, .470]
    edge = 0 if n64 else 1
    cw = lambda a: (lambda p: coat_w(a, p[2]))
    g = [[m.vert(coat_point(a, z, (.012 if z < 1.1 else .008) if n64 else 0), torso_w(z) if n64 or z < 1.25 or abs(a) not in (62, 95) else
                 mix(torso_w(z), {"arm_l" if a > 0 else "arm_r": 1}, .25)) for a in cols] for z in top]
    for r in range(len(top) - 1):
        for c in range(len(cols) - 1):
            col = AMBER if not n64 and c in (0, len(cols) - 2) else COAT
            m.face([g[r][c], g[r][c + 1], g[r + 1][c + 1], g[r + 1][c]], col, v3(0, .01, top[r]))
    for sgn in (1, -1):
        hs = [a * sgn for a in half]
        for inside in (False, True):
            if inside and n64:
                hs2 = [115 * sgn, 180 * sgn]
            else:
                hs2 = hs
            wfn = (lambda a: {"coat_l" if sgn > 0 else "coat_r": 1}) if n64 else None
            lift = (-.008 if inside else 0) + (.020 if n64 else .004)
            gg = [[m.vert(coat_point(a, z, lift), wfn(a) if n64 else coat_w(a, z)) for a in hs2] for z in skirt]
            for r in range(len(skirt) - 1):
                for c in range(len(hs2) - 1):
                    col = LINING if inside else AMBER if c == 0 and not n64 else COAT
                    m.face([gg[r][c], gg[r][c + 1], gg[r + 1][c + 1], gg[r + 1][c]], col, v3(0, .01, skirt[r]), inside)
    if n64:  # an amber edge that stands off the coat
        for sgn in (1, -1):
            w = {"coat_l" if sgn > 0 else "coat_r": 1}
            for z0, z1, ww in ((1.396, 1.062, {"chest": 1}), (1.062, .470, w)):
                m.face(m.ring([coat_point(a * sgn, z, .022) for a, z in ((22, z0), (30, z0), (30, z1), (22, z1))], ww), AMBER, v3(0, 0, .8))
    # Shirt, belt, trousers in the opening.
    arc = [-48, 0, 48] if n64 else [-50, -25, 0, 25, 50]
    rows = ([(.86, .150, .100), (1.028, .143, .102), (1.030, .139, .098), (1.300, .150, .104), (1.440, .062, .060)] if n64 else
            [(.85, .150, .100), (1.012, .143, .100), (1.046, .139, .098), (1.300, .152, .106), (1.390, .124, .087), (1.440, .062, .060)])
    ids = [m.ring([v3(a * math.sin(math.radians(t)), -b * math.cos(math.radians(t)), z) for t in arc], lambda p: torso_w(p[2])) for z, a, b in rows]
    for k, (p, q) in enumerate(zip(ids, ids[1:])):
        m.bridge(p, q, TROUSERS if k == 0 else STRAP if k == 1 else SHIRT, closed=False, ref=v3(0, .05, 1.1))
    # Neckerchief: a collar and its tail.
    k = 4 if n64 else 8
    neck = [(1.425, .088, .078), (1.470, .070, .066)] if n64 else [(1.420, .090, .080), (1.450, .078, .072), (1.474, .062, .060)]
    m.loft([ellipse(v3(0, .008, z), v3(1, 0, 0), Y, a, b, k, math.pi / k) for z, a, b in neck], {"chest": 1}, AMBER)
    m.face(m.ring([v3(-.026, -.092, 1.425), v3(.026, -.092, 1.425), v3(.004, -.118, 1.335)], {"chest": 1}), AMBER, v3(0, .1, 1.40))
    if not n64:
        cc = [-60, -100, -140, 180, 140, 100, 60]
        a, b = (m.ring([v3(r * math.sin(math.radians(t)), .018 - (r - .003) * math.cos(math.radians(t)), z) for t in cc], {"chest": 1})
                for r, z in ((.100, 1.425), (.086, 1.480)))
        m.bridge(a, b, COAT, closed=False, ref=v3(0, .018, 1.45))
        strap(m, 12, .006, nearest=False)
        pouch_rows = [(.870, .025, .050), (.985, .028, .052)]
    else:
        pouch_rows = [(.870, .026, .050), (.990, .026, .050)]
        # The strap in the front only, one ribbon; the back's is another.
        for path in (((-50, 1.40), (8, 1.190), (45, 1.075)), ((-120, 1.40), (180, 1.20), (125, 1.045))):
            pts = [coat_point(a, z, .040) for a, z in path]
            up = v3(0, 0, .028)
            r0, r1 = m.ring([p + up for p in pts], {"chest": 1}), m.ring([p - up for p in pts], {"chest": 1})
            m.bridge(r0, r1, STRAP, closed=False, ref=v3(0, .01, 1.2))
    square = lambda z, a, b: [v3(.226 + a * x, .021 + b * y, z) for x, y in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    m.loft([square(*r) for r in pouch_rows], {"hips": 1}, STRAP, closed=False, cap1=None if n64 else v3(.226, .021, pouch_rows[-1][0] + .008))

    v0, f0 = len(m.v), len(m.f)
    ns, nf = (5, 4) if n64 else (7, 6)
    across = lambda x, a, b, n, ph=0.0: ellipse(on_arm(x), N, Y, a, b, n, ph)
    sl = [(.180, .048, .060), (.338, .058, .062)] if n64 else [(.166, .042, .054), (.206, .062, .070), (.255, .060, .066), (.325, .056, .060)]
    # The top is cut on a slant, so that the lowered arm has a shoulder and not a flat end.
    cut = lambda ps, x, k: [p + D * k * float(np.dot(p - on_arm(x), N)) for p in ps]
    m.loft([cut(across(*r, ns), r[0], .85 if i == 0 else .35 if i == 1 and not n64 else 0) for i, r in enumerate(sl)], {"arm_l": 1} if n64 else arm_w, COAT)
    cuff = [(.326, .066, .070), (.364, .046, .050)] if n64 else [(.326, .064, .068), (.362, .064, .068)]
    c1 = m.loft([across(*r, ns) for r in cuff], {"arm_l": 1} if n64 else arm_w, AMBER)
    if not n64:
        m.loft([across(.326, .050, .054, ns), across(*cuff[0], ns)], arm_w, AMBER)
    if not n64:
        m.cap(c1[-1], on_arm(.350), arm_w, AMBER_D, on_arm(.30))
    fr = [(.350, .038, .040), (.555, .026, .024)] if n64 else [(.345, .038, .040), (.366, .039, .041), (.386, .039, .041), (.425, .040, .039), (.555, .026, .022)]
    hd = [(.600, .017, .041), (.667, .012, .031)] if n64 else [(.582, .020, .036), (.612, .018, .041), (.668, .011, .031)]
    fw = {"fore_l": 1} if n64 else (lambda p: fore_w(p) if np.dot(p - on_arm(.620), D) < 0 else mix({"hand_l": 1}, {"mid11_l"[:4] + "_l": 1}, .9))
    m.loft([across(*r, nf) for r in fr + hd], fw, SKIN, cap1=on_arm(.690))
    tube(m, [(v3(.578, -.024, 1.000), .015, .014), *([] if n64 else [(v3(.594, -.052, .976), .012, .010)]), (v3(.606, -.068, .944), 0, 0)],
         {"fore_l": 1} if n64 else {"hand_l": 1}, SKIN, 3 if n64 else 4, side=N)
    # Legs.
    zs = [.90, .50] if n64 else [.92, .72, .55, .50, .45, .35]
    nl = 5 if n64 else 6
    rings = []
    for z in zs:
        r0, r1, y = table(TROUSER, z)
        rings.append(ellipse(v3(np.interp(z, [.33, .5, .76, .93], [.103, .100, .095, .092]), y, z), v3(1, 0, 0), Y, r0, r1, nl, math.pi / 2))
    m.loft(rings, {"thi_l": 1} if n64 else leg_w, TROUSERS)
    if n64:
        r0, r1, y = table(TROUSER, .5)
        m.loft([ellipse(v3(.100, -.003, .545), v3(1, 0, 0), Y, r0 * .85, r1 * .85, 5, math.pi / 2), ellipse(v3(.103, .010, .36), v3(1, 0, 0), Y, .054, .06, 5, math.pi / 2)],
               {"shi_l": 1}, TROUSERS)
        rr = [((-.064, .378), (.084, .378), .069), ((-.046, .120), (.084, .110), .050), ((-.090, .078), (.086, .000), .050), ((-.178, .034), (-.130, .000), .046)]
        boot_low(m, 5, rr, {"shi_l": 1})
    else:
        boot_low(m, 6, [BOOT_RINGS[i] for i in (0, 4, 6, 9, 12)], foot_w)
    m.mirror(v0, f0)
    head_low(m, n64)
    return m


def boot_low(m, n, rings, w):
    ids = []
    for (fy, fz), (by, bz), hw in rings:
        f, b = v3(0, fy, fz), v3(0, by, bz)
        c, h = (f + b) / 2, (f - b) / 2
        x = .103 + .017 * smooth((.10 - c[1]) / .25) * smooth((.12 - c[2]) / .06)
        pts = [c + h * math.cos(t) * 1.04 + v3(x + hw * math.sin(t), 0, 0) for t in (2 * math.pi * (k + .5) / n for k in range(n))]
        ids.append(m.ring([p * v3(1, 1, 1) if p[2] > 0 else p * v3(1, 1, 0) for p in pts], w))
    for a, b in zip(ids, ids[1:]):
        m.bridge(a, b, BOOT)
    m.face(ids[-1], BOOT, v3(.11, -.05, .03))


def head_low(m, n64):
    side = [12, 20, 35, 46, 88, 142] if n64 else [0, 11, 20, 35, 46, 70, 100, 145]
    cols = [-a for a in side[::-1]] + [a for a in side if a or not n64][(0 if n64 else 1):]
    rows = [1.504, 1.545, 1.600, 1.630, 1.692] if n64 else [1.504, 1.522, 1.541, 1.548, 1.566, 1.581, 1.600, 1.630, 1.692]
    jw = lambda a, z: {"head": 1} if n64 else jaw_w(a, z - .002)
    g = [[m.vert(head_point(a, z, not n64), jw(a, z)) for a in cols] for z in rows]
    for r in range(len(rows) - 1):
        for c in range(len(cols) - 1):
            a0, a1 = sorted((abs(cols[c]), abs(cols[c + 1])))
            z = (rows[r] + rows[r + 1]) / 2
            same = cols[c] * cols[c + 1] >= 0
            col = SKIN
            if same and 1.600 < z < 1.630:
                col = (54, 82, 72) if (a0, a1) == (20, 35) else WHITE if 13 <= a1 <= 46 and a0 >= 11 else SKIN
            if not n64 and 1.541 < z < 1.548 and a1 <= 20:
                col = (150, 72, 62)
            m.face([g[r][c], g[r][c + 1], g[r + 1][c + 1], g[r + 1][c]], col, v3(0, .01, 1.60))
    # Under the jaw to the neck.
    neck = m.ring([v3(.048 * math.sin(math.radians(a)), .012 - .050 * math.cos(math.radians(a)), 1.488) for a in cols], {"head": 1})
    base = m.ring([v3(.050 * math.sin(math.radians(a)), .012 - .052 * math.cos(math.radians(a)), 1.440) for a in cols], {"head": 1} if n64 else {"chest": 1})
    m.bridge(g[0], neck, SKIN_D, ref=v3(0, .012, 1.60))
    if n64:
        neck2 = [neck[i] for i in (0, 4, 7, 11)]
        m.bridge(neck2, [base[i] for i in (0, 4, 7, 11)], SKIN, ref=v3(0, .03, 1.46))
    else:
        m.bridge(neck, base, SKIN, ref=v3(0, .03, 1.46))
    # The back of the skull, under the hair: what a camera behind sees up to.
    b = [(g[r][-1], g[r][0]) for r in ((0, 2) if n64 else (0, 4, 6))]
    for (p, q), (s, t) in zip(b, b[1:]):
        m.face([p, q, t, s], SKIN_D, v3(0, -.05, 1.56))
    if n64:
        w = {"head": 1}
        tip, wing = v3(0, -.136, 1.580), (v3(-.014, -.103, 1.572), v3(.014, -.103, 1.572), v3(0, -.106, 1.622))
        a, b, c, d = m.vert(tip, w), m.vert(wing[0], w), m.vert(wing[1], w), m.vert(wing[2], w)
        for t, cl in (((a, b, d), SKIN), ((a, c, d), SKIN), ((a, b, c), SKIN_D)):
            m.face(t, cl, v3(0, -.09, 1.595))
        m.face(m.ring([v3(-.022, -.108, 1.548), v3(.022, -.108, 1.548), v3(.016, -.108, 1.541), v3(-.016, -.108, 1.541)], w), (150, 72, 62), v3(0, 0, 1.545))
    for s in (1, -1):
        n = "_l" if s > 0 else "_r"
        w = {"head": 1} if n64 else {"browin" + n: 1}
        pts = [(.018, 1.645), (.018, 1.654), (.072, 1.655), (.072, 1.649)]
        m.face(m.ring([face_at(x, z, .008 if n64 else .005, False) * v3(s, 1, 1) for x, z in pts], w), HAIR_D, v3(0, 0, 1.65))
        if not n64:  # a lid folded up behind the brow: it turns down over the eye
            hid = [[(EYE_C + rx(-105) @ (eye_surface(u, v, .009) - EYE_C)) * v3(s, 1, 1) for u in (-.026, 0, .026)] for v in (.015, 0, -.015)]
            ids = [m.ring(r, {"lid" + n: 1}) for r in hid]
            for a, b in zip(ids, ids[1:]):
                m.bridge(a, b, SKIN_D, closed=False, ref=EYE_C * v3(s, 1, 1))
            tube(m, [(v3(s * .094, .012, 1.566), .010, .006), (v3(s * .106, .020, 1.606), .019, .008), (v3(s * .101, .024, 1.640), 0, 0)],
                 {"head": 1}, SKIN, 5, cap0=False)
    if n64:
        hair(m, [-145, -90, -35, 0, 35, 90, 145], [0, .55, .9], 3, jag=0, locks=LOW_LOCKS, under=False)
    else:
        hair(m, [-160, -130, -105, -80, -50, -17, 17, 50, 80, 105, 130, 160], [0, .30, .62, .88], 3, jag=.006, locks=MID_LOCKS)


MID_LOCKS = [(c, [r[0], r[1], r[-1]]) for c, r in LOCKS[:6]] + [(c, [r[0], *r[1:-1:2], r[-1]]) for c, r in LOCKS[6:]]
LOW_LOCKS = [(HAIR, [LOCKS[i][1][0], LOCKS[i][1][3]]) for i in (1, 3, 4)] + [(LOCKS[i][0], [LOCKS[i][1][0], LOCKS[i][1][2], LOCKS[i][1][-1]]) for i in (6, 7)]


# ------------------------------------------------------------------ clips

L_THIGH, L_SHIN = float(np.linalg.norm((KNEE - HIP)[1:])), float(np.linalg.norm((ANKLE - KNEE)[1:]))


def leg_ik(hip, ankle, pitch):
    """Rotations about X (degrees) of thigh, shin, foot for an ankle target."""
    d = (ankle - hip)[1:]
    dist = min(float(np.linalg.norm(d)), (L_THIGH + L_SHIN) * .9995)
    k = math.acos((L_THIGH**2 + dist**2 - L_SHIN**2) / (2 * L_THIGH * dist))
    base = math.atan2(-d[0], -d[1])                 # forward (-Y) angle of the line hip-ankle
    fwd = base + k
    knee = (-L_THIGH * math.sin(fwd), -L_THIGH * math.cos(fwd))
    s = (d[0] * dist / np.linalg.norm(d) - knee[0], d[1] * dist / np.linalg.norm(d) - knee[1])
    shin = math.atan2(-s[0], -s[1])
    rest_t = math.atan2(-(KNEE - HIP)[1], -(KNEE - HIP)[2])
    rest_s = math.atan2(-(ANKLE - KNEE)[1], -(ANKLE - KNEE)[2])
    th, sh = -math.degrees(fwd - rest_t), -math.degrees(shin - rest_s)
    return th, sh - th, pitch - sh


def pose_of(p):
    """The local rotations and offsets of a pose given as plain numbers."""
    g = lambda k, d=0.0: p.get(k, d)
    R, T = {}, {}
    hip = v3(g("hx"), g("hy"), g("hz"))
    T["hips"] = hip
    R["hips"] = rz(g("hyaw")) @ rx(g("hpitch")) @ ry(g("hroll"))
    R["spine"] = rz(g("syaw") / 2) @ rx(g("sp") / 2) @ ry(g("sroll") / 2)
    R["chest"] = rz(g("syaw") / 2) @ rx(g("sp") / 2) @ ry(g("sroll") / 2)
    R["neck"] = rz(g("nyaw") / 2) @ rx(g("np") / 2)
    R["head"] = rz(g("nyaw") / 2) @ rx(g("np") / 2)
    R["jaw"] = rx(g("jaw"))
    T["lip_up"], T["lip_lo"] = v3(0, 0, g("lipup")), v3(0, 0, g("liplo"))
    for s, M in (("l", np.eye(3)), ("r", S)):
        q = lambda k, d=0.0: p.get(k + s, p.get(k, d))
        put = lambda n, r: R.__setitem__(n + "_" + s, M @ r @ M)
        T["corner_" + s] = M @ v3(g("cx"), 0, g("cz"))
        put("eye", rx(g("eyep")) @ rz(g("eyey") * M[0, 0]))
        put("lidh", rot(EYE_X, 27 * q("blink")))
        put("lid", rot(EYE_X, LID * q("blink")))
        put("lidlo", rot(EYE_X, -11 * q("blink")))
        T["browin_" + s] = M @ v3(-.004 * g("frown"), 0, -.007 * g("frown") + g("browz"))
        T["browout_" + s] = M @ v3(0, 0, .002 * g("frown") + g("browz"))
        put("clav", ry(-q("shrug")))
        arm = rx(-q("swing")) @ rz(q("armz")) @ ry(q("down", 33)) @ rot(D, q("twist"))
        half = rx(-q("swing") / 2) @ rz(q("armz") / 2) @ ry(q("down", 33) / 2)
        put("arm", arm)
        put("armh", half)
        put("fore", rot(N, -q("elbow", 14)) @ rot(D, q("roll") * .5))
        put("elbh", rot(N, -q("elbow", 14) / 2) @ rot(D, q("roll") * .1))
        w = lambda k: rot(Y, q("wrist") * k) @ rot(N, q("wdev") * k) @ rot(D, q("roll") * .5 * k)
        put("hand", w(1))
        put("wrih", w(.5))
        c = q("curl", 16)
        for i, (n, *_ ) in enumerate(FINGERS):
            put(n + "1", rot(Y, c * (.8 + .15 * i)) @ rot(N, (1.5 - i) * -q("spread", 4)))
            put(n + "2", rot(Y, c * 1.3))
        put("thu1", rot(Y, c * .4) @ rot(N, q("thin", 16)) @ rot(D, q("thumb")))
        put("thu2", rot(Y, c * .8))
    # Legs: ankle targets in the character's space, y and z off the rest pose.
    pelvis = JOINTS["hips"][1] + hip
    for s, M in (("l", np.eye(3)), ("r", S)):
        q = lambda k, d=0.0: p.get(k + s, p.get(k, d))
        h = pelvis + R["hips"] @ (M @ HIP - JOINTS["hips"][1])
        ank = M @ ANKLE + v3(0, q("fy"), q("fz"))
        th, sh, ft = leg_ik(h, ank, q("fp"))
        out = rz(q("splay")) if s == "l" else rz(-q("splay"))
        R["thi_" + s] = R["hips"].T @ rx(th) @ out
        u = R["thi_" + s]
        R["thih_" + s] = R["hips"].T @ rx(th / 2)
        R["shi_" + s], R["kneh_" + s] = rx(sh), rx(sh / 2)
        R["foot_" + s] = out.T @ rx(ft)
        R["toe_" + s] = rx(-max(0.0, q("fp")))
        R["coat_" + s] = R["hips"].T @ rx(th * g("coatk", .55))
    R["pouch"] = rx(g("pouch"))
    return R, T


def fk(R, T):
    out = {}
    for n, (par, p) in JOINTS.items():
        r, off = R.get(n, np.eye(3)), T.get(n, np.zeros(3))
        if par is None:
            out[n] = (r, p + off)
        else:
            pr, pt = out[par]
            out[n] = (pr @ r, pt + pr @ (p - JOINTS[par][1] + off))
    return out


def leg_cloud(world):
    """Points on the skin of the legs, to hold the coat off them."""
    pts = []
    for s, M in (("l", np.eye(3)), ("r", S)):
        for bone, a, b, ra, rb in (("thi", HIP, KNEE, .090, .062), ("shi", KNEE, ANKLE, .062, .066)):
            r, t = world[f"{bone}_{s}"]
            o = JOINTS[f"{bone}_{s}"][1]
            for k in np.linspace(0.02, 1, 12):
                c, rad = M @ (a + (b - a) * k), ra + (rb - ra) * k
                for f in range(12):
                    q = c + v3(math.sin(f * math.pi / 6), math.cos(f * math.pi / 6), 0) * rad
                    pts.append(t + r @ (q - o))
    return np.array(pts)


def drape(frames, blow, most=180):
    """Swing each of the coat's chains out until it clears the legs."""
    n = len(frames)
    need = {}
    for i, a in enumerate(CHAINS):
        for s in "lr":
            az = math.radians(SWAY[i] if s == "l" else -SWAY[i])
            o, tan = v3(math.sin(az), -math.cos(az), 0), v3(math.cos(az), math.sin(az), 0)
            pa, pb = JOINTS[f"sk{i}a_{s}"][1], JOINTS[f"sk{i}b_{s}"][1]
            end = coat_point(a if s == "l" else -a, .470)
            ang = lambda p, q: math.degrees(math.atan2(np.dot(q - p, o), p[2] - q[2]))
            ra, rb, la = ang(pa, pb), ang(pb, end), np.linalg.norm(pb - pa)
            A, B = [], []
            for R, T, _ in frames:
                w = fk(R, T)
                hr, ht = w["hips"]
                c = (leg_cloud(w) - ht) @ hr + JOINTS["hips"][1]      # in the pelvis' space
                lat = np.abs((c - pa) @ tan) < .075

                def least(p0, rest, near, far):
                    d = c - p0
                    out, down, r = d @ o + .010, -d[:, 2], np.hypot(d @ o, d[:, 2])
                    ok = lat & (r > near) & (r < far) & (out > -.02) & (down > -.12)
                    if not ok.any():
                        return rest
                    return max(rest, float(np.degrees(np.arctan2(out[ok], down[ok])).max()))
                ga = min(least(pa, ra, .06, la * 1.05), 96)
                g = math.radians(ga)
                knee = pa + (o * math.sin(g) - v3(0, 0, math.cos(g))) * la
                gb = min(least(knee, min(rb, ga), .05, .30), 100)
                A.append(ga - ra)
                B.append(gb - rb)
            need[(i, s)] = (np.array(A), np.array(B))
    k = np.array([1, 2, 3, 2, 1.0]) / 9
    for i in range(4):
        for s in "lr":
            out = []
            for x in need[(i, s)]:
                hi = np.max([np.roll(x, d) for d in (-1, 0, 1)], 0) if n > 3 else x
                out.append(sum(np.roll(hi, d) * w for d, w in zip(range(-2, 3), k)))
            for f, (R, T, t) in enumerate(frames):
                az = SWAY[i] if s == "l" else -SWAY[i]
                axis = v3(math.cos(math.radians(az)), math.sin(math.radians(az)), 0)
                extra = blow(i, s, t)
                a, b = min(out[0][f] + extra, most), out[1][f] + extra * 1.6
                R[f"sk{i}a_{s}"] = rot(axis, -a)
                R[f"sk{i}b_{s}"] = rot(axis, a - b)


def stride(ph, stance, travel, lead, lift, strike, off):
    """A foot of an in-place gait at phase ph: planted, it goes back at one speed."""
    front = -lead
    ball, heel = v3(0, BALL, -.090), v3(0, .062, -.090)

    def planted(u):
        y = front + travel * u
        p = strike * (1 - smooth(u / .18)) if u < .18 else off * smooth((u - .55) / .45)
        piv = heel if p < 0 else ball
        a = piv - rx(p) @ piv
        return y + a[1], a[2], p
    if ph < stance:
        return planted(ph / stance)
    u = (ph - stance) / (1 - stance)
    y0, z0, p0 = planted(1.0)
    y1, z1, p1 = planted(0.0)
    # Leaves the ground, and comes down to it, at the ground's own speed.
    e, v = smooth(u), travel * (1 - stance) / stance
    y = y0 + (y1 - y0) * e + v * (u - 3 * u * u + 2 * u**3)
    return y, z0 * (1 - e) + z1 * e + lift * math.sin(math.pi * u) ** .8, p0 + (p1 - p0) * smooth(u * 1.1)


def ease(keys, t):
    """Numbers eased between keyed poses [(time, {..})]; the last closes the loop."""
    for (t0, a), (t1, b) in zip(keys, keys[1:]):
        if t0 <= t <= t1:
            k = smooth((t - t0) / (t1 - t0))
            return {n: a.get(n, b.get(n)) * (1 - k) + b.get(n, a.get(n)) * k for n in {**a, **b}}
    return dict(keys[-1][1])


def pulse(t, at, wide):
    return max(0.0, 1 - abs(t - at) / wide)


BALL = -.103      # where the heel-up foot turns, from the ankle (a foot with no toe joint: its tip)
LID = 54          # degrees the upper lid turns to close (the 3DS's hidden lid: 105)
STAND = {"down": 34, "elbow": 14, "swing": 1, "curl": 23, "spread": 1, "hz": -.006, "splay": 3}
WALK_SPEED, RUN_SPEED = 1.05, 2.7


def clip_idle(t):
    b = math.sin(2 * math.pi * t / 3)
    p = dict(STAND, sp=.8 * b, shrug=.8 * b, hz=-.007 - .002 * b, elbow=14 + 1.5 * b, np=-.6 * b, nyaw=2.5 * math.sin(2 * math.pi * t / 3 + 1) - 2.1)
    p["blink"] = min(1, 1.6 * pulse(t, 1.65, .14))
    return p


def gait(t, T, stance, speed, lead, lift, strike, off, base):
    p = dict(base)
    ph = t / T
    c = math.cos(2 * math.pi * ph)
    for s, o in (("l", 0), ("r", .5)):
        y, z, f = stride((ph + o) % 1, stance, speed * stance * T, lead, lift, strike, off)
        p["fy" + s], p["fz" + s], p["fp" + s] = y, z, f
    return p, ph, c


def clip_walk(t):
    p, ph, c = gait(t, 1.0, .60, WALK_SPEED, .315, .055, -16, 38, {"down": 38, "curl": 27, "spread": 1, "splay": 2})
    p.update(hz=-.044 - .012 * math.cos(4 * math.pi * ph), hyaw=-5 * c, syaw=11 * c, nyaw=-6 * c, hroll=2.5 * math.sin(2 * math.pi * ph), sroll=-2.5 * math.sin(2 * math.pi * ph),
             sp=3, np=-2, swingl=-20 * c + 2, swingr=20 * c + 2, elbowl=22 - 9 * c, elbowr=22 + 9 * c, hx=.012 * math.sin(2 * math.pi * ph), pouch=4 * c)
    return p


def clip_run(t):
    p, ph, c = gait(t, .7, .36, RUN_SPEED, .27, .20, -6, 48, {"down": 36, "curl": 48, "splay": 0, "armz": -8})
    c = math.cos(2 * math.pi * (ph - .06))
    p.update(hz=-.060 - .030 * math.cos(4 * math.pi * (ph - .18)), hyaw=-8 * c, syaw=18 * c, nyaw=-10 * c, hpitch=7, sp=9, np=-12,
             swingl=-42 * c + 2, swingr=42 * c + 2, elbowl=84 - 14 * c, elbowr=84 + 14 * c, pouch=12 * c)
    return p


REACH = [  # opens with the elbow bent (the frame `scene shot` can draw), lifts to the lamp, comes back
    (0.0, dict(STAND, swingl=48, downl=26, elbowl=96, wristl=-4, curll=24, sp=2, np=-6, shrugl=2, nyaw=6)),
    (0.8, dict(STAND, swingl=128, downl=30, elbowl=16, wristl=-10, curll=8, sp=-6, np=-20, shrugl=14, nyaw=10, hz=-.004)),
    (1.3, dict(STAND, swingl=130, downl=30, elbowl=13, wristl=-6, curll=46, sp=-6, np=-21, shrugl=14, nyaw=10, hz=-.004)),
    (2.0, dict(STAND, swingl=48, downl=26, elbowl=96, wristl=-4, curll=24, sp=2, np=-6, shrugl=2, nyaw=6)),
]


def clip_reach(t):
    p = ease(REACH, t)
    p["blink"] = min(1, 1.6 * pulse(t, 1.55, .14))
    return p


def clip_sit(t):
    b = math.sin(2 * math.pi * t / 3)
    return dict(hz=-.390 + .001 * b, hy=.02, hpitch=-6, sp=8 + .8 * b, np=4 - .6 * b, down=41, swing=6, elbow=62, roll=81, armz=-20, curl=12, wrist=-22,
                fy=-.415, splay=10, coatk=.60, shrug=.8 * b, blink=min(1, 1.6 * pulse(t, 2.0, .14)))


def clip_blink(t):
    return dict(STAND, blink=min(1, 1.7 * pulse(t, .20, .20)))


def clip_speak(t):
    o = max(0, math.sin(2 * math.pi * t / .5)) * (.6 + .4 * math.sin(2 * math.pi * t / 1.0 + 1))
    n = .5 - .5 * math.cos(2 * math.pi * t)
    return dict(STAND, jaw=9 * o, lipup=.0015 * o, cx=-.004 * n * o, browz=.003 * n, np=-2 * n)


def clip_frown(t):
    k = smooth(t / .3) if t < .7 else 1 - smooth((t - .7) / .3)
    return dict(STAND, frown=k, cz=-.006 * k, cx=-.001 * k, blink=.18 * k, np=3 * k)


CLIPS = {"idle": (3.0, clip_idle, None), "walk": (1.0, clip_walk, lambda i, s, t: (0, 0, 2, 4)[i] * (1 + math.sin(4 * math.pi * t))),
         "run": (.7, clip_run, lambda i, s, t: (0, 1, 3, 6)[i] + 3 * math.sin(4 * math.pi * t / .7)),
         "reach": (2.0, clip_reach, None), "sit": (3.0, clip_sit, None),
         "blink": (.5, clip_blink, None), "speak": (2.0, clip_speak, None), "frown": (1.0, clip_frown, None)}


# ---------------------------------------------------------------- Blender

def to_linear(c):
    c = c / 255
    return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4


def quat(r):
    from mathutils import Matrix
    return Matrix([list(x) for x in r]).to_quaternion()


def write(tier, m, clips):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    sc.render.fps = FPS
    me = bpy.data.meshes.new("body")
    me.from_pydata([tuple(p) for p in m.v], [], m.f)
    ca = me.color_attributes.new("Color", "FLOAT_COLOR", "CORNER")
    for poly, c in zip(me.polygons, m.c):
        for k, li in enumerate(poly.loop_indices):
            ca.data[li].color = [to_linear(x) for x in (c[k] if isinstance(c, list) else c)] + [1.0]
    me.color_attributes.active_color = ca
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    me.set_sharp_from_angle(angle=math.radians(72))
    ob = bpy.data.objects.new("body", me)
    sc.collection.objects.link(ob)
    keep = [n for n in JOINTS if n in KEEP[tier]]
    par = {}
    for n in keep:
        q = JOINTS[n][0]
        while q is not None and q not in keep:
            q = JOINTS[q][0]
        par[n] = q
    if tier == "n64":
        for n in keep:
            if par[n] is None and n != "chest":
                par[n] = "chest"
    groups = {n: ob.vertex_groups.new(name=n) for n in keep}
    for i, w in enumerate(m.w):
        for n, k in collapse(w, tier).items():
            groups[n].add([i], k, "REPLACE")
    ad = bpy.data.armatures.new("rig")
    arm = bpy.data.objects.new("lamplighter", ad)
    sc.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="EDIT")
    for n in keep:
        b = ad.edit_bones.new(n)
        b.head = JOINTS[n][1]
        b.tail = JOINTS[n][1] + Y * .05
        b.roll = 0
    for n in keep:
        if par[n]:
            ad.edit_bones[n].parent = ad.edit_bones[par[n]]
    bpy.ops.object.mode_set(mode="OBJECT")
    ob.parent = arm
    ob.modifiers.new("rig", "ARMATURE").object = arm
    arm.animation_data_create()
    for name, frames in clips.items():
        act = bpy.data.actions.new(name)
        arm.animation_data.action = act
        for f, (R, T) in enumerate(frames):
            w = fk(R, T)
            for n in keep:
                pb = arm.pose.bones[n]
                pb.rotation_mode = "QUATERNION"
                r, t = w[n]
                if par[n]:
                    pr, pt = w[par[n]]
                    r, t = pr.T @ r, pr.T @ (t - pt) - (JOINTS[n][1] - JOINTS[par[n]][1])
                else:
                    t = t - JOINTS[n][1]
                q = quat(r)
                if f and q.dot(pb.rotation_quaternion) < 0:
                    q.negate()
                pb.rotation_quaternion, pb.location = q, tuple(t)
                pb.keyframe_insert("rotation_quaternion", frame=f)
                pb.keyframe_insert("location", frame=f)
        tr = arm.animation_data.nla_tracks.new()
        tr.name = name
        st = tr.strips.new(name, 0, act)
        st.name = name
        arm.animation_data.action = None
        tr.mute = True
    for pb in arm.pose.bones:
        pb.rotation_quaternion, pb.location = (1, 0, 0, 0), (0, 0, 0)
    ns = {"REPO": ROOT}
    exec(open(os.path.join(HERE, "trino_export.py"), encoding="utf-8").read(), ns)
    path = os.path.join(OUT, "lamplighter" + ("" if tier == "pc" else "_" + tier) + ".glb")
    ns["export_glb"](["lamplighter"], path)
    return path, len(keep)


SOLE = [v3(.106, .076, .003), v3(.106, .020, 0), v3(.118, -.090, 0), v3(.120, -.140, .001), v3(.121, -.172, .012)]


def stand(tier, R, T):
    """Lift the body by what this tier's boot, with the joints it has, would sink."""
    w, low = fk(R, T), 1.0
    for s, M in (("l", np.eye(3)), ("r", S)):
        for p in SOLE:
            n = {"pc": "toe" if p[1] < -.085 else "foot", "3ds": "foot", "n64": "shi"}[tier] + "_" + s
            r, t = w[n]
            low = min(low, float((t + r @ (M @ p - JOINTS[n][1]))[2]))
    if low < 0:
        T["hips"] = T["hips"] - v3(0, 0, low)


def make_clips(tier):
    global LID, BALL, SWAY
    SWAY = [20, 62, 112, 160] if tier == "3ds" else CHAINS
    LID = 105 if tier == "3ds" else 54
    BALL = -.190 if tier == "3ds" else -.103
    out = {}
    for name, (length, fn, blow) in CLIPS.items():
        n = round(length * FPS)
        frames = [(*pose_of(fn(i / FPS)), i / FPS) for i in range(n)]
        for R, T, _ in frames:
            stand(tier, R, T)
        drape(frames, blow or (lambda i, s, t: 0.0), 42 if tier == "3ds" else 180)   # one joint a chain there: no knee in the cloth
        out[name] = [(R, T) for R, T, _ in frames] + [frames[0][:2]]
    return out


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    tiers = argv or ["pc", "3ds", "n64"]
    os.makedirs(OUT, exist_ok=True)
    for tier in tiers:
        clips = make_clips(tier)
        m = build_pc() if tier == "pc" else build_low(tier)
        path, joints = write(tier, m, clips if tier == "pc" else {k: v for k, v in clips.items() if tier == "3ds" or k in ("idle", "walk", "run", "reach", "sit")})
        print("LAMPLIGHTER " + json.dumps({"tier": tier, "tris": m.tris(), "joints": joints, "path": path}))


if __name__ == "__main__":
    main()
