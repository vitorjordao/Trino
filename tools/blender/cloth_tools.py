# Clothes made from the body they are worn on (issue #398).
#
# Load after body_tools, into the same namespace (see hair_tools.py):
#
#   body = ns["body"](t)
#   shirt = ns["garment"](body, ["chest", "waist", "shoulder", "upper_arm"], 0.006, name="shirt")
#   coat = ns["coat"](body, t, length=0.62, open_front=2, sleeves="upper_arm")
#   ns["hide_under"](body, [shirt, coat])          # the skin nobody sees goes
#   print(ns["clearance"](coat, body))             # in the pose the objects are in
#
# A garment is a copy of the body's own faces, moved out along the normals: its
# loops, its regions and so its weights already match, and it bends where the
# body bends. What hangs (a skirt, a coat's tail) goes on from its last ring,
# column by column, and is told apart by its region (`<name>_tail`): it is moved
# by `cloth_` joints, never by a leg.
import bpy, json, math
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree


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


def _stem(name):
    s, _, tail = name.rpartition("_")
    return s if s and tail in ("l", "r") else name


def _rims(faces):
    """The open borders as loops of vertices, each along its faces' direction."""
    side = {}
    for f in faces:
        for a, b in zip(f, f[1:] + f[:1]):
            side[(a, b)] = 1
    nxt = {}
    for a, b in side:
        if (b, a) not in side:
            nxt.setdefault(a, []).append(b)
    loops = []
    while nxt:
        a = min(nxt)
        loop, cur = [a], a
        while True:
            to = nxt[cur].pop(0)
            if not nxt[cur]:
                del nxt[cur]
            if to == a or to not in nxt:
                break
            loop.append(to)
            cur = to
        loops.append(loop)
    return loops


def _taken(body, regions, offset, cut=None, grow=None):
    """The body's faces of those regions, moved out: (points, faces, regions, body vertex of each)."""
    co, faces, reg, nrm = _read(body)
    keep = [i for i, r in enumerate(reg) if (_stem(r) in regions or r in regions) and not (cut and cut(co[list(faces[i])]))]
    used = sorted({i for k in keep for i in faces[k]})
    at = {v: k for k, v in enumerate(used)}
    off = (lambda p: offset) if not callable(offset) else offset
    pts = [co[i] + nrm[i] * off(co[i]) + (grow(co[i]) if grow else 0) for i in used]
    return pts, [tuple(at[i] for i in faces[k]) for k in keep], [reg[k] for k in keep], used, nrm


def _hem(q, loops, name, thick, normals, closed=True):
    """Borders turned inward: cloth has a thickness where it ends."""
    for loop in loops:
        inner = q.add([np.asarray(q.v[i]) - normals[i] * thick for i in loop])
        n = len(loop)
        for k in range(n if closed else n - 1):
            j = (k + 1) % n
            q.face((loop[j], loop[k], inner[k], inner[j]), name)


def garment(body, regions, offset=0.006, thick=0.004, name="cloth", cut=None, grow=None):
    """A shell from the body's own faces. `regions`: region names, with or
    without the side. `offset` in meters, or a function of the point. `cut(points of
    a face)` true leaves that face out (a neckline). The faces keep the body's
    regions, so the same weights fit; `trino_layer` holds the garment's name."""
    pts, faces, reg, used, nrm = _taken(body, regions, offset, cut, grow)
    q = Quads()
    q.add(pts)
    for f, r in zip(faces, reg):
        q.face(f, r)
    normals = {k: nrm[i] for k, i in enumerate(used)}
    _hem(q, _rims(q.f), "hem", thick, normals)
    o = q.object(name)
    o["trino_layer"] = name
    return o


def _fold(a, w, count, depth, seed):
    """How far a fold stands out at angle `a`, `w` of the way down. The folds
    start at nothing and widen; no two are the same."""
    rng = np.random.default_rng(seed)
    ph, am = rng.uniform(0, 2 * math.pi, 3), rng.uniform(0.7, 1.0, 3)
    s = am[0] * math.sin(count * a + ph[0]) + 0.35 * am[1] * math.sin((2 * count + 1) * a + ph[1]) + 0.3 * am[2] * math.sin(2 * a + ph[2])
    return depth * s * w ** 1.3


def _legs(co, faces, reg):
    """What a tail hangs around: the body without its arms and head."""
    keep = [f for f, r in zip(faces, reg) if _stem(r) in ("waist", "pelvis", "crotch", "thigh", "knee", "shin")]
    return BVHTree.FromPolygons([Vector(c) for c in co], keep)


def _tail(q, rim, normals, length, rows, flare, folds, depth, seed, name, thick, closed, legs, gap):
    """Rings down from a border, column by column, then a hem and an inside."""
    P = np.asarray([q.v[i] for i in rim])
    mid = P.mean(0)
    out = P - mid
    out[:, 2] = 0
    r0 = np.linalg.norm(out, axis=1, keepdims=True)
    out = out / (r0 + 1e-9)
    ang = np.arctan2(out[:, 0], -out[:, 1])
    prev, rings = rim, [rim]
    for k in range(1, rows + 1):
        w = k / rows
        pts = []
        for i in range(len(rim)):
            grow = flare * math.sin(0.5 * math.pi * min(1.0, 0.25 + w)) * w ** 0.8
            r = r0[i][0] + grow + _fold(ang[i], w, folds, depth, seed)
            z = P[i][2] + (P[:, 2].min() - P[i][2]) * w - length * w
            far = mid + out[i] * 3 * (r + 0.1)
            hit = legs.ray_cast(Vector((far[0], far[1], z)), Vector(-out[i]))[0]
            if hit is not None:  # never nearer to the hips and legs than `gap`
                r = max(r, float(np.dot(np.array(hit) - mid, out[i])) + gap)
            p = np.array([mid[0] + out[i][0] * r, mid[1] + out[i][1] * r, z])
            pts.append(p)
        cur = q.add(pts)
        q.bridge(prev, cur, name, closed=closed) if closed else [q.face((prev[i], prev[i + 1], cur[i + 1], cur[i]), name) for i in range(len(rim) - 1)]
        prev = cur
        rings.append(cur)
    for i, v in enumerate(prev):
        normals[v] = out[i]
    return rings


def skirt(body, t, length=0.45, rows=6, flare=0.10, folds=9, depth=0.014, offset=0.010, thick=0.004, seed=1, name="skirt", top=("waist",)):
    """A band around the waist and rings down from it. Closed around."""
    return coat(body, t, length=length, rows=rows, flare=flare, folds=folds, depth=depth, offset=offset, thick=thick, seed=seed, name=name,
                open_front=0, upper=top, sleeves=None)


def coat(body, t, length=0.55, rows=7, flare=0.10, folds=7, depth=0.016, offset=0.012, thick=0.005, open_front=2, sleeves="upper_arm",
         sleeve_grow=0.010, upper=("waist", "chest", "shoulder"), collar=0.0, seed=1, name="coat", lining=True):
    """A coat: the trunk (and sleeves) from the body's faces, open in front by
    `open_front` columns, a collar, and a tail of `length` meters below the waist
    with folds. The tail has an inside (`lining`), since a coat is seen from
    below and behind the opening. Regions: the body's, `<name>_tail`,
    `<name>_lining`, `<name>_collar`, `hem`."""
    regions = list(upper) + ([sleeves] if isinstance(sleeves, str) else list(sleeves or ()))
    lm, k = t["landmarks"], t["body_scale"]
    arm_x = lm["shoulder_l"][0]

    def grow(p):  # loose on the arm: more toward the cuff
        d = abs(p[0]) - arm_x
        if d <= 0 or not sleeves:
            return 0
        sh, el = np.asarray(lm["shoulder_l"]), np.asarray(lm["elbow_l"])
        s = 1 if p[0] > 0 else -1
        sh, el = sh * [s, 1, 1], el * [s, 1, 1]
        ax = (el - sh) / np.linalg.norm(el - sh)
        rad = (p - sh) - ax * np.dot(p - sh, ax)
        return rad / (np.linalg.norm(rad) + 1e-9) * sleeve_grow * min(1.0, max(0.0, np.dot(p - sh, ax) / np.linalg.norm(el - sh)))

    # The opening: the columns nearest to the middle of the front.
    co, faces, reg, _ = _read(body)
    legs = _legs(co, faces, reg)
    cols = _columns(body, t) if open_front else {}

    pts, fs, rs, used, nrm = _taken(body, regions, offset, None, grow)
    if open_front:
        skip = {c for c in range(-(open_front // 2), open_front - open_front // 2)}
        fs, rs = zip(*[(f, r) for f, r in zip(fs, rs) if cols.get(tuple(sorted(used[i] for i in f))) not in skip])
    q = Quads()
    q.add(pts)
    for f, r in zip(fs, rs):
        q.face(f, r)
    normals = {k_: nrm[i] for k_, i in enumerate(used)}
    loops = _rims(q.f)
    low = min(min(q.v[i][2] for f in q.f for i in f), 9)
    if open_front:  # one border runs up one side, around the neck, down the other and along the waist
        loops.sort(key=lambda l: -len(l))
        edge = loops[0]
        zs = np.asarray([q.v[i][2] for i in edge])
        base = _runs(edge, lambda i: q.v[i][2] < low + 0.012 * k)
        rest = _complement(edge, base)
        tail = _tail(q, base, normals, length, rows, flare * k, folds, depth * k, seed, f"{name}_tail", thick, False, legs, offset + thick)
        neck = _runs(edge, lambda i: q.v[i][2] > lm["shoulder_l"][2] + 0.035 * k)
        if collar:
            _collar(q, neck, normals, collar, name, thick)
        _inside(q, tail, normals, thick, name, lining)
        for loop in loops[1:]:
            _hem(q, [loop], "hem", thick, normals)
        for line in _split(rest, set(neck) if collar else set()):
            _hem(q, [line], "hem", thick, normals, closed=False)
    else:
        loops.sort(key=lambda l: np.mean([q.v[i][2] for i in l]))
        tail = _tail(q, loops[0], normals, length, rows, flare * k, folds, depth * k, seed, f"{name}_tail", thick, True, legs, offset + thick)
        _inside(q, tail, normals, thick, name, lining, closed=True)
        for loop in loops[1:]:
            _hem(q, [loop], "hem", thick, normals)
    o = q.object(name)
    o["trino_layer"] = name
    return o


def _columns(body, t):
    """The torso's faces by column: {sorted vertices of the face: column}, 0 = the
    middle of the front, positive to the left."""
    co, faces, reg, _ = _read(body)
    out = {}
    zs = t["torso"]
    for f, r in zip(faces, reg):
        if r not in ("waist", "chest", "pelvis", "neck", "shoulder"):
            continue
        c = co[list(f)].mean(0)
        if abs(c[0]) > t["landmarks"]["shoulder_l"][0] * 1.02:
            continue
        cy = float(np.interp(c[2], [z[0] for z in zs], [z[3] for z in zs]))
        rx, ry = (float(np.interp(c[2], [z[0] for z in zs], [z[i] for z in zs])) for i in (1, 2))
        a = math.atan2(c[0] / rx, -(c[1] - cy) / ry)
        n = 24 if len(faces) > 1500 else 12
        out[tuple(sorted(f))] = round(a / (2 * math.pi / n))
    return out


def _runs(loop, inside):
    """The longest stretch of a loop whose vertices satisfy `inside`, in order."""
    n = len(loop)
    ok = [inside(i) for i in loop]
    best = (0, 0)
    for s in range(n):
        if ok[s] and not ok[s - 1]:
            e = 0
            while e < n and ok[(s + e) % n]:
                e += 1
            best = max(best, (e, s))
    return [loop[(best[1] + k) % n] for k in range(best[0])]


def _complement(loop, run):
    n, at = len(loop), loop.index(run[-1])
    return [loop[(at + k) % n] for k in range(n - len(run) + 2)]


def _split(line, without):
    """A line cut where it passes through `without`, whose ends stay on both sides."""
    out, cur = [], []
    for k, i in enumerate(line):
        cur.append(i)
        if i in without:
            if len(cur) > 1:
                out.append(cur)
            cur = [i]
    if len(cur) > 1:
        out.append(cur)
    return [l for l in out if not all(i in without for i in l)]


def _inside(q, rings, normals, thick, name, lining, closed=False):
    """The tail's other side, a hem below and, when open, the edges in front."""
    if not lining:
        return
    P = [np.asarray([q.v[i] for i in r]) for r in rings]
    mid = P[0].mean(0)
    inner = []
    for p in P:
        out = p - mid
        out[:, 2] = 0
        out /= np.linalg.norm(out, axis=1, keepdims=True) + 1e-9
        inner.append(q.add(p - out * thick))
    n = len(rings[0])
    for a, b in zip(inner, inner[1:]):
        for i in range(n if closed else n - 1):
            j = (i + 1) % n
            q.face((a[j], a[i], b[i], b[j]), f"{name}_lining")
    last, il = rings[-1], inner[-1]
    for i in range(n if closed else n - 1):
        j = (i + 1) % n
        q.face((last[i], last[j], il[j], il[i]), "hem")
    if not closed:
        for a, b, c, d in ((r1, r2, i1, i2) for r1, r2, i1, i2 in zip(rings, rings[1:], inner, inner[1:])):
            q.face((a[0], b[0], d[0], c[0]), "hem")
            q.face((b[-1], a[-1], c[-1], d[-1]), "hem")


def _collar(q, line, normals, height, name, thick):
    """A collar that stands and falls outward, from the neck's border."""
    P = np.asarray([q.v[i] for i in line])
    mid = P.mean(0)
    prev = line
    rows = ((0.55, 0.06), (1.0, 0.30), (0.62, 0.62))  # up, up and out, folded down
    for up, out in rows:
        pts = []
        for p in P:
            d = p - mid
            d[2] = 0
            d /= np.linalg.norm(d) + 1e-9
            pts.append(p + d * height * out + np.array([0, 0, height * up]))
        cur = q.add(pts)
        for i in range(len(line) - 1):
            q.face((prev[i], prev[i + 1], cur[i + 1], cur[i]), f"{name}_collar")
        for v, p in zip(cur, P):
            normals[v] = (p - mid) / (np.linalg.norm(p - mid) + 1e-9)
        prev = cur


def strap(points, body, width=0.035, thick=0.006, lift=0.004, name="strap", closed=True):
    """A belt or a strap that lies on `body` (or a list of objects) along points."""
    objs = body if isinstance(body, (list, tuple)) else [body]
    vs, fs = [], []
    for o in objs:
        co, f, _, _ = _read(o)
        fs += [tuple(i + len(vs) for i in p) for p in f]
        vs += [Vector(c) for c in co]
    tree = BVHTree.FromPolygons(vs, fs)
    P = [np.asarray(p, float) for p in points]
    n = len(P)
    q = Quads()
    rings = []
    for i, p in enumerate(P):
        c, nr, _, _ = tree.find_nearest(Vector(p))
        a, b = P[(i - 1) % n] if closed or i else p, P[(i + 1) % n] if closed or i < n - 1 else p
        tan = (b - a) / (np.linalg.norm(b - a) + 1e-9)
        nr = np.array(nr)
        side = np.cross(tan, nr)
        side /= np.linalg.norm(side) + 1e-9
        c = np.array(c)
        ring = []
        for s in (-1, 1):  # each edge lies on the body by itself: no strap that cuts a curve
            e = c + side * s * width / 2
            hit = tree.find_nearest(Vector(e))
            e = np.array(hit[0]) + np.array(hit[1]) * lift if (Vector(e) - hit[0]).dot(hit[1]) < lift else e + nr * lift * 0.5
            ring.append(e)
        rings.append(q.add([ring[0], ring[1], ring[1] + nr * thick, ring[0] + nr * thick]))
    for i in range(n if closed else n - 1):
        q.bridge(rings[i], rings[(i + 1) % n], name)
    if not closed:
        q.face(rings[0], name)
        q.face(rings[-1][::-1], name)
    o = q.object(name)
    o["trino_layer"] = name
    return o


def button(center, normal, radius=0.009, thick=0.004, sides=6, name="button"):
    """A disc that stands on a surface."""
    n = np.asarray(normal, float)
    n /= np.linalg.norm(n)
    u, v = _frame(n, (0.0, 0.0, 1.0))
    q = Quads()
    ring = lambda r, h: q.add([np.asarray(center) + n * h + (u * math.cos(2 * math.pi * (k + .5) / sides) + v * math.sin(2 * math.pi * (k + .5) / sides)) * r
                               for k in range(sides)])
    a, b = ring(radius, 0.0), ring(radius * 0.8, thick)
    q.bridge(a, b, name)
    q.f.append(tuple(b))
    q.r.append(q.region(name))
    return q.object(name)


def hide_under(body, garments, keep=1, reach=0.03):
    """Take away the skin a garment covers, but for `keep` rows of faces inside
    its borders. A face goes when every ray from it outward (its normal and four
    around it) meets a garment within `reach`. Returns how many faces went."""
    co, faces, reg, nrm = _read(body)
    trees = []
    for g in garments:
        c, f, _, _ = _read(g)
        trees.append(BVHTree.FromPolygons([Vector(p) for p in c], f))
    hidden = []
    for f in faces:
        p = co[list(f)]
        c = p.mean(0)
        n = nrm[list(f)].mean(0)
        n /= np.linalg.norm(n) + 1e-9
        u = p[0] - c
        u /= np.linalg.norm(u) + 1e-9
        v = np.cross(n, u)
        ok = all(any(tr.ray_cast(Vector(q0 + d * -1e-4), Vector(d), reach)[0] is not None for tr in trees)
                 for q0, d in [(c, n)] + [(x * 0.96 + c * 0.04, n) for x in p]
                 + [(c, (n + 0.7 * (u * a + v * b)) / math.sqrt(1.49)) for a, b in ((1, 0), (-1, 0), (0, 1), (0, -1))])
        hidden.append(ok)
    by_vertex = {}
    for k, f in enumerate(faces):
        for i in f:
            by_vertex.setdefault(i, []).append(k)
    for _ in range(keep):  # an overlap at the borders
        shown = {k for k, h in enumerate(hidden) if not h}
        for k, f in enumerate(faces):
            if hidden[k] and any(j in shown for i in f for j in by_vertex[i]):
                hidden[k] = False
    import bmesh
    bm = bmesh.new()
    bm.from_mesh(body.data)
    bm.faces.ensure_lookup_table()
    bmesh.ops.delete(bm, geom=[bm.faces[k] for k, h in enumerate(hidden) if h], context='FACES')
    bm.to_mesh(body.data)
    bm.free()
    return sum(hidden)


def clearance(garment_obj, body, below=0.0):
    """The nearest a garment comes to the body in the pose both are in now:
    {cm (negative: inside), at, inside: how many vertices}. Call it on each
    frame of a clip (`cargo xtask model bend --pair` does that on the baked model)."""
    dg = bpy.context.evaluated_depsgraph_get()
    eb, eg = body.evaluated_get(dg), garment_obj.evaluated_get(dg)
    tree = BVHTree.FromObject(eb, dg)
    inv = eb.matrix_world.inverted()
    worst, at, inside = 9.0, None, 0
    for v in eg.data.vertices:
        p = inv @ (eg.matrix_world @ v.co)
        c, n, _, d = tree.find_nearest(p)
        d = -d if (p - c).dot(n) < 0 else d
        inside += d < below
        if d < worst:
            worst, at = d, [round(x, 4) for x in (eb.matrix_world @ p)]
    return {"cm": round(worst * 100, 2), "at": at, "inside": int(inside)}
