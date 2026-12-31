# Hair made of guides (issue #398): a cap over the skull, curves from named
# areas of the head, solid locks or cards along them, and the check.
#
# Load after body_tools, into the same namespace:
#   ns = {}
#   for f in ("body_tools", "hair_tools"):
#       exec(open(f"{repo}/tools/blender/{f}.py", encoding="utf-8").read(), ns)
#
#   head = ns["part"]("head", t)
#   hair = ns["hair"](head, t, ns["STYLES"]["short"], tier="full", seed=1)   # one object
#   print(ns["hair_check"](hair, head))
#
# or step by step: scalp -> guides -> locks (solid, for the stylized look and
# the consoles) or cards (strips with UVs, cut out by a texture's alpha).
#
# A style is a table of areas. Angles are degrees on the skull: `az` from the
# face (0) to the left (90) to the nape (180); `el` up from the eyes' level.
# Lengths are in heads (chin to crown = 1), so a style fits every build.
import bpy, math
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree

STYLES = {
    # area: roots = rows of (az from, az to, el, how many), the lower row first
    # (the upper one lies over it); flow = the way it combs, in the head's axes
    # (left, back, up), or "down" = away from the crown; sweep = turned to one
    # side; hang = how much its weight pulls; wide in heads.
    "short": {
        "line": 24.0,
        "back": {"roots": [(112, 248, 22, 7), (104, 256, 66, 7)], "len": 0.52, "flow": "down", "width": 0.27, "hang": 0.7, "lift": 0.022},
        "sides": {"roots": [(56, 112, 36, 4), (-112, -56, 36, 4), (48, 108, 68, 3), (-108, -48, 68, 3)], "len": 0.46, "flow": "down", "width": 0.22,
                  "hang": 0.8, "lift": 0.018},
        "fringe": {"roots": [(-54, 58, 54, 7), (-62, 66, 76, 5)], "len": 0.41, "flow": "down", "sweep": 0.35, "width": 0.24, "hang": 0.7, "lift": 0.030},
    },
    "tied": {
        "line": 26.0,
        "swept": {"roots": [(-128, 128, 22, 10), (-105, 105, 44, 9), (-75, 75, 62, 7)], "len": 0.66, "to": (180, 26), "width": 0.20, "hang": 0.0,
                  "lift": 0.012},
        "fringe": {"roots": [(-30, 44, 50, 4)], "len": 0.40, "flow": "down", "sweep": 0.8, "width": 0.17, "hang": 0.75, "lift": 0.026},
        "tail": {"roots": [(166, 194, 24, 3), (171, 189, 31, 2)], "len": 1.05, "flow": (0.0, 1.0, -0.2), "width": 0.26, "hang": 0.85, "lift": 0.060,
                 "free": True},
    },
    "long": {
        "line": 24.0,
        "back": {"roots": [(108, 252, 18, 8), (104, 256, 66, 7)], "len": 1.30, "flow": "down", "width": 0.27, "hang": 0.9, "lift": 0.026},
        "sides": {"roots": [(60, 112, 40, 4), (-112, -60, 40, 4), (44, 106, 68, 3), (-106, -44, 68, 3)], "len": 1.20, "flow": "down", "width": 0.22,
                  "hang": 0.95, "lift": 0.026},
        "fringe": {"roots": [(-44, 48, 54, 6), (-52, 56, 76, 4)], "len": 0.42, "flow": "down", "sweep": 0.45, "width": 0.22, "hang": 0.75, "lift": 0.030},
    },
}


class _Skull:
    """The head as a solid to stand off: nearest point, inside or not. Give the
    whole body when the hair reaches the shoulders."""

    def __init__(self, head, t):
        me = head.data
        self.co = np.empty(len(me.vertices) * 3)
        me.vertices.foreach_get("co", self.co)
        self.co = self.co.reshape(-1, 3)
        names = _region_names(head)
        reg = np.zeros(len(me.polygons), int)
        if "region" in me.attributes:
            me.attributes["region"].data.foreach_get("value", reg)
        solid = [i for i, p in enumerate(me.polygons) if not names[reg[i]].startswith(("eyeball", "ear", "lid", "mouth_bag"))]
        self.faces = [tuple(me.polygons[i].vertices) for i in solid]
        self.face_region = [names[reg[i]] for i in solid]
        self.tree = BVHTree.FromPolygons([Vector(c) for c in self.co], self.faces)
        lm = t["landmarks"]
        self.H = lm["skull_top"][2] - lm["chin"][2]
        self.center = np.array([0.0, lm["skull_top"][1], lm["eye_l"][2] + 0.03 * self.H])

    def out(self, az, el):
        a, e = math.radians(az), math.radians(el)
        return np.array([math.sin(a) * math.cos(e), -math.cos(a) * math.cos(e), math.sin(e)])

    def surface(self, d):
        """Where the ray from the middle of the skull leaves it, and the normal."""
        far = self.center + np.asarray(d) * self.H * 3
        hit = self.tree.ray_cast(Vector(far), Vector(-np.asarray(d)))
        if hit[0] is None:
            return self.center + np.asarray(d) * 0.4 * self.H, np.asarray(d)
        return np.array(hit[0]), np.asarray(d)

    def dist(self, p):
        """Signed: negative inside, by the nearest face's side."""
        c, n, _, d = self.tree.find_nearest(Vector(p))
        inside = (Vector(p) - c).dot(n) < 0
        return (-d if inside else d), np.array(c), np.array(n)

    def on_head(self, c):
        return c[2] > self.center[2] - 0.95 * self.H

    def push(self, p, lift):
        for _ in range(3):  # a corner may push it into the next face
            d, c, n = self.dist(p)
            if d >= lift * 0.98:
                break
            p = c + n * lift
        return p


def _region_names(o):
    return json.loads(o.get("trino_regions", '["none"]'))


def scalp(head, t, line=24.0, lift=0.004):
    """A cap a little over the skull, so no gap between locks shows skin:
    `(Quads)` of the head's own faces above the hair line. `line` is the
    elevation of the line at the forehead; it falls to the nape behind the ears."""
    s = _Skull(head, t)
    q = Quads()
    keep = []
    for f, r in zip(s.faces, s.face_region):
        if r not in ("scalp", "face"):
            continue
        ok = True
        for i in f:
            d = s.co[i] - s.center
            az = abs(math.degrees(math.atan2(d[0], -d[1])))
            el = math.degrees(math.asin(d[2] / (np.linalg.norm(d) + 1e-9)))
            limit = line if az < 45 else line + (2 - line) * min(1, (az - 45) / 35) if az < 100 else 2 - 34 * min(1, (az - 100) / 40)
            ok = ok and el >= limit
        if ok:
            keep.append(f)
    used = sorted({i for f in keep for i in f})
    n = np.zeros((len(s.co), 3))
    for f in s.faces:
        p = s.co[list(f)]
        m = np.cross(p[2] - p[0], p[3 % len(f)] - p[1])
        n[list(f)] += m * (1 if np.dot(m, p.mean(0) - s.center) > 0 else -1)
    n /= np.linalg.norm(n, axis=1, keepdims=True) + 1e-12
    at = {i: k for k, i in enumerate(used)}
    q.add([s.co[i] + n[i] * lift * s.H / 0.26 for i in used])
    count = {}
    for f in keep:
        ids = [at[i] for i in f]
        q.face(ids, "scalp_cap")
        for a, b in zip(ids, ids[1:] + ids[:1]):
            count[(a, b)] = count.get((a, b), 0) + 1
    rim = [(a, b) for (a, b) in count if (b, a) not in count]
    low = {}
    for a, b in rim:  # the edge turns into the skin: the cap has no open side to see through
        for i in (a, b):
            if i not in low:
                low[i] = q.add([s.co[used[i]] - n[used[i]] * lift * 0.5 * s.H / 0.26])[0]
        q.face((b, a, low[a], low[b]), "scalp_cap")
    return q


def guides(head, t, style, seed=1, steps=8):
    """The curves: [{"area", "points", "normals", "width", "free"}], root first."""
    s = _Skull(head, t)
    rng = np.random.default_rng(seed)
    out = []
    for area, a in style.items():
        if not isinstance(a, dict):
            continue
        for row, (az0, az1, el, count) in enumerate(a["roots"]):
            for k in range(count):
                f = (k + 0.5) / count
                jig = rng.uniform(-1, 1, 5)
                az = az0 + (az1 - az0) * f + jig[0] * 3
                e = el + jig[1] * 3
                p, up = s.surface(s.out(az, e))
                length = a["len"] * s.H * (1 + 0.14 * jig[2])
                lift = a["lift"] * s.H * (0.75 + 0.35 * row + 0.25 * jig[3])
                if "to" in a:
                    end = s.surface(s.out(*a["to"]))[0]
                pts, nrm, d0 = [], [], 0.0
                step = length / steps
                flow = a.get("flow", (0, 0, -1))
                if isinstance(flow, str):
                    side = math.radians(az) + a.get("sweep", 0.0)
                    flow = (math.sin(side), -math.cos(side), -0.35)
                flow = np.asarray(flow, float)
                for i in range(steps + 1):
                    w = i / steps
                    h = lift * (0.25 + 0.75 * math.sin(math.pi * min(1.0, w * 1.4 + 0.12)) ** 0.8) if not a.get("free") else lift
                    p = s.push(p, max(h, 0.012 * s.H))
                    d, c, n = s.dist(p)
                    # A step along one flat face leaves the next one: over a dome
                    # the lock lies back down, or it floats beside the head.
                    if d > 1.3 * max(h, 0.012 * s.H) and n[2] > -0.15 and not (a.get("free") or "to" in a):
                        p = c + (p - c) / d * 1.3 * max(h, 0.012 * s.H)
                        d, c, n = s.dist(p)
                    d0 = d
                    if i > 1 and not s.on_head(c) and d < 0.10 * s.H and p[2] < s.center[2] - 0.6 * s.H:
                        break  # it rests on the shoulder: the end of the lock
                    pts.append(p.copy())
                    nrm.append(n)
                    g = a["hang"] * min(1.0, w * 1.5 if d0 < 0.06 * s.H else w * 5)
                    want = (end - p) if "to" in a else flow * (1 - g) + np.array([0.06 * jig[4], 0, -1.0]) * g
                    if "to" in a and np.linalg.norm(end - p) < step:
                        want = np.array([0, 0.6, -1.0])
                    if d < 0.12 * s.H:  # along the skin while it is near it
                        want = want - n * np.dot(want, n)
                    p = p + want / (np.linalg.norm(want) + 1e-9) * step
                if len(pts) < 3:
                    continue
                out.append({"area": area, "points": np.array(pts), "normals": np.array(nrm),
                            "width": a["width"] * s.H * (1 + 0.16 * jig[0]), "free": bool(a.get("free"))})
    return out


def _frames(g):
    p, n = g["points"], g["normals"]
    tan = np.gradient(p, axis=0)
    tan /= np.linalg.norm(tan, axis=1, keepdims=True) + 1e-9
    side = np.cross(tan, n)
    side /= np.linalg.norm(side, axis=1, keepdims=True) + 1e-9
    for i in range(1, len(side)):  # no flips along the curve
        if np.dot(side[i], side[i - 1]) < 0:
            side[i] = -side[i]
        side[i] = side[i] * 0.6 + side[i - 1] * 0.4
        side[i] /= np.linalg.norm(side[i]) + 1e-9
    up = np.cross(side, tan)
    up *= np.where(np.sum(up * n, axis=1) < 0, -1, 1)[:, None]
    return tan, side, up


def _resample(g, segs):
    k = np.linspace(0, len(g["points"]) - 1, segs + 1)
    i = np.minimum(k.astype(int), len(g["points"]) - 2)
    w = (k - i)[:, None]
    return {**g, **{c: g[c][i] * (1 - w) + g[c][i + 1] * w for c in ("points", "normals")}}


def locks(q, curves, segs=5, thick=0.20, root=0.72, belly=0.35, name="hair"):
    """Solid locks: four-sided, thickest near the root, ending in a point. Each
    is closed, so nothing shows from below."""
    for g in curves:
        g = _resample(g, segs)
        tan, side, up = _frames(g)
        prev = None
        for i in range(segs):
            w = i / segs
            r = g["width"] * 0.5 * (root + (1 - root) * min(1, w / belly)) * (1 - max(0, (w - belly) / (1 - belly)) ** 1.9 * 0.90)
            c = g["points"][i]
            cur = q.add([c + side[i] * r, c + up[i] * r * thick * 1.5, c - side[i] * r, c - up[i] * r * thick * 0.6])
            if prev is None:
                q.face(cur[::-1], name)
            else:
                q.bridge(prev, cur, name)
            prev = cur
        tip = q.add([g["points"][-1]])[0]
        for k in range(4):
            q.face((prev[k], prev[(k + 1) % 4], tip), name)
    return q


def cards(q, curves, segs=4, atlas=4, name="hair_card", layers=((1.0, 0.0), (0.72, 0.006)), seed=1):
    """Strips with UVs, in layers: (share of the width, height over the guide in
    meters). Each takes one of `atlas` columns; V runs from root (0) to tip (1).
    `q.uv` holds the corner UVs by face index."""
    rng = np.random.default_rng(seed)
    q.uv = getattr(q, "uv", {})
    q.shade = getattr(q, "shade", {})
    for li, (share, over) in enumerate(layers):
        for g0 in curves:
            g = _resample(g0, segs)
            tan, side, up = _frames(g)
            col = int(rng.integers(atlas))
            bend = 0.16
            prev = None
            for i in range(segs + 1):
                w = g["width"] * 0.62 * share
                c = g["points"][i] + up[i] * over
                cur = q.add([c + side[i] * w - up[i] * w * bend, c + up[i] * w * bend, c - side[i] * w - up[i] * w * bend])
                for v in cur:  # the lower layer is darker: depth without a texture
                    q.shade[v] = (0.72 if li == 0 else 1.0) * (0.80 + 0.20 * i / segs)
                if prev:
                    for k in range(2):
                        q.uv[len(q.f)] = [((col + (k + a) / 2) / atlas, (i - 1 + b) / segs) for a, b in ((0, 0), (1, 0), (1, 1), (0, 1))]
                        q.face((prev[k], prev[k + 1], cur[k + 1], cur[k]), name)
                prev = cur
    return q


def hair(head, t, style, tier="full", seed=1, kind="locks", name="hair"):
    """A whole style on a head. `tier`: full (PC, Web), low (3DS), parts (N64:
    the cap with a few big locks). `kind`: locks or cards (full only)."""
    if isinstance(style, str):
        style = STYLES[style]
    q = scalp(head, t, style.get("line", 24.0), 0.004 if tier == "full" else 0.008)
    cap_faces = len(q.f)
    curves = guides(head, t, style, seed)
    if tier == "parts":  # one lock where three were
        curves = [{**g, "width": g["width"] * 1.7} for i, g in enumerate(curves) if i % 3 == 1]
    elif tier == "low":
        curves = [{**g, "width": g["width"] * 1.3} for i, g in enumerate(curves) if i % 2 == 0]
    loose = [g for i, l in enumerate(style.get("loose", ())) for g in [_loose(_Skull(head, t), l, i)]]
    if kind == "cards" and tier == "full":
        cards(q, curves, seed=seed)
    else:
        locks(q, curves, segs={"full": 5, "low": 3, "parts": 2}[tier])
    for i, g in enumerate(loose):
        locks(q, [g], segs={"full": 7, "low": 4, "parts": 3}[tier], name=f"lock_{i + 1}")
    s, cap = _Skull(head, t), {i for f, r in zip(q.f, q.r) if q.names[r] == "scalp_cap" for i in f}
    for i in range(len(q.v)):  # a wide lock's edges may dip where its middle doesn't
        if i not in cap:
            q.v[i] = tuple(float(c) for c in s.push(np.asarray(q.v[i]), 0.0015))
    o = q.object(name, first=cap_faces)
    if loose:
        o["trino_locks"] = json.dumps([_resample(g, 3)["points"].tolist() for g in loose])
    if getattr(q, "uv", None):
        uv = o.data.uv_layers.new(name="UVMap")
        for p in o.data.polygons:
            for k, loop in enumerate(p.loop_indices):
                c = q.uv.get(p.index)
                uv.data[loop].uv = _corner_uv(q, p, k, c) if c else (0, 0)
        col = o.data.color_attributes.new("Shade", 'FLOAT_COLOR', 'POINT')
        for i in range(len(q.v)):
            s = q.shade.get(i, 0.62)
            col.data[i].color = (s, s, s, 1)
    return o


def _loose(s, l, i):
    """One lock that stands free: from `root` (azimuth, elevation in degrees)
    through `through` to the tip, both in heads from the middle (left, front, up)."""
    p, n = s.surface(s.out(*l["root"]))
    at = [np.asarray(p, float)] + [s.center + np.array([q[0], -q[1], q[2]]) * s.H for q in l["through"]]
    k = np.linspace(0, len(at) - 1, 10)
    pts = []
    for x in k:  # Catmull-Rom through them
        j = min(int(x), len(at) - 2)
        a, b, c, d, w = at[max(0, j - 1)], at[j], at[j + 1], at[min(len(at) - 1, j + 2)], x - j
        pts.append(0.5 * (2 * b + (c - a) * w + (2 * a - 5 * b + 4 * c - d) * w ** 2 + (3 * b - a - 3 * c + d) * w ** 3))
    pts = np.array(pts)
    out = pts - s.center
    return {"area": f"lock_{i + 1}", "points": pts, "normals": out / np.linalg.norm(out, axis=1, keepdims=True), "width": l.get("width", 0.12) * s.H, "free": True}


def lock_joints(o, links=2, parent="head"):
    """Joints down each loose lock: `hair_lock_<n>_<link>`, for springs (#399)."""
    J = {}
    for i, pts in enumerate(json.loads(o.get("trino_locks", "[]"))):
        P = np.asarray(pts)
        at = [P[int(k)] * (1 - k % 1) + P[min(int(k) + 1, len(P) - 1)] * (k % 1) for k in np.linspace(0, len(P) - 1, links + 1)]
        prev = parent
        for k in range(links):
            n = f"hair_lock_{i + 1}_{k + 1}"
            J[n] = {"head": at[k].tolist(), "tail": at[k + 1].tolist(), "parent": prev, "kind": "spring"}
            prev = n
    return J


def hair_weights(o, J=None, parent="head"):
    """All of it on the head, and the loose locks on their joints."""
    names = json.loads(o["trino_regions"])
    reg = [names[a.value] for a in o.data.attributes["region"].data]
    for g in list(o.vertex_groups):
        o.vertex_groups.remove(g)
    o.vertex_groups.new(name=parent).add(range(len(o.data.vertices)), 1.0, 'REPLACE')
    J = J or {}
    locks_ = {}
    for p in o.data.polygons:
        if reg[p.index].startswith("lock_"):
            locks_.setdefault(reg[p.index][5:], set()).update(p.vertices)
    for l, ids in locks_.items():
        chain = [n for n in J if n.startswith(f"hair_lock_{l}_")]
        if not chain:
            continue
        P = np.array([J[n]["head"] for n in chain] + [J[chain[-1]]["tail"]])
        for i in ids:
            p = np.array(o.data.vertices[i].co)
            best = (9.0, 0.0)
            for k in range(len(chain)):
                d = P[k + 1] - P[k]
                w = float(np.clip(np.dot(p - P[k], d) / np.dot(d, d), 0, 1))
                best = min(best, (float(np.linalg.norm(P[k] + d * w - p)), k + w))
            x = best[1]
            mix = {parent: max(0.0, 1 - x / 0.35)}
            for k, n in enumerate(chain):  # a tent about the middle of each link, the last one flat
                w = max(0.0, 1 - abs(x - (k + .5))) if k + 1 < len(chain) or x < k + .5 else 1.0
                mix[n] = (1.0 if k == 0 and x < .5 else w) * (1 - mix[parent])
            total = sum(mix.values()) or 1.0
            kept = [(n, w) for n, w in mix.items() if w / total > 0.004]
            total = sum(w for _, w in kept) or 1.0
            o.vertex_groups[parent].remove([i])
            for n, w in kept:
                (o.vertex_groups.get(n) or o.vertex_groups.new(name=n)).add([i], w / total, 'REPLACE')


def _corner_uv(q, p, k, c):
    """The corner's UV by vertex: turning a face around moves its corners."""
    return c[q.f[p.index].index(p.vertices[k])]


def hair_check(hair_obj, head, t, views=24, clear=0.0, stand_off=None):
    """Is skin seen where hair should be, from `views` directions around? How
    near is hair to the skin, how many cards are seen edge-on, how many
    layers of them overlap, how many triangles? {ok, findings, numbers}."""
    s = _Skull(head, t)
    me = hair_obj.data
    co = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    faces = [tuple(p.vertices) for p in me.polygons]
    names = _region_names(hair_obj)
    reg = [names[me.attributes["region"].data[i].value] for i in range(len(faces))]
    tree = BVHTree.FromPolygons([Vector(c) for c in co], faces)
    # Points of the skull well inside the hair line.
    pts = []
    for f, r in zip(s.faces, s.face_region):
        c = s.co[list(f)].mean(0)
        d = (c - s.center) / np.linalg.norm(c - s.center)
        az, el = abs(math.degrees(math.atan2(d[0], -d[1]))), math.degrees(math.asin(d[2]))
        if r == "scalp" and el > (34 if az < 60 else 14):
            pts.append((c, d))
    seen, cast, layers, edge, cardhits = 0, 0, [], 0, 0
    worst = None
    for k in range(views):
        z = 0.75 - 1.05 * (k + 0.5) / views  # from above to a little below: a player's cameras
        a = k * 2.399963
        d = np.array([math.cos(a) * math.sqrt(1 - z * z), math.sin(a) * math.sqrt(1 - z * z), z])
        for c, n in pts:
            if np.dot(d, n) < 0.15:
                continue
            o = Vector(c + n * 1e-4)
            cast += 1
            hit = tree.ray_cast(o, Vector(d))
            if hit[0] is None:
                if s.tree.ray_cast(Vector(c + n * 1e-3), Vector(d))[0] is None:
                    seen += 1
                    worst = worst or (c.round(3).tolist(), d.round(2).tolist())
                continue
            count, p = 0, hit
            while p[0] is not None and count < 12:
                if reg[p[2]].endswith("card"):
                    count += 1
                    cardhits += 1
                    edge += abs(p[1].dot(Vector(d))) < 0.17
                p = tree.ray_cast(p[0] + Vector(d) * 1e-4, Vector(d))
            layers.append(count)
    loose = [i for i in range(len(co))]
    cap = {i for f, r in zip(faces, reg) if r == "scalp_cap" for i in f}
    ds = [s.dist(co[i])[0] for i in loose if i not in cap]
    near = min(ds) if ds else 0.0
    under = sum(d < clear - 0.0005 for d in ds)
    tris = sum(len(f) - 2 for f in faces)
    # Over the dome a lock lies on the others: one that stands off shows a gap from the side.
    over = [(s.dist(co[i]), i) for i in loose if i not in cap]
    far = max([d for (d, c, n), i in over if n[2] > -0.15 and c[2] > s.center[2]], default=0.0)
    findings = []
    if stand_off is not None and far > stand_off * s.H:
        findings.append(f"a lock floats {far * 100:.1f} cm off the head, over {stand_off * s.H * 100:.1f} cm: bring its curve closer")
    if seen:
        findings.append(f"skin seen through the hair on {seen} of {cast} rays, first at {worst[0]} looking from {worst[1]}")
    if under:
        findings.append(f"{under} hair vertices are inside the head, deepest {near * -100:.1f} cm")
    return {"ok": not findings, "findings": findings,
            "numbers": {"triangles": tris, "rays": cast, "skin_seen": seen, "nearest_cm": round(near * 100, 2), "farthest_cm": round(far * 100, 2),
                        "card_layers": round(float(np.mean(layers)), 2) if layers else 0.0,
                        "cards_edge_on": round(edge / max(1, cardhits), 3)}}
