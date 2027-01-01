# A base body made by code: hands, arms, legs, feet, torso and head with
# named loops, from a table of proportions (issue #394).
#
# Load: exec(open(r"<repo>/tools/blender/body_tools.py", encoding="utf-8").read(), ns)
#
#   t = ns["proportions"]("adult")                 # or child, heroic, chibi, slim; overrides by name
#   t = ns["proportions_from"](sheet_landmarks)    # heights and widths read off a model sheet
#   o = ns["body"](t, tier="full")                 # one closed mesh: "full" (PC, Web), "low" (3DS)
#   o = ns["part"]("hand", t, tier="full")         # one part alone, its borders open
#   p = ns["body_parts"](t)                        # "parts" (N64): closed rigid pieces, ends hidden
#
# IT IS A START, NOT A STYLE. Change the shape, keep the loops: two characters
# that look like the same doll are a failure of whoever used this.
#
# How it is built, so it can be extended:
# - Every tube is made of rings with the same count; a limb leaves the torso
#   through a hole of c x r faces whose border has 2(c + r) edges, which is
#   the limb's own count. So parts join with quads only, and the borders are a
#   contract (BORDERS): a hand made elsewhere fits if its wrist has 12.
# - A hole filled by rings (eyes, mouth) puts one 5-edge vertex at each corner
#   and nothing else: that is where the poles of a face are, never on a lid.
# - Three columns become one by the 4-quad pattern of `reduce3`, never by a
#   triangle, and two of them never share a vertex (that would be 6 edges).
# - Detail levels are the same description with other counts (TIERS), never a
#   decimated copy.
#
# Space: meters, Z up, facing -Y, the character's left at +X, arms 45 deg down.
# Pure arithmetic in a fixed order: the same table gives the same bytes.
import bpy, bmesh, json, math
import numpy as np

TIERS = {
    # around: torso, arm, leg; hole of the arm (columns, rows); strip between the legs
    "full": {"torso": 24, "arm": 12, "leg": 16, "hole": (3, 3), "strip": 5, "bend": 3, "fingers": True, "face": True},
    "low": {"torso": 12, "arm": 6, "leg": 8, "hole": (1, 2), "strip": 3, "bend": 2, "fingers": False, "face": False},
}
BORDERS = {t: {"neck": c["torso"], "shoulder": c["arm"], "wrist": c["arm"], "hip": c["leg"], "ankle": c["leg"]}
           for t, c in TIERS.items()}

# ---- the table of proportions ----------------------------------------------
# Landmarks of an adult of 1.76 m. Everything the parts read is here.
ADULT = {
    "landmarks": {
        "skull_top": [0.0, 0.010, 1.760], "brow": [0.0, -0.106, 1.650], "eye_l": [0.041, -0.090, 1.615],
        "nose_tip": [0.0, -0.127, 1.580], "mouth": [0.0, -0.108, 1.545], "chin": [0.0, -0.092, 1.500],
        "ear_l": [0.094, 0.010, 1.600], "neck_top": [0.0, 0.014, 1.500], "neck": [0.0, 0.012, 1.450],
        "shoulder_l": [0.168, 0.010, 1.386], "elbow_l": [0.366, 0.015, 1.188], "wrist_l": [0.543, 0.005, 1.011],
        "fingertip_l": [0.672, -0.004, 0.882], "armpit_l": [0.150, 0.008, 1.292], "chest": [0.0, 0.0, 1.270],
        "waist": [0.0, 0.0, 1.075], "hip_l": [0.090, 0.0, 0.930], "crotch": [0.0, 0.004, 0.845],
        "knee_l": [0.100, -0.005, 0.500], "calf_l": [0.103, 0.016, 0.350], "ankle_l": [0.106, 0.018, 0.090],
        "heel_l": [0.106, 0.066, 0.0], "ball_l": [0.114, -0.085, 0.0], "toe_l": [0.118, -0.150, 0.0],
    },
    # Torso sections: height, half width, half depth, center y, squareness.
    "torso": [[0.888, 0.166, 0.108, 0.010, 2.3], [0.935, 0.166, 0.112, 0.010, 2.3], [0.985, 0.156, 0.106, 0.005, 2.2],
              [1.030, 0.140, 0.095, 0.000, 2.1], [1.075, 0.130, 0.089, -0.002, 2.1], [1.120, 0.132, 0.091, -0.002, 2.1],
              [1.180, 0.143, 0.100, -0.002, 2.2], [1.238, 0.153, 0.108, 0.000, 2.3], [1.288, 0.158, 0.110, 0.003, 2.4],
              [1.325, 0.162, 0.106, 0.006, 2.4], [1.362, 0.162, 0.096, 0.008, 2.3], [1.398, 0.148, 0.083, 0.010, 2.2],
              [1.430, 0.100, 0.068, 0.012, 2.1], [1.458, 0.058, 0.056, 0.012, 2.0]],
    # Limb sections: share of the bone, radius across (arms: thickness; legs: x), radius in depth.
    # The first two of the arm are the shoulder's muscle: see `_arm`.
    "upper_arm": [[0.02, 0.046, 0.056], [0.18, 0.050, 0.057], [0.38, 0.049, 0.053], [0.62, 0.043, 0.046], [0.86, 0.039, 0.041]],
    "forearm": [[0.16, 0.040, 0.041], [0.36, 0.040, 0.039], [0.58, 0.034, 0.033], [0.78, 0.028, 0.027]],
    "elbow": [0.0375, 0.040], "wrist": [0.0205, 0.0265],
    "thigh": [[0.20, 0.077, 0.090], [0.42, 0.072, 0.080], [0.66, 0.061, 0.068], [0.87, 0.054, 0.059]],
    "shin": [[0.14, 0.050, 0.055], [0.33, 0.052, 0.060], [0.55, 0.045, 0.052], [0.80, 0.034, 0.039]],
    "knee": [0.051, 0.057], "ankle": [0.032, 0.040],
    "hand": {"length": 0.182, "width": 0.041, "thick": 0.0150, "finger": 0.0091},
    # Head sections: height as a share of chin..skull_top, half width, half depth, center y.
    "head": [[-0.02, 0.046, 0.064, -0.012], [0.07, 0.062, 0.082, -0.012], [0.17, 0.072, 0.092, -0.010], [0.30, 0.080, 0.099, -0.005],
             [0.44, 0.086, 0.102, -0.001], [0.58, 0.089, 0.105, 0.003], [0.74, 0.087, 0.105, 0.008], [0.88, 0.071, 0.087, 0.011],
             [1.00, 0.026, 0.032, 0.012]],
    "eye_radius": 0.0150, "eye_open": 1.0, "lips": 1.0,
}
# Builds: height in meters, how many heads tall, and multipliers.
BUILDS = {
    "adult": {}, "slim": {"height": 1.70, "heads": 7.0, "wide": 0.90, "limb": 0.86},
    "heroic": {"height": 1.92, "heads": 7.9, "wide": 1.16, "limb": 1.18, "shoulder": 1.12, "hand": 1.10},
    "child": {"height": 1.18, "heads": 5.1, "wide": 1.02, "limb": 1.04, "hand": 0.98, "legs": 0.95},
    "chibi": {"height": 1.05, "heads": 3.0, "wide": 1.12, "limb": 1.30, "hand": 1.18, "legs": 0.80},
}


def _copy(t):
    return json.loads(json.dumps(t))


def proportions(build="adult", **over):
    """The table of a named build. `over`: any key of a build (height, heads,
    wide, limb, shoulder, hand, legs), or a landmark by name = [x, y, z]."""
    b = dict(BUILDS[build])
    marks = {k: over.pop(k) for k in list(over) if k in ADULT["landmarks"]}
    b.update(over)
    t = _copy(ADULT)
    lm = t["landmarks"]
    chin0, top0 = lm["chin"][2], lm["skull_top"][2]
    height = b.get("height", top0)
    head = height / b["heads"] if "heads" in b else (top0 - chin0) * height / top0
    hs, bs = head / (top0 - chin0), (height - head) / chin0
    legs, wide, limb = b.get("legs", 1.0), b.get("wide", 1.0), b.get("limb", 1.0)
    sh, hand = b.get("shoulder", 1.0), b.get("hand", 1.0)
    hip0 = lm["crotch"][2]

    def z(v):  # legs shorter or longer, the trunk takes up the difference
        cut = hip0 * bs * legs
        return v * bs * legs if v <= hip0 else cut + (v - hip0) * (chin0 * bs - cut) / (chin0 - hip0)

    in_head = ("skull_top", "brow", "eye_l", "nose_tip", "mouth", "chin", "ear_l", "neck_top")
    arm = ("elbow_l", "wrist_l", "fingertip_l")
    s0 = lm["shoulder_l"]
    s1 = [s0[0] * bs * wide * sh, s0[1] * bs, z(s0[2])]
    for k, p in lm.items():
        if k in in_head:
            lm[k] = [p[0] * hs, p[1] * hs, z(chin0) + (p[2] - chin0) * hs]
        elif k in arm:
            lm[k] = [s1[i] + (p[i] - s0[i]) * bs for i in range(3)]
        elif k == "shoulder_l":
            lm[k] = s1
        else:
            foot = k in ("heel_l", "ball_l", "toe_l", "ankle_l")
            lm[k] = [p[0] * bs * wide, p[1] * bs * (hand if foot else 1.0), z(p[2])]
    for r in t["torso"]:
        top = max(0.0, min(1.0, (r[0] - 1.18) / 0.12)) * (1 - max(0.0, min(1.0, (r[0] - 1.392) / 0.05)))
        r[0], r[1], r[2], r[3] = z(r[0]), r[1] * bs * wide * (1 + (sh - 1) * top), r[2] * bs * wide, r[3] * bs
    for i, lim in ((1, 0.063), (2, 0.061)):  # a neck between a child's and a wrestler's, under the jaw
        t["torso"][-1][i] = min(max(t["torso"][-1][i], 0.040 * hs), lim * hs)
    for k in ("upper_arm", "forearm", "thigh", "shin"):
        t[k] = [[a, x * bs * limb, y * bs * limb] for a, x, y in t[k]]
    for k in ("elbow", "wrist", "knee", "ankle"):
        t[k] = [v * bs * limb for v in t[k]]
    for k in t["hand"]:
        t["hand"][k] *= bs * hand
    t["head"] = [[a, x * hs, y * hs, c * hs] for a, x, y, c in t["head"]]
    t["eye_radius"] *= hs
    # The hips are as wide as the thighs that leave them.
    th = t["thigh"][0]
    lm["hip_l"][0] = max(lm["hip_l"][0], th[1] + 0.012 * bs)
    for k in ("knee_l", "calf_l", "ankle_l", "heel_l", "ball_l", "toe_l"):
        lm[k][0] = max(lm[k][0], lm["hip_l"][0] * 1.0)
    for r in t["torso"]:
        if r[0] <= lm["hip_l"][2] + 0.01 * bs:
            r[1], r[2] = max(r[1], lm["hip_l"][0] + th[1]), max(r[2], th[2] * 1.2)
    t["head_scale"], t["body_scale"] = hs, bs
    lm.update(marks)
    return t


def proportions_from(landmarks, build="adult", **over):
    """The table moved onto landmarks read from a sheet ({name: [x, y, z]} in
    meters, as `sheet.json` keeps them): heights follow them, and so does the
    trunk's width at the shoulders and hips. A joint does not say how thick a
    limb is: `ref_tools.compare` does, and `limb=1.1` answers it."""
    known = {k: list(v["point_m"] if isinstance(v, dict) else v) for k, v in landmarks.items()}
    top, chin = known.get("skull_top"), known.get("chin")
    if top and chin:
        over.setdefault("height", top[2])
        over.setdefault("heads", top[2] / (top[2] - chin[2]))
    t = proportions(build, **over)
    lm = t["landmarks"]
    old = _copy(lm)
    for k, p in known.items():
        if k in lm:
            lm[k] = p
    keys = [k for k in ("crotch", "waist", "chest", "armpit_l", "shoulder_l", "neck") if k in lm]
    src, dst = [old[k][2] for k in keys], [lm[k][2] for k in keys]
    for r in t["torso"]:
        r[0] = float(np.interp(r[0], src, dst)) if src[0] <= r[0] <= src[-1] else r[0] + (dst[-1] - src[-1] if r[0] > src[-1] else dst[0] - src[0])
    # The trunk reaches the joints of its limbs: as wide at the shoulders as they
    # are apart, and over the thighs at the hips.
    k, chest, sh, th = lm["shoulder_l"][0] / old["shoulder_l"][0], lm["chest"][2], lm["shoulder_l"][2], t["thigh"][0]
    for r in t["torso"]:
        r[1] *= 1 + (k - 1) * float(np.interp(r[0], [chest - 0.09, chest, sh, sh + 0.05], [0, 1, 1, 0]))
        if r[0] <= lm["hip_l"][2] + 0.01 * t["body_scale"]:
            r[1] = max(r[1], lm["hip_l"][0] + th[1])
    return t


# ---- the quad mesh ----------------------------------------------------------
class Quads:
    """Vertices, quads and what each face belongs to."""

    def __init__(self):
        self.v, self.f, self.r, self.names = [], [], [], ["none"]

    def add(self, pts):
        at = len(self.v)
        self.v += [tuple(float(c) for c in p) for p in pts]
        return list(range(at, len(self.v)))

    def region(self, name):
        if name not in self.names:
            self.names.append(name)
        return self.names.index(name)

    def face(self, ids, name):
        self.f.append(tuple(ids))
        self.r.append(self.region(name))

    def bridge(self, a, b, name, closed=True):
        """Quads between two rings of one count, vertex k to vertex k."""
        n = len(a)
        assert len(b) == n, f"{name}: {n} against {len(b)}"
        for k in range(n if closed else n - 1):
            j = (k + 1) % n
            self.face((a[k], a[j], b[j], b[k]), name)

    def reduce3(self, a, b, name):
        """Three edges of `b` onto one of `a`: 4 quads, no triangle."""
        (a0, a1), (b0, b1, b2, b3) = a, b
        p = [np.asarray(self.v[i]) for i in (a0, a1, b0, b1, b2, b3)]
        c1, c2 = self.add([0.42 * p[0] + 0.06 * p[1] + 0.52 * p[3], 0.06 * p[0] + 0.42 * p[1] + 0.52 * p[4]])
        for q in ((a0, a1, c2, c1), (a0, c1, b1, b0), (c1, c2, b2, b1), (c2, a1, b3, b2)):
            self.face(q, name)

    def cap(self, ring, nx, name, lift=None, start=0):
        """Close a ring of 2(nx + ny) with a grid: quads only. `lift(p, k)`
        moves an inner point, k = 0 at the border to 1 in the middle."""
        n = len(ring)
        ny = n // 2 - nx
        r = [ring[(start + k) % n] for k in range(n)]
        g = [[None] * (nx + 1) for _ in range(ny + 1)]
        for k in range(nx + 1):
            g[0][k], g[ny][nx - k] = r[k], r[nx + ny + k]
        for k in range(ny + 1):
            g[k][nx], g[ny - k][0] = r[nx + k], r[(2 * nx + ny + k) % n]
        P = lambda i: np.asarray(self.v[i])
        for j in range(1, ny):
            for i in range(1, nx):
                u, w = i / nx, j / ny
                p = ((1 - w) * P(g[0][i]) + w * P(g[ny][i]) + (1 - u) * P(g[j][0]) + u * P(g[j][nx])
                     - ((1 - u) * (1 - w) * P(g[0][0]) + u * (1 - w) * P(g[0][nx])
                        + (1 - u) * w * P(g[ny][0]) + u * w * P(g[ny][nx])))
                k = min(u, 1 - u, w, 1 - w) * 2
                g[j][i] = self.add([lift(p, k) if lift else p])[0]
        for j in range(ny):
            for i in range(nx):
                self.face((g[j][i], g[j][i + 1], g[j + 1][i + 1], g[j + 1][i]), name)

    def tidy(self):
        """Drop the vertices no face uses: those inside the holes."""
        used = sorted({i for f in self.f for i in f})
        at = {v: k for k, v in enumerate(used)}
        self.v = [self.v[i] for i in used]
        self.f = [tuple(at[i] for i in f) for f in self.f]
        return self

    def turn_like(self, first):
        """Turns every face that touches the first ones, step by step, the way
        they look: an open shell has no outside to recalculate one from."""
        by = {}
        for k, f in enumerate(self.f):
            for a, b in zip(f, f[1:] + f[:1]):
                by.setdefault((min(a, b), max(a, b)), []).append(k)
        done, todo = set(range(first)), list(range(first))
        while todo:
            k = todo.pop()
            f = self.f[k]
            for a, b in zip(f, f[1:] + f[:1]):
                for j in by[(min(a, b), max(a, b))]:
                    if j not in done:
                        g = self.f[j]
                        if (a, b) in zip(g, g[1:] + g[:1]):
                            self.f[j] = g[::-1]
                        done.add(j)
                        todo.append(j)
        return done

    def object(self, name, joints=None, first=0):
        """`first`: how many faces already look outward (an open shell); without
        it the piece is closed and Blender finds the outside."""
        self.tidy()
        done = self.turn_like(first) if first else ()
        me = bpy.data.meshes.new(name)
        me.from_pydata(self.v, [], self.f)
        bm = bmesh.new()
        bm.from_mesh(me)
        bmesh.ops.recalc_face_normals(bm, faces=[f for f in bm.faces if f.index not in done])
        bm.to_mesh(me)
        bm.free()
        at = me.attributes.new("region", 'INT', 'FACE')
        at.data.foreach_set("value", self.r)
        for p in me.polygons:
            p.use_smooth = True
        o = bpy.data.objects.new(name, me)
        bpy.context.scene.collection.objects.link(o)
        o["trino_regions"] = json.dumps(self.names)
        if joints:
            o["trino_joints"] = json.dumps(joints)
        return o


def _unit(v):
    v = np.asarray(v, float)
    return v / (np.linalg.norm(v) + 1e-12)


def _power(c, e):
    return math.copysign(abs(c) ** (2.0 / e), c)


def _frame(axis, depth=(0.0, 1.0, 0.0)):
    """Across and depth directions of a section whose normal is `axis`."""
    d = _unit(axis)
    v = np.asarray(depth, float)
    v = _unit(v - d * np.dot(v, d))
    return np.cross(v, d), v


def _tube(q, ring, stations, name):
    """Rings that follow `ring` (vertex ids): each station is (center, axis,
    across, depth[, region[, dir of depth]]). Vertex k keeps its place around the limb."""
    n = len(ring)
    c, axis = np.asarray(stations[0][0]), stations[0][1]
    u, v = _frame(axis)
    P = np.asarray([q.v[i] for i in ring])
    ang = np.unwrap([math.atan2(np.dot(p - c, v), np.dot(p - c, u)) for p in P])
    turn = 1.0 if ang[-1] > ang[0] else -1.0
    off = np.mean(ang - turn * np.arange(n) * 2 * math.pi / n)
    off = (round(off / (math.pi / n) - 1) // 2 * 2 + 1) * math.pi / n  # an edge, not a vertex, faces each side
    prev, rings = ring, []
    for s in stations:
        u, v = _frame(s[1], s[5] if len(s) > 5 else (0.0, 1.0, 0.0))
        pts = [np.asarray(s[0]) + u * s[2] * math.cos(off + turn * k * 2 * math.pi / n)
               + v * s[3] * math.sin(off + turn * k * 2 * math.pi / n) for k in range(n)]
        cur = q.add(pts)
        q.bridge(prev, cur, (s[4] if len(s) > 4 and s[4] else name))
        prev = cur
        rings.append(cur)
    return rings


def _ellipse(q, n, row, z=None):
    """A torso ring: an edge, not a vertex, faces the front, the sides and the back."""
    h, rx, ry, cy, e = row
    pts = []
    for i in range(n):
        a = (i + 0.5) * 2 * math.pi / n
        pts.append((rx * _power(math.sin(a), e), cy - ry * _power(math.cos(a), e), h if z is None else z(a)))
    return q.add(pts)


# ---- torso ------------------------------------------------------------------
def _hole_loop(rows, first, cols, count):
    """The border of a hole of `cols` columns from vertex `first`, over the
    rings `rows`, in order around it."""
    w = lambda i: i % count
    up = [rows[k][w(first)] for k in range(len(rows))]
    top = [rows[-1][w(first + c)] for c in range(1, cols + 1)]
    down = [rows[k][w(first + cols)] for k in range(len(rows) - 2, -1, -1)]
    back = [rows[0][w(first + c)] for c in range(cols - 1, 0, -1)]
    return up + top + down + back


def _torso(q, t, tier):
    c = TIERS[tier]
    n, (hc, hr) = c["torso"], c["hole"]
    rows = t["torso"]
    if tier == "low":
        rows = [rows[i] for i in (0, 2, 4, 6, 8, 10, 11, 13)]
        lo, hi = 4, 6
    else:
        lo, hi = 8, 11
    lm = t["landmarks"]
    dip = (rows[0][0] - lm["crotch"][2]) * 0.55
    rings = [_ellipse(q, n, rows[0], lambda a: rows[0][0] - dip * (0.5 + 0.5 * math.cos(2 * a)))]
    for r in rows[1:]:
        rings.append(_ellipse(q, n, r))
    side = n // 4
    holes = {1: side - (hc + 1) // 2, -1: 3 * side - (hc + 1) // 2}
    names = {**{k: "pelvis" for k in range(3)}, **{k: "waist" for k in range(3, 6)}}
    for k in range(len(rings) - 1):
        z = 0.5 * (rows[k][0] + rows[k + 1][0])
        nm = ("pelvis" if z < lm["waist"][2] - 0.04 * t["body_scale"] else "waist" if z < lm["waist"][2] + 0.05 * t["body_scale"]
              else "neck" if k == len(rings) - 2 and tier == "full" else "chest")
        for i in range(n):
            if lo <= k < hi and any((i - h) % n < hc for h in holes.values()):
                continue
            j = (i + 1) % n
            around = any(lo - 1 <= k <= hi and (i - h + 1) % n < hc + 2 for h in holes.values())
            q.face((rings[k][i], rings[k][j], rings[k + 1][j], rings[k + 1][i]), "shoulder" if around and k >= lo else nm)
    arms = {s: _hole_loop(rings[lo:hi + 1], h, hc, n) for s, h in holes.items()}
    # Between the legs: a strip from front to back, one quad wide, so that no
    # vertex there has six edges.
    s = c["strip"]
    fl, fr, bl, br = rings[0][0], rings[0][n - 1], rings[0][n // 2 - 1], rings[0][n // 2]
    P = lambda i: np.asarray(q.v[i])
    left, right = [fl], [fr]
    low = lm["crotch"][2]
    for k in range(1, s):
        w = k / s
        arch = math.sin(math.pi * w) ** 0.6
        for side_ids, a, b, sx in ((left, fl, bl, 1), (right, fr, br, -1)):
            p = (1 - w) * P(a) + w * P(b)
            half = 0.013 * t["body_scale"]
            p = np.array([sx * (half * arch + abs(p[0]) * (1 - arch)), p[1], p[2] + (low - p[2]) * arch])
            side_ids += q.add([p])
    left.append(bl)
    right.append(br)
    for k in range(s):
        q.face((left[k], right[k], right[k + 1], left[k + 1]), "crotch")
    legs = {1: [rings[0][i] for i in range(0, n // 2)] + [left[k] for k in range(s - 1, 0, -1)],
            -1: [rings[0][i % n] for i in range(n - 1, n // 2 - 1, -1)] + [right[k] for k in range(s - 1, 0, -1)]}
    return arms, legs, rings[-1]


def _sided(p, s):
    return np.array([p[0] * s, p[1], p[2]])


def _bend(center, axis, radii, spread, count, name, squeeze=0.0, inner=None):
    """Rings across a joint: `spread` is the way along the bone from the first
    to the last. `inner` (a direction) is the side that folds: rings lean so
    that they are closer together there."""
    out = []
    for k in range(count):
        o = (k / (count - 1) - 0.5) if count > 1 else 0.0
        d = _unit(axis)
        lean = d if inner is None else _unit(d - np.asarray(inner) * squeeze * o)
        out.append((np.asarray(center) + d * spread * o, lean, radii[0], radii[1], name))
    return out


def _arm(q, ring, t, tier, s):
    lm, c, L = t["landmarks"], TIERS[tier], "l" if s > 0 else "r"
    sh, el, wr = (_sided(lm[k], s) for k in ("shoulder_l", "elbow_l", "wrist_l"))
    a, b = el - sh, wr - el
    st = []
    ups = t["upper_arm"] if tier == "full" else [t["upper_arm"][i] for i in (0, 1, 3)]
    for k, (f, r1, r2) in enumerate(ups):  # it leaves the torso level and turns into the arm
        lean, drop = ((1.5, 0.45), (0.35, 0.10), (0.0, 0.0))[min(k, 2)]
        d = _unit(_unit(a) + lean * np.array([s, 0, 0]))
        st.append((sh + a * f - np.array([0, 0, r1 * drop]), d, r1, r2, f"shoulder_{L}" if k < 2 else f"upper_arm_{L}"))
    n = c["bend"]
    st += _bend(el, a / np.linalg.norm(a) + b / np.linalg.norm(b), t["elbow"], 0.050 * t["body_scale"], n, f"elbow_{L}",
                0.35, (0, -1, 0))
    fore = t["forearm"] if tier == "full" else t["forearm"][1:2]
    st += [(el + b * f, b, r1, r2, f"forearm_{L}") for f, r1, r2 in fore]
    st += _bend(wr, b, t["wrist"], 0.026 * t["body_scale"], n, f"wrist_{L}")
    return _tube(q, ring, st, f"upper_arm_{L}")[-1]


def _leg(q, ring, t, tier, s):
    lm, c, L = t["landmarks"], TIERS[tier], "l" if s > 0 else "r"
    hp, kn, an = (_sided(lm[k], s) for k in ("hip_l", "knee_l", "ankle_l"))
    a, b = kn - hp, an - kn
    pick = (lambda x: x) if tier == "full" else (lambda x: [x[0], x[2]])
    st = [(hp + a * f, a, x, y, f"thigh_{L}") for f, x, y in pick(t["thigh"])]
    st += _bend(kn, a / np.linalg.norm(a) + b / np.linalg.norm(b), t["knee"], 0.070 * t["body_scale"], c["bend"], f"knee_{L}",
                0.35, (0, 1, 0))
    st += [(kn + b * f, b, x, y, f"shin_{L}") for f, x, y in (t["shin"] if tier == "full" else t["shin"][1:2])]
    st += _bend(an + np.array([0, 0, 0.028 * t["body_scale"]]), b, t["ankle"], 0.028 * t["body_scale"], c["bend"], f"ankle_{L}")
    return _tube(q, ring, st, f"thigh_{L}")[-1]


def _foot(q, ring, t, tier, s):
    lm, L, k = t["landmarks"], "l" if s > 0 else "r", t["body_scale"]
    an, heel, ball, toe = (_sided(lm[n], s) for n in ("ankle_l", "heel_l", "ball_l", "toe_l"))
    w = 0.040 * k * (t["ankle"][0] / (0.032 * k)) ** 0.5
    mid = lambda a, b, f: a * (1 - f) + b * f
    st = []
    # The sections turn from level to upright around the instep, through the heel.
    ins = np.array([an[0], an[1] - 0.037 * k, 0.080 * k])
    lowheel = np.array([heel[0], heel[1] - 0.008 * k, 0.004 * k])
    st.append((mid(ins, np.array([heel[0], heel[1] - 0.006 * k, 0.056 * k]), 0.5), (0, -0.33, -1), w * 0.80, 0.0455 * k, f"heel_{L}"))
    st.append((mid(ins, lowheel, 0.5), (0, -0.78, -0.72), w * 0.84, np.linalg.norm(ins - lowheel) * 0.52, f"heel_{L}"))
    sole = np.array([an[0], an[1] - 0.004 * k, 0.002 * k])
    st.append((mid(ins + (0, -0.010 * k, -0.004 * k), sole, 0.5), (0, -1, -0.36), w * 0.86, 0.044 * k, f"foot_{L}"))
    arch = mid(an, ball, 0.55)
    if tier == "full":
        st.append((np.array([arch[0], arch[1], 0.034 * k]), (0, -1, -0.10), w * 0.96, 0.034 * k, f"foot_{L}"))
        st.append((np.array([ball[0], ball[1] + 0.022 * k, 0.026 * k]), (0, -1, 0), w * 1.12, 0.026 * k, f"ball_{L}"))
    st.append((np.array([ball[0], ball[1], 0.022 * k]), (0, -1, 0), w * 1.16, 0.0225 * k, f"ball_{L}"))
    if tier == "full":
        st.append((np.array([ball[0], ball[1] - 0.022 * k, 0.019 * k]), (0, -1, 0), w * 1.12, 0.0195 * k, f"ball_{L}"))
    st.append((np.array([toe[0], toe[1] + 0.016 * k, 0.015 * k]), (0, -1, 0), w * 0.88, 0.0145 * k, f"toes_{L}"))
    first = len(q.v)
    rings = _tube(q, ring, [(*x, (0, 0.0, -1.0) if abs(_unit(x[1])[2]) < 0.75 else (0, 1.0, 0)) for x in st], f"foot_{L}")
    n = len(ring)
    q.cap(rings[-1], n // 4, f"toes_{L}", lambda p, f: p + np.array([0, -0.012 * k * f ** 0.5, 0]), start=_corner(q, rings[-1]))
    for i in range(first, len(q.v)):  # the sole is flat on the ground
        x, y, z = q.v[i]
        q.v[i] = (x, y, 0.0 if z < 0.0075 * k else z)


def _corner(q, ring):
    """The vertex of a ring to start a cap at, so the grid lies square."""
    P = np.asarray([q.v[i] for i in ring])
    d = P - P.mean(0)
    n = len(ring)
    ax = d[:, 0] / (np.abs(d[:, 0]).max() + 1e-12)
    rest = np.abs(d[:, 1:]).max(1)
    side = n // 4
    best = min(range(n), key=lambda k: (round(abs(ax[k] + ax[(k + side) % n]) + abs(rest[k] - rest[(k + side) % n]) / (rest.max() + 1e-12)
                                              - 0.5 * abs(ax[k] - ax[(k + side) % n]), 6), k))
    return best


# ---- hand -------------------------------------------------------------------
FINGERS = (("index", -0.74, 0.93, 0.98), ("middle", -0.25, 1.00, 1.02), ("ring", 0.24, 0.94, 0.98), ("little", 0.70, 0.76, 0.86))


def _hand_frame(t, s):
    lm = t["landmarks"]
    wr, tip = _sided(lm["wrist_l"], s), _sided(lm["fingertip_l"], s)
    along = _unit(tip - wr)
    wide = _unit(np.array([0, 1.0, 0]) - along * along[1])  # thumb at -wide
    back = _unit(np.cross(wide, along)) * s
    if back[2] < 0:
        back = -back
    return wr, along, wide, back


def _finger(q, ring, base, d, wide, back, length, r, name, bends, tip=0.91, curl=5.0):
    """From a base ring of 6: rings before, on and after each joint, a round tip.
    The rings stand about a radius from the joint, or a fist turns their faces inside out."""
    prev = ring
    ax = _unit(d)
    side = _unit(wide - ax * np.dot(wide, ax))
    up = _unit(back - ax * np.dot(back, ax) - side * np.dot(back, side))
    shape = [(-0.94, 0.52), (0.0, 0.98), (0.94, 0.52), (0.92, -0.62), (0.0, -0.92), (-0.92, -0.62)]
    p, at = np.asarray(base, float), 0.0
    stops = []
    for b in bends:
        stops += [(b - 0.095, 1.0, None), (b, 1.05, b), (b + 0.095, 0.965, None)]
    stops += [(0.915, 0.93, None), (1.0, 0.56, None)]
    for f, k, joint in stops:
        p = p + ax * (f - at) * length
        at = f
        rr = r * k * (1 - (1 - tip) * f)
        cur = q.add([p + side * x * rr + up * y * rr for x, y in shape])
        q.bridge(prev, cur, name)
        prev = cur
        if joint is not None:  # a relaxed hand is never flat
            c, sn = math.cos(math.radians(curl)), math.sin(math.radians(curl))
            ax, up = _unit(ax * c - up * sn), _unit(up * c + ax * sn)
    a = prev
    q.face((a[0], a[1], a[4], a[5]), name)
    q.face((a[1], a[2], a[3], a[4]), name)


def _hand(q, ring, t, s, joints=None):
    """A wrist of 12 to five fingers: 5 columns on the back and 5 on the palm
    open into 11 and 11 (two a finger, one a web) by three `reduce3` each."""
    h, L = t["hand"], "l" if s > 0 else "r"
    wr, along, wide, back = _hand_frame(t, s)
    ln, W, T, R = h["length"], h["width"], h["thick"], h["finger"]
    P = [np.asarray(q.v[i]) for i in ring]
    c = sum(P) / 12
    # Ring order: thumb-side back corner first, across the back, down, across the palm.
    key = lambda i: (np.dot(P[i] - c, wide), np.dot(P[i] - c, back))
    k0 = min(range(12), key=lambda i: (key(i)[1] < 0, round(key(i)[0], 7)))
    step = 1 if key((k0 + 1) % 12)[1] > 0 and key((k0 + 1) % 12)[0] > key(k0)[0] else -1
    r0 = [ring[(k0 + step * k) % 12] for k in range(12)]
    cols6 = (-0.94, -0.60, -0.21, 0.21, 0.60, 0.94)

    def row(f, w, th, bow, shift=0.0):
        o = wr + along * ln * f + wide * shift * W
        top = [o + wide * x * w + back * (th * (0.62 + 0.38 * math.cos(x * 1.45)) + bow * (1 - x * x)) for x in cols6]
        bot = [o + wide * x * w - back * (th * (0.60 + 0.34 * math.cos(x * 1.45)) - bow * 0.8 * (1 - x * x)) for x in reversed(cols6)]
        return q.add(top + bot)

    r1 = row(0.115, W * 0.74, T * 1.30, 0.0004)
    r2 = row(0.215, W * 0.90, T * 1.20, 0.0010)
    r3 = row(0.320, W * 0.985, T * 1.05, 0.0016)
    pal = f"palm_{L}"
    q.bridge(r0, r1, pal)
    for a, b in ((r1, r2), (r2, r3)):  # the thumb leaves through the thumb-side column
        for k in range(11):
            q.face((a[k], a[k + 1], b[k + 1], b[k]), pal)

    def row24(f, drop, th, groove):  # `groove`: how deep the line between two fingers is, none on the palm
        top, bot = [], []
        for name, x, flen, fr in FINGERS:
            o = wr + along * (ln * f - drop * ln * (x + 0.2) ** 2) + wide * x * W
            rr = R * fr * 1.06
            tx = th * (0.62 + 0.38 * math.cos(x * 1.45))  # the palm's arch goes on: no step at the outer knuckles
            top += [o + wide * dx * rr + back * (tx * hy + 0.0016 * (1 - x * x)) for dx, hy in ((-0.98, groove), (0, 1.0), (0.98, groove))]
            bot += [o + wide * dx * rr - back * (tx * hy - 0.0010 * (1 - x * x)) for dx, hy in ((-0.98, groove + 0.04), (0, 0.96), (0.98, groove + 0.04))]
        return q.add(top), q.add(bot)

    t4, b4 = row24(0.455, 0.030, T * 1.02, 0.98)
    t5, b5 = row24(0.540, 0.050, T * 0.92, 0.97)
    t6, b6 = row24(0.600, 0.055, T * 0.78, 0.80)
    back3, palm3 = r3[:6], r3[:5:-1]
    for near, far in ((back3, t4), (palm3, b4)):
        q.reduce3(near[0:2], far[0:4], pal)
        q.face((near[1], near[2], far[4], far[3]), pal)
        q.reduce3(near[2:4], far[4:8], pal)
        q.face((near[3], near[4], far[8], far[7]), pal)
        q.reduce3(near[4:6], far[8:12], pal)
    for (ta, ba), (tb, bb) in (((t4, b4), (t5, b5)), ((t5, b5), (t6, b6))):
        q.bridge(ta, tb, pal, closed=False)
        q.bridge(ba, bb, pal, closed=False)
        q.face((ta[0], ba[0], bb[0], tb[0]), pal)
        q.face((ta[11], ba[11], bb[11], tb[11]), pal)
    q.face((back3[0], palm3[0], b4[0], t4[0]), pal)
    q.face((back3[5], palm3[5], b4[11], t4[11]), pal)
    for i, (name, x, flen, fr) in enumerate(FINGERS):
        a = 3 * i
        fing = [t6[a], t6[a + 1], t6[a + 2], b6[a + 2], b6[a + 1], b6[a]]
        if i < 3:  # the web
            q.face((t6[a + 2], t6[a + 3], b6[a + 3], b6[a + 2]), f"web_{L}")
        base = sum(np.asarray(q.v[k]) for k in fing) / 6
        d = along + wide * (0.060 * x)
        length = ln * 0.305 * flen
        _finger(q, fing, base, d, wide, back, length, R * fr, f"{name}_{L}", (0.38, 0.69))
        if joints is not None:
            _finger_joints(joints, name, L, base - along * ln * 0.045, base, d, length, (0.38, 0.69))
    # The thumb: a hole of 1 x 2 faces has a border of 6.
    hole = [r1[0], r2[0], r3[0], r3[11], r2[11], r1[11]]
    # Its ring in the finger's order: near side, tip side, seen from the back.
    base = sum(np.asarray(q.v[k]) for k in hole) / 6
    d = _unit(along * 0.92 - wide * 0.34 - back * 0.12)
    tw = _unit(np.cross(back, d) if np.dot(np.cross(back, d), along) > 0 else np.cross(d, back))
    up = _unit(np.cross(d, tw))
    if np.dot(up, back) < 0:
        up = -up
    o = base - wide * W * 0.10 + along * ln * 0.012
    q_ring = hole
    first = q.add([o + d * ln * 0.080 + tw * x * R * 1.36 + up * y * R * 1.26
                   for x, y in ((-0.94, 0.52), (0, 0.98), (0.94, 0.52), (0.92, -0.62), (0, -0.92), (-0.92, -0.62))])
    q.bridge(q_ring, first, f"thumb_{L}")
    start = o + d * ln * 0.080
    tl = ln * 0.31
    _finger(q, first, start, d, tw, up, tl, R * 1.20, f"thumb_{L}", (0.40, 0.70), tip=0.88, curl=3.0)
    if joints is not None:
        side = "left" if s > 0 else "right"
        pts = [base + wide * W * 0.25 - along * ln * 0.02, start + d * tl * 0.40, start + d * tl * 0.70, start + d * tl]
        for nm, a, b in (("Metacarpal", 0, 1), ("Proximal", 1, 2), ("Distal", 2, 3)):
            joints[f"{side}Thumb{nm}"] = {"head": pts[a].tolist(), "tail": pts[b].tolist(), "kind": "none" if a == 0 else "bend"}


def _finger_joints(joints, name, L, knuckle, base, d, length, bends):
    side = "left" if L == "l" else "right"
    ax = _unit(d)
    pts = [np.asarray(knuckle), np.asarray(base) + ax * length * bends[0], np.asarray(base) + ax * length * bends[1],
           np.asarray(base) + ax * length]
    for nm, a in (("Proximal", 0), ("Intermediate", 1), ("Distal", 2)):
        joints[f"{side}{name.capitalize()}{nm}"] = {"head": pts[a].tolist(), "tail": pts[a + 1].tolist(),
                                                    "kind": "none" if a == 0 else "bend"}


def _mitten(q, ring, t, s):
    """The hand of the 3DS: fingers together, the thumb a wedge of its own."""
    L, h = "l" if s > 0 else "r", t["hand"]
    wr, along, wide, back = _hand_frame(t, s)
    ln, W, T = h["length"], h["width"], h["thick"]
    st = [(wr + along * ln * f, along, th, w, f"palm_{L}" if f < 0.5 else f"fingers_{L}", wide)
          for f, w, th in ((0.24, W * 0.95, T * 1.05), (0.50, W * 1.02, T * 0.95), (0.76, W * 0.86, T * 0.72), (0.97, W * 0.50, T * 0.42))]
    first = len(q.f)
    rings = _tube(q, ring, st, f"palm_{L}")
    q.cap(rings[-1], 1, f"fingers_{L}", start=_corner(q, rings[-1]))
    # The thumb grows out of the thumb-side face between the first two rings.
    # (a hair toward the palm: halfway between two faces, each hand picked another one)
    want = wr + along * ln * 0.36 - wide * W * 1.4 - back * T * 0.3
    k = min(range(first, len(q.f)), key=lambda i: (round(float(np.linalg.norm(sum(np.asarray(q.v[j]) for j in q.f[i]) / 4 - want)), 6), i))
    face = q.f.pop(k)
    q.r.pop(k)
    P = [np.asarray(q.v[j]) for j in face]
    c = sum(P) / 4
    d = _unit(along * 0.72 - wide * 0.70 - back * 0.2)
    m1 = q.add([c + (p - c) * 0.72 + d * ln * 0.13 for p in P])
    m2 = q.add([c + (p - c) * 0.42 + d * ln * 0.27 for p in P])
    q.bridge(list(face), m1, f"thumb_{L}")
    q.bridge(m1, m2, f"thumb_{L}")
    q.face(m2, f"thumb_{L}")


# ---- head -------------------------------------------------------------------
# Angles of the head's columns from the front, one side: close together where
# the face is. The neck's ring has the same count, vertex to vertex.
HEAD_COLS = (4, 12, 21, 31, 41.5, 54, 70, 87, 104, 122, 143, 167)
# Heights of the head's rows as a share of chin..skull_top at the front, and
# how much higher the row is at the back.
HEAD_ROWS = (("jaw", 0.000, 0.150), ("chin", 0.060, 0.125), ("lip_low", 0.118, 0.095), ("lip_mid", 0.173, 0.065),
             ("lip_high", 0.228, 0.040), ("nose", 0.300, 0.015), ("eye_low", 0.368, 0.0), ("eye_mid", 0.442, 0.0),
             ("eye_high", 0.516, 0.0), ("brow", 0.580, 0.0), ("front", 0.680, 0.0), ("high", 0.785, 0.0), ("crown", 0.885, 0.0), ("top", 0.957, 0.0))
# The nose by height over its tip: how far the ridge stands out, half the ridge's
# width, how far the side (the wing, low down) stands out, and half the width there.
NOSE = ((-0.021, 0.0000, 0.0050, 0.0000, 0.0120), (-0.012, 0.0080, 0.0050, 0.0036, 0.0118), (-0.001, 0.0172, 0.0054, 0.0090, 0.0132),
        (0.010, 0.0140, 0.0044, 0.0055, 0.0120), (0.035, 0.0062, 0.0042, 0.0016, 0.0108), (0.060, 0.0032, 0.0054, 0.0008, 0.0130), (0.074, 0.0, 0.0066, 0.0, 0.0180))
# From here up the columns ease to even steps: a dome wants no face.
HEAD_EVEN = {"front": 0.15, "high": 0.4, "crown": 0.75, "top": 1.0}


def _face_shape(t):
    """The head as a function: `radii(z)` and `front(x, z)`, the y of the face
    there. Grid and rings read the same function, so they lie on one surface."""
    lm, hs = t["landmarks"], t["head_scale"]
    chin, top = lm["chin"][2], lm["skull_top"][2]
    H = top - chin
    rows = np.asarray(t["head"], float)

    def radii(z):
        f = (z - chin) / H
        # Smooth through the table: Catmull-Rom between its rows.
        k = int(np.clip(np.searchsorted(rows[:, 0], f) - 1, 0, len(rows) - 2))
        p = [rows[max(0, min(len(rows) - 1, k + d))] for d in (-1, 0, 1, 2)]
        w = float(np.clip((f - p[1][0]) / (p[2][0] - p[1][0]), 0, 1))
        c = 0.5 * (2 * p[1] + (p[2] - p[0]) * w + (2 * p[0] - 5 * p[1] + 4 * p[2] - p[3]) * w ** 2
                   + (3 * p[1] - p[0] - 3 * p[2] + p[3]) * w ** 3)
        return c[1], c[2], c[3]

    def g(d, r):
        return math.exp(-(d / r) ** 2)

    nose, eye, mouth, brow = lm["nose_tip"], lm["eye_l"], lm["mouth"], lm["brow"]

    def nose_row(z):
        """The nose at a height: how far its ridge stands out, half the ridge's
        width, how far its side stands out and where (a share of `head_scale`)."""
        up = (z - nose[2]) / hs
        return [float(np.interp(up, [k[0] for k in NOSE], [k[i] for k in NOSE])) for i in (1, 2, 3, 4)]

    def nose_x(x, z, x0, x1, x2):
        """A column's place on a row the nose crosses: the first two of a side
        (`x0`, `x1`, a coarse head has only `x0`) stand on its ridge and its
        side, or the nose is as wide as the head's columns are apart."""
        up, ax = (z - nose[2]) / hs, abs(x)
        w = float(np.interp(up, (-0.022, -0.012, 0.052, 0.074), (0.0, 1.0, 1.0, 0.0)))
        _, half, _, wing = (v * hs for v in nose_row(z))
        to = (0.0, half, wing, x2) if x1 is not None else (0.0, 0.5 * (half + wing), x2)
        at_ = (0.0, x0, x1, x2) if x1 is not None else (0.0, x0, x2)
        return math.copysign(ax + w * (float(np.interp(ax, at_, to)) - ax), x) if ax < x2 else x

    def bump(x, z):
        """How far the face stands out (toward -Y) of the plain skull."""
        ax, u = abs(x), hs
        # The nose: flat across its ridge, down its side, then into the cheek.
        ridge, half, side, wing = (v * u for v in nose_row(z))
        out = float(np.interp(ax, (half, wing, wing + 0.011 * u), (ridge, side, 0.0)))
        out -= 0.0085 * u * g(ax - eye[0], 0.021 * u) * g(z - eye[2] - 0.002 * u, 0.017 * u)      # the eye's hollow
        out += 0.0035 * u * g(ax - eye[0] * 0.95, 0.030 * u) * g(z - brow[2], 0.010 * u)            # brow
        out += 0.0040 * u * g(ax - 0.050 * u, 0.020 * u) * g(z - (nose[2] + 0.008 * u), 0.020 * u)   # cheek
        out += 0.0040 * u * g(ax, 0.026 * u) * g(z - mouth[2], 0.017 * u)                             # the mouth's mound
        out += 0.0050 * u * g(ax, 0.017 * u) * g(z - (chin + 0.012 * u), 0.013 * u)                   # chin
        out -= 0.0020 * u * g(ax, 0.022 * u) * g(z - (mouth[2] - 0.017 * u), 0.006 * u)               # under the lip
        return out

    def front(x, z):
        rx, ry, cy = radii(z)
        return cy - ry * max(0.0, 1 - min(1.0, abs(x) / rx) ** 2.15) ** (1 / 2.15) - bump(x, z)

    def at(a, z):
        rx, ry, cy = radii(z)
        x, y = rx * _power(math.sin(a), 2.15), cy - ry * _power(math.cos(a), 2.15)
        return (x, y - bump(x, z) * max(0.0, math.cos(a)) ** 0.35, z)

    at.nose_x = nose_x
    return radii, front, at, H


def _around(q, ring, center, rx, rz, y_of, spin=0.0, droop=None):
    """A ring as `ring`, on an ellipse about `center` (x, z): vertices keep their
    direction from the middle, eased toward even steps. `y_of(x, z)` puts it on a surface."""
    P = np.asarray([q.v[i] for i in ring])
    cx, cz = center
    ang = np.unwrap([math.atan2((p[2] - cz) / rz, (p[0] - cx) / rx) for p in P])
    n = len(ring)
    turn = 1.0 if ang[-1] > ang[0] else -1.0
    even = np.mean(ang - turn * np.arange(n) * 2 * math.pi / n) + turn * np.arange(n) * 2 * math.pi / n
    pts = []
    for a in 0.35 * ang + 0.65 * even:
        x, z = cx + rx * math.cos(a + spin), cz + rz * math.sin(a + spin)
        if droop:
            z += droop(math.cos(a), math.sin(a))
        pts.append((x, y_of(x, z), z))
    return q.add(pts)


def _head(q, neck, t, tier, joints=None):
    c = TIERS[tier]
    lm, hs = t["landmarks"], t["head_scale"]
    radii, front, at, H = _face_shape(t)
    chin = lm["chin"][2]
    n = len(neck)
    if tier == "full":
        cols = [math.radians(a) for a in HEAD_COLS] + [2 * math.pi - math.radians(a) for a in reversed(HEAD_COLS)]
        rows = HEAD_ROWS[:5] + (("nose_base", 0.256, 0.030),) + HEAD_ROWS[5:]  # the nose turns under its tip
        big = t["eye_radius"] / (0.0150 * hs)
        if big > 1.0:  # a drawing's eyes: the rows around them make room
            half = min(0.106, 0.074 * big)
            move = {"eye_low": 0.442 - half, "eye_high": 0.442 + half, "brow": max(0.580, 0.442 + half + 0.044)}
            rows = tuple((nm, move.get(nm, f), rise) for nm, f, rise in rows)
    else:
        half = (10, 34, 62, 92, 122, 158)
        cols = [math.radians(a) for a in half] + [2 * math.pi - math.radians(a) for a in reversed(half)]
        rows = [HEAD_ROWS[i] for i in (0, 3, 5, 7, 9, 11, 12)]
    # The neck: up from the torso, then out under the jaw.
    nt = lm["neck_top"]
    base = np.asarray([q.v[i] for i in neck])
    bc, br = base.mean(0), np.abs(base - base.mean(0)).max(0)
    prev = neck
    for f, k, tilt in (((0.5, 0.97, 0.004), (1.0, 0.99, 0.012)) if tier == "full" else ((0.9, 0.97, 0.010),)):
        z = bc[2] + (nt[2] - bc[2]) * f
        cur = q.add([(br[0] * k * _power(math.sin(a), 2.05), bc[1] + (nt[1] - bc[1]) * f - br[1] * k * _power(math.cos(a), 2.05),
                      z - tilt * hs * math.cos(a)) for a in cols])
        q.bridge(prev, cur, "neck")
        prev = cur
    rings = []
    for name, f, rise in rows:
        w = HEAD_EVEN.get(name, 0.0)
        ca = [a * (1 - w) + w * (i + 0.5) * 2 * math.pi / n for i, a in enumerate(cols)]
        zs = [chin + H * (f + rise * (1 - math.cos(a)) / 2) for a in ca]
        pts = [at(a, z) for a, z in zip(ca, zs)]
        x0, x1, x2 = (abs(pts[k][0]) for k in (0, 1, 2))
        for i in (0, 1, n - 2, n - 1):
            x, z = pts[i][0], zs[i]
            nx_ = at.nose_x(x, z, x0, x1, x2) if tier == "full" else at.nose_x(x, z, x0, None, x1)
            if nx_ != x:
                pts[i] = (nx_, front(nx_, z), z)
        rings.append(q.add(pts))
    q.bridge(prev, rings[0], "jaw")
    holes = []
    if c["face"]:
        names = [r[0] for r in rows]
        e0, e1 = names.index("eye_low"), names.index("eye_high")
        m0, m1 = names.index("lip_low"), names.index("lip_high")
        r0, r1 = names.index("nose"), names.index("eye_mid")
        holes = [("eye_l", e0, e1, 1, 4), ("eye_r", e0, e1, n - 6, 4), ("mouth", m0, m1, n - 3, 5),
                 ("ear_l", r0, r1, 7, 2), ("ear_r", r0, r1, n - 10, 2)]
    for k in range(len(rings) - 1):
        for i in range(n):
            if any(a <= k < b and (i - f0) % n < w for _, a, b, f0, w in holes):
                continue
            j = (i + 1) % n
            a = min(cols[i], 2 * math.pi - cols[i])
            z = rows[k][1]
            nm = ("jaw" if z < 0.06 else "face" if a < math.radians(75) and z < 0.60 else "scalp")
            q.face((rings[k][i], rings[k][j], rings[k + 1][j], rings[k + 1][i]), nm)
    top = lm["skull_top"][2]
    last = np.asarray([q.v[i] for i in rings[-1]])
    zl, mid = last[:, 2].mean(), last.mean(0)
    nx = n // 4 - 1 if n // 4 % 2 == 0 else n // 4  # odd: an edge faces the front
    start = n - (nx + 1) // 2
    ext = np.abs(last - mid).max(0)

    def dome(p, k):
        r = min(1.0, math.hypot((p[0] - mid[0]) / ext[0], (p[1] - mid[1]) / ext[1]))
        return np.array([p[0], p[1], zl + (top - zl) * (1 - r * r)])

    q.cap(rings[-1], nx, "scalp", dome, start=start)
    for name, a, b, f0, w in holes:
        loop = _hole_loop(rings[a:b + 1], f0 % n, w, n)
        s = -1 if name.endswith("_r") else 1
        if name.startswith("eye"):
            _eye(q, loop, t, front, s, name, joints)
        elif name.startswith("ear"):
            _ear(q, loop, t, s, name)
        else:
            _mouth(q, loop, t, front)


def _eye(q, loop, t, front, s, name, joints):
    e, hs, R = t["landmarks"]["eye_l"], t["head_scale"], t["eye_radius"]
    cx, cz = e[0] * s, e[2]
    cy = front(cx, cz) + R * 0.86
    op = t["eye_open"]
    side = name[-1]

    def ball(k):
        def y(x, z):
            d = (R * k) ** 2 - (x - cx) ** 2 - (z - cz) ** 2
            return cy - math.sqrt(max(d, (R * 0.25) ** 2))
        return y

    # The outer corner a little higher, the upper lid rounder than the lower.
    lid = lambda k: (lambda c, sn: (0.0011 * s * c + (0.0012 * sn if sn > 0 else 0.0004 * -sn)) * hs * k)
    prev = loop
    P = np.asarray([q.v[i] for i in loop])
    wide = min(R * 1.36, 0.5 * (min(abs(P[:, 0] - cx).max(), cx * s - abs(P[:, 0]).min()) + R * 1.10))  # inside the border, or the skin folds
    high = min(R * 1.10, 0.5 * (abs(P[:, 2] - cz).max() + R * 0.88))
    mix = lambda k, w: (lambda x, z: (1 - w) * front(x, z) + w * min(front(x, z) + 0.001 * hs, ball(k)(x, z)))
    for rx, rz, y, nm, d in ((wide, high, mix(1.10, 0.35), "socket", 0.6), (R * 1.10, R * (0.215 + 0.585 * op), mix(1.10, 0.85), "lid", 1.0),
                             (R * 0.94, R * 0.585 * op, ball(1.085), "lid", 1.0), (R * 0.90, R * 0.53 * op, ball(1.02), "lid", 1.0)):
        cur = _around(q, prev, (cx, cz), rx, rz, y, 0.0, lid(d))
        q.bridge(prev, cur, f"{nm}_{side}")
        prev = cur
    # Closed behind the ball, so the head has no open border.
    back = _around(q, prev, (cx, cz), R * 1.02, R * 1.02, lambda x, z: cy + R * 0.10)
    q.bridge(prev, back, f"lid_{side}")
    q.cap(back, 3, f"lid_{side}", lambda p, k: p + np.array([0, R * 1.0 * min(1.0, k * 1.4), 0]), start=_square(q, back))
    # The ball: a cube of 4 x 4 faces a side blown into a sphere, quads only.
    m, ids = 4, {}
    for ax in range(3):
        for sg in (-1, 1):
            for i in range(m):
                for j in range(m):
                    quad = []
                    for a, b in ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)):
                        p = [0, 0, 0]
                        p[ax], p[(ax + 1) % 3], p[(ax + 2) % 3] = sg * m, 2 * a - m, 2 * b - m
                        key = tuple(p)
                        if key not in ids:
                            u = _unit([math.tan(v / m * math.pi / 4) for v in key])
                            ids[key] = q.add([(cx + u[0] * R, cy + u[1] * R, cz + u[2] * R)])[0]
                        quad.append(ids[key])
                    q.face(quad if sg > 0 else quad[::-1], f"eyeball_{side}")
    if joints is not None:
        joints["leftEye" if s > 0 else "rightEye"] = {"head": [cx, cy, cz], "tail": [cx, cy - R, cz], "kind": "none"}


def _square(q, ring):
    """Start of a 4-sided cap on a round ring of 12 or 14: the corner nearest up and to -X."""
    P = np.asarray([q.v[i] for i in ring])
    d = P - P.mean(0)
    return min(range(len(ring)), key=lambda k: (round(d[k][0] - d[k][2], 7), k))


def _mouth(q, loop, t, front):
    m, hs = t["landmarks"]["mouth"], t["head_scale"]
    w, cz, full = 0.0245 * hs, m[2], t["lips"]
    y = lambda out: (lambda x, z: front(x, z) - out * hs * max(0.0, 1 - (abs(x) / (w * 1.05)) ** 2) ** 0.5)
    bow = lambda k: (lambda c, sn: hs * k * ((-0.0013 * math.exp(-(c / 0.22) ** 2)) if sn > 0 else 0.0))
    prev = loop
    side = min((q.v[i] for i in loop), key=lambda p: (round(abs(p[2] - cz), 6), -abs(p[0])))[0]
    ring = min(w * 1.22, 0.5 * (abs(side) + w * 1.02))  # inside its border, or the skin folds at the corners
    for rx, rz, yf, nm, d in ((ring, 0.0145 * hs, y(0.0), "mouth_ring", None), (w * 1.02, 0.0090 * hs * full, y(0.0008), "lips", bow(1.0)),
                              (w * 0.97, 0.0050 * hs * full, y(0.0020 * full), "lips", bow(0.7)), (w * 0.94, 0.0011 * hs, y(0.0008), "lips", None),
                              (w * 0.92, 0.0016 * hs, lambda x, z: front(x, z) + 0.0045 * hs, "lips", None)):
        cur = _around(q, prev, (0.0, cz), rx, rz, yf, 0.0, d)
        q.bridge(prev, cur, nm)
        prev = cur
    bag = _around(q, prev, (0.0, cz), w * 0.86, 0.010 * hs, lambda x, z: front(x, z) + 0.013 * hs)
    q.bridge(prev, bag, "mouth_bag")
    q.cap(bag, 5, "mouth_bag", lambda p, k: p + np.array([0, 0.016 * hs * min(1.0, k * 1.5), 0]), start=_wide(q, bag, 5))


def _wide(q, ring, nx):
    """Start of an nx-wide cap whose long sides run along X."""
    P = np.asarray([q.v[i] for i in ring])
    n = len(ring)
    ny = n // 2 - nx
    return min(range(n), key=lambda k: (round(-abs(P[(k + nx) % n][0] - P[k][0]) - abs(P[(k + 2 * nx + ny) % n][0] - P[(k + nx + ny) % n][0])
                                              + abs(P[(k + nx + ny) % n][0] - P[(k + nx) % n][0]), 7), k))


def _ear(q, loop, t, s, name):
    """A border of 8 on the skull, a neck, the rim and the hollow. The border
    is the contract: another ear with 8 fits."""
    e, hs = t["landmarks"]["ear_l"], t["head_scale"]
    P = np.asarray([q.v[i] for i in loop])
    c = P.mean(0)
    out = _unit([s * 0.80, 0.52, 0.0])
    fwd = _unit([-s * 0.42, -0.90, 0.10])
    up = _unit(np.cross(fwd, out)) * (1 if np.cross(fwd, out)[2] > 0 else -1)
    fwd = _unit(np.cross(up, out)) * (1 if np.dot(np.cross(up, out), fwd) > 0 else -1)
    ang = np.unwrap([math.atan2(np.dot(p - c, up), np.dot(p - c, fwd)) for p in P])
    turn = 1.0 if ang[-1] > ang[0] else -1.0
    even = np.mean(ang - turn * np.arange(8) * math.pi / 4) + turn * np.arange(8) * math.pi / 4
    prev = loop
    o = np.array([c[0], e[1], e[2]])
    for h, rx, rz, dx, dz in ((0.004, 0.0105, 0.0205, 0.0, 0.0), (0.013, 0.0145, 0.0285, -0.004, 0.003), (0.0185, 0.0150, 0.0290, -0.0045, 0.0035),
                              (0.0170, 0.0105, 0.0225, -0.003, 0.0035)):
        pts = []
        for a in even:
            lobe = 1.0 - 0.30 * max(0.0, -math.sin(a))  # narrower toward the lobe
            pts.append(o + out * h * hs + fwd * (math.cos(a) * rx * lobe + dx) * hs + up * (math.sin(a) * rz + dz) * hs)
        cur = q.add(pts)
        q.bridge(prev, cur, name)
        prev = cur
    q.cap(prev, 2, name, lambda p, k: p - out * 0.007 * hs, start=_square(q, prev))


# ---- joints -----------------------------------------------------------------
def body_joints(t):
    """Where the joints are, by their VRM 1.0 names: {name: {head, tail, kind}}.
    `kind` says how a joint should be cut: bend (rings across) or none."""
    lm = t["landmarks"]
    P = {k: np.asarray(v, float) for k, v in lm.items()}
    c = lambda y, z: np.array([0.0, y, z])
    hips = c(0.004, 0.5 * (P["hip_l"][2] + P["waist"][2]) - 0.02 * t["body_scale"])
    spine = c(0.004, P["waist"][2])
    chest = c(0.006, P["waist"][2] + 0.45 * (P["armpit_l"][2] - P["waist"][2]))
    upper = c(0.010, P["armpit_l"][2] - 0.02 * t["body_scale"])
    J = {"hips": (hips, spine, "none"), "spine": (spine, chest, "none"), "chest": (chest, upper, "none"),
         "upperChest": (upper, P["neck"] * [0, 1, 1], "none"), "neck": (P["neck"], P["neck_top"], "none"), "head": (P["neck_top"], P["skull_top"], "none")}
    for s, side in ((1, "left"), (-1, "right")):
        m = lambda k: _sided(P[k], s)
        collar = np.array([0.028 * t["body_scale"] * s, 0.004, 0.5 * (P["shoulder_l"][2] + P["neck"][2])])
        J[f"{side}Shoulder"] = (collar, m("shoulder_l"), "none")
        J[f"{side}UpperArm"] = (m("shoulder_l"), m("elbow_l"), "bend")
        J[f"{side}LowerArm"] = (m("elbow_l"), m("wrist_l"), "bend")
        J[f"{side}Hand"] = (m("wrist_l"), m("wrist_l") * 0.5 + m("fingertip_l") * 0.5, "bend")
        J[f"{side}UpperLeg"] = (m("hip_l"), m("knee_l"), "bend")
        J[f"{side}LowerLeg"] = (m("knee_l"), m("ankle_l"), "bend")
        ball = m("ball_l") + [0, 0, 0.018 * t["body_scale"]]
        J[f"{side}Foot"] = (m("ankle_l"), ball, "bend")
        J[f"{side}Toes"] = (ball, m("toe_l") + [0, 0, 0.012 * t["body_scale"]], "bend")
    return {k: {"head": [float(x) for x in a], "tail": [float(x) for x in b], "kind": kind} for k, (a, b, kind) in J.items()}


# ---- whole bodies and single parts ------------------------------------------
def body_quads(t, tier="full", hands=True, head=True):
    """The body as (`Quads`, joints). `hands` / `head` False leave the border open."""
    q, J = Quads(), body_joints(t)
    arms, legs, neck = _torso(q, t, tier)
    q.borders = {}
    for s, L in ((1, "l"), (-1, "r")):
        ring = _arm(q, arms[s], t, tier, s)
        q.borders[f"wrist_{L}"] = ring
        if hands:
            _hand(q, ring, t, s, J) if TIERS[tier]["fingers"] else _mitten(q, ring, t, s)
        ring = _leg(q, legs[s], t, tier, s)
        q.borders[f"ankle_{L}"] = ring
        _foot(q, ring, t, tier, s)
    q.borders["neck"] = neck
    if head:
        _head(q, neck, t, tier, J)
    return q, J


def body(t, tier="full", name="body", hands=True, head=True):
    """The body as one object: attribute `region` on the faces, with the names
    in `trino_regions`; the joints in `trino_joints`."""
    q, J = body_quads(t, tier, hands, head)
    return q.object(name, J)


def part(name, t, tier="full", side="l"):
    """One part alone with its border open: hand, arm, leg, foot, torso, head."""
    q, J = body_quads(t, tier)
    L = side
    sets = {
        "hand": ("palm", "web", "thumb", "index", "middle", "ring", "little", "fingers"),
        "arm": ("shoulder", "upper_arm", "elbow", "forearm", "wrist"), "leg": ("thigh", "knee", "shin", "ankle"),
        "foot": ("heel", "foot", "ball", "toes"), "torso": ("pelvis", "waist", "chest", "shoulder", "crotch"),
        "head": ("neck", "jaw", "face", "scalp", "socket", "lid", "eyeball", "lips", "mouth_ring", "mouth_bag", "ear"),
    }[name]
    keep = []
    for i, nm in enumerate(q.names):
        stem, _, tail = nm.rpartition("_")
        sided = tail in ("l", "r") and stem
        if name in ("hand", "arm", "leg", "foot"):
            want = sided and tail == L and stem in sets
        else:
            want = (stem if sided else nm) in sets and (not sided or name == "head")
        if want:
            keep.append(i)
    faces = [(f, r) for f, r in zip(q.f, q.r) if r in keep]
    used = sorted({i for f, _ in faces for i in f})
    at = {v: k for k, v in enumerate(used)}
    out = Quads()
    out.names = q.names
    out.v = [q.v[i] for i in used]
    out.f = [tuple(at[i] for i in f) for f, _ in faces]
    out.r = [r for _, r in faces]
    return out.object(f"{name}_{side}" if name in ("hand", "arm", "leg", "foot") else name, J)


def _piece(rings, name, joint):
    """A closed rigid piece from rings of one count: fans of triangles close it."""
    v = [tuple(float(c) for c in p) for r in rings for p in r]
    n = len(rings[0])
    f = [(k * n + i, k * n + (i + 1) % n, (k + 1) * n + (i + 1) % n, (k + 1) * n + i) for k in range(len(rings) - 1) for i in range(n)]
    f += [tuple(range(n)), tuple(range((len(rings) - 1) * n, len(rings) * n))]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    bm = bmesh.new()
    bm.from_mesh(me)
    bmesh.ops.triangulate(bm, faces=bm.faces)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(me)
    bm.free()
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    o["trino_joint"] = joint
    return o


def body_parts(t):
    """The N64's body: 15 closed rigid pieces, one joint each, every end inside
    its neighbour. No fingers and no face: a texture or a few triangles say it."""
    lm, k = t["landmarks"], t["body_scale"]
    out = []

    def sec(c, axis, a, b, n, turn=0.5, depth=(0, 1, 0)):
        u, v = _frame(axis, depth)
        return [np.asarray(c) + u * a * math.cos((i + turn) * 2 * math.pi / n) + v * b * math.sin((i + turn) * 2 * math.pi / n) for i in range(n)]

    def ell(z, rx, ry, cy, n=8):
        g = 1 / math.cos(math.pi / n) ** 0.5  # an inscribed polygon looks thin
        return [(rx * g * math.sin((i + 0.5) * 2 * math.pi / n), cy - ry * g * math.cos((i + 0.5) * 2 * math.pi / n), z) for i in range(n)]

    T = np.asarray(t["torso"])
    at = lambda z: [float(np.interp(z, T[:, 0], T[:, c])) for c in (1, 2, 3)]
    waist, chest, sh, neck = lm["waist"][2], lm["armpit_l"][2], lm["shoulder_l"][2], lm["neck"][2]
    rows = [(waist - 0.02 * k, 0.96), (chest - 0.02 * k, 1.0), (sh + 0.004 * k, 1.12), (neck + 0.012 * k, 0.94)]
    trunk = [ell(z, *[v * (m if i < 2 else 1) for i, v in enumerate(at(z))]) for z, m in rows]
    trunk.append(ell(lm["neck_top"][2] + 0.035 * t["head_scale"], *[v * 0.88 for v in at(neck + 0.012 * k)[:2]], lm["neck_top"][1]))
    out.append(_piece(trunk, "torso", "chest"))
    hipz = lm["hip_l"][2]
    out.append(_piece([ell(lm["crotch"][2] - 0.01 * k, *[v * m for v, m in zip(at(hipz), (0.70, 0.8, 1))]), ell(hipz - 0.035 * k, *[v * m for v, m in zip(at(hipz), (1.02, 1.02, 1))]),
                       ell(waist + 0.015 * k, *[v * m for v, m in zip(at(waist), (0.93, 0.93, 1))])], "pelvis", "hips"))
    radii, front, shape, H = _face_shape(t)
    chin = lm["chin"][2]
    hr = []
    for f, m in ((0.02, 0.92), (0.30, 1.0), (0.62, 1.03), (0.93, 0.80)):
        rx, ry, cy = radii(chin + H * f)
        hr.append(ell(chin + H * f, rx * m, ry * m, cy, 7))
    out.append(_piece(hr, "head", "head"))
    for s, side in ((1, "left"), (-1, "right")):
        P = {n: _sided(lm[n], s) for n in ("shoulder_l", "elbow_l", "wrist_l", "fingertip_l", "hip_l", "knee_l", "ankle_l", "heel_l", "toe_l")}
        g = 1.12  # five sides for a round limb
        limb = lambda a, b, r0, r1, o0, o1: [sec(a + (b - a) * o0, b - a, r0[0] * g, r0[1] * g, 5), sec(a + (b - a) * o1, b - a, r1[0] * g, r1[1] * g, 5)]
        ua, fa, th, sn = t["upper_arm"], t["forearm"], t["thigh"], t["shin"]
        a = P["elbow_l"] - P["shoulder_l"]
        top = sec(P["shoulder_l"] - a * 0.10 - np.array([0, 0, 0.020 * k]), _unit(a) + np.array([0.25 * s, 0, 0]), ua[0][1] * g * 0.92, ua[0][2] * g * 1.02, 5)
        out.append(_piece([top, limb(P["shoulder_l"], P["elbow_l"], ua[1][1:], t["elbow"], 0.0, 1.06)[1]], f"{side}_upper_arm", f"{side}UpperArm"))
        out.append(_piece(limb(P["elbow_l"], P["wrist_l"], fa[1][1:], t["wrist"], -0.04, 1.03), f"{side}_forearm", f"{side}LowerArm"))
        wr, along, wide, back = _hand_frame(t, s)
        h = t["hand"]
        out.append(_piece([[wr + along * h["length"] * f + wide * x * h["width"] * w + back * y * h["thick"] * th_ for x, y in ((-1, 1), (1, 1), (1, -1), (-1, -1))]
                           for f, w, th_ in ((-0.03, 0.62, 1.0), (0.80, 0.88, 0.9))], f"{side}_hand", f"{side}Hand"))
        out.append(_piece(limb(P["hip_l"], P["knee_l"], th[0][1:], t["knee"], 0.07, 1.05), f"{side}_thigh", f"{side}UpperLeg"))
        out.append(_piece(limb(P["knee_l"], P["ankle_l"], sn[1][1:], t["ankle"], -0.03, 1.02), f"{side}_shin", f"{side}LowerLeg"))
        an, heel, toe = P["ankle_l"], P["heel_l"], P["toe_l"]
        w = 0.040 * k
        lo = [(an[0] - w * .8, heel[1], 0), (an[0] + w * .8, heel[1], 0), (toe[0] + w, toe[1], 0), (toe[0] - w, toe[1], 0)]
        hi = [(an[0] - w * .75, heel[1] - 0.004 * k, 0.085 * k), (an[0] + w * .75, heel[1] - 0.004 * k, 0.085 * k),
              (toe[0] + w * .8, toe[1] + 0.012 * k, 0.026 * k), (toe[0] - w * .8, toe[1] + 0.012 * k, 0.026 * k)]
        out.append(_piece([lo, hi], f"{side}_foot", f"{side}Foot"))
    return out


def _read(o):
    """(vertices, faces, region name of each face, unit normals of the vertices)."""
    me = o.data
    co = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    names = json.loads(o.get("trino_regions", '["none"]'))
    reg = np.zeros(len(me.polygons), int)
    if "region" in me.attributes:
        me.attributes["region"].data.foreach_get("value", reg)
    n = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("normal", n)
    return co, [tuple(p.vertices) for p in me.polygons], [names[r] for r in reg], n.reshape(-1, 3)


def quad_report(o):
    """{verts, quads, tris, borders, valences, islands}: a first look before `topo_check`."""
    bm = bmesh.new()
    bm.from_mesh(o.data)
    val = {}
    for v in bm.verts:
        val[len(v.link_edges)] = val.get(len(v.link_edges), 0) + 1
    seen, islands = set(), 0
    for v in bm.verts:
        if v.index in seen:
            continue
        islands += 1
        todo = [v]
        seen.add(v.index)
        while todo:
            for e in todo.pop().link_edges:
                for w in e.verts:
                    if w.index not in seen:
                        seen.add(w.index)
                        todo.append(w)
    r = {"verts": len(bm.verts), "quads": sum(len(f.verts) == 4 for f in bm.faces), "faces": len(bm.faces),
         "tris": sum(len(f.verts) - 2 for f in bm.faces), "open_edges": sum(e.is_boundary for e in bm.edges),
         "bad_edges": sum(len(e.link_faces) > 2 for e in bm.edges), "valences": dict(sorted(val.items())), "islands": islands}
    bm.free()
    return r
