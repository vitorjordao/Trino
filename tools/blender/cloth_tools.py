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
from mathutils import Quaternion, Vector
from mathutils.bvhtree import BVHTree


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
    own = len(q.f)
    normals = {k: nrm[i] for k, i in enumerate(used)}
    if not callable(offset):  # a hem as deep as the gap ends on the skin itself, an edge of three faces
        thick = min(thick, 0.75 * offset)
    _hem(q, _rims(q.f), "hem", thick, normals)
    o = q.object(name, first=own)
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
    legs, lines = _legs(co, faces, reg), {}
    cols = _columns(body, t) if open_front else {}

    pts, fs, rs, used, nrm = _taken(body, regions, offset, None, grow)
    if open_front:
        skip = {c for c in range(-(open_front // 2), open_front - open_front // 2)}
        fs, rs = zip(*[(f, r) for f, r in zip(fs, rs) if cols.get(tuple(sorted(used[i] for i in f))) not in skip])
    q = Quads()
    q.add(pts)
    for f, r in zip(fs, rs):
        q.face(f, r)
    own = len(q.f)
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
        parts = _split(rest, set(neck) if collar else set())
        for line in parts:
            _hem(q, [line], "hem", thick, normals, closed=False)
        fronts = {}  # from the neck to the hem, for `trim`
        for end in (0, -1):
            down = [r[end] for r in tail]
            up = next((l for l in parts if down[0] in (l[0], l[-1])), [down[0]])
            up = up if up[-1] == down[0] else up[::-1]
            fronts["front_l" if q.v[down[-1]][0] > 0 else "front_r"] = up + down[1:]
        lines = {**fronts, "bottom": tail[-1]}
    else:
        loops.sort(key=lambda l: np.mean([q.v[i][2] for i in l]))
        tail = _tail(q, loops[0], normals, length, rows, flare * k, folds, depth * k, seed, f"{name}_tail", thick, True, legs, offset + thick)
        _inside(q, tail, normals, thick, name, lining, closed=True)
        for loop in loops[1:]:
            _hem(q, [loop], "hem", thick, normals)
        lines["bottom"] = tail[-1]
    lines = {n: [q.v[i] for i in l] for n, l in lines.items()}
    o = q.object(name, first=own)
    o["trino_layer"] = name
    co = _read(o)[0]
    o["trino_lines"] = json.dumps({n: [int(np.argmin(((co - p) ** 2).sum(1))) for p in l] for n, l in lines.items()})
    o["trino_tail"] = json.dumps({"top": float(max(p[2] for p in (q.v[i] for i in tail[0]))), "length": float(length), "open": bool(open_front)})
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


def _collar(q, line, normals, height, name, thick, fold=0.0):
    """A collar from the neck's border: up, over and down inside. `fold` 0 stands;
    toward 1 its upper half falls outward."""
    P = np.asarray([q.v[i] for i in line])
    mid = P.mean(0)
    # (up in heights, out in heights, out in thicknesses)
    rows = [(0.5, 0.03, 1), (1.0, 0.12 + 0.35 * fold, 1)]
    if fold:
        rows += [(1.0 - 0.55 * fold, 0.12 + 0.75 * fold, 1.5), (1.0 - 0.50 * fold, 0.10 + 0.55 * fold, 0.5)]
    rows += [(1.0, 0.12 + 0.25 * fold, 0), (0.5, 0.03, 0), (-0.1, -0.05, 0)]
    prev = line
    for k, (up, out, side) in enumerate(rows):
        pts = []
        for p in P:
            d = p - mid
            d[2] = 0
            d /= np.linalg.norm(d) + 1e-9
            pts.append(p + d * (height * out + thick * (side - 0.5)) + np.array([0, 0, height * up]))
        cur = q.add(pts)
        edge = k == (4 if fold else 2)
        for i in range(len(line) - 1):
            q.face((prev[i], prev[i + 1], cur[i + 1], cur[i]), f"{name}_collar_edge" if edge else f"{name}_collar")
        for v, p in zip(cur, P):
            normals[v] = (p - mid) / (np.linalg.norm(p - mid) + 1e-9)
        prev = cur


def strap(points, body, width=0.035, thick=0.006, lift=0.004, name="strap", closed=True, taut=0):
    """A belt or a strap that lies on `body` (or a list of objects) along points.
    `taut`: rounds of pulling it straight where it hangs over a hollow or an opening."""
    objs = body if isinstance(body, (list, tuple)) else [body]
    vs, fs = [], []
    for o in objs:
        co, f, _, _ = _read(o)
        fs += [tuple(i + len(vs) for i in p) for p in f]
        vs += [Vector(c) for c in co]
    tree = BVHTree.FromPolygons(vs, fs)
    P = [np.asarray(p, float) for p in points]
    n = len(P)

    def out_of(p, by):
        c, nr, _, _ = tree.find_nearest(Vector(p))
        d = (Vector(p) - c).dot(nr)
        return p if d >= by else np.array(c) + np.array(nr) * by

    def onto(p):
        c, nr, _, _ = tree.find_nearest(Vector(p))
        return np.array(c) + np.array(nr) * lift

    P = [out_of(p, lift) if taut else onto(p) for p in P]
    for _ in range(taut):
        for i in range(0 if closed else 1, n if closed else n - 1):
            m = 0.5 * (P[(i - 1) % n] + P[(i + 1) % n])
            P[i] = out_of(0.5 * P[i] + 0.5 * m, lift)
    q = Quads()
    rings = []
    up = np.array([np.array(tree.find_nearest(Vector(p))[1]) for p in P])
    for _ in range(3):  # over an edge of cloth the nearest face turns at once; a band doesn't
        a, b = np.roll(up, 1, 0), np.roll(up, -1, 0)
        if not closed:
            a[0], b[-1] = up[0], up[-1]
        up = 0.5 * up + 0.25 * (a + b)
        up /= np.linalg.norm(up, axis=1, keepdims=True) + 1e-9
    for i, p in enumerate(P):
        nr = up[i]
        a, b = P[(i - 1) % n] if closed or i else p, P[(i + 1) % n] if closed or i < n - 1 else p
        tan = (b - a) / (np.linalg.norm(b - a) + 1e-9)
        nr = nr - tan * np.dot(nr, tan)
        nr /= np.linalg.norm(nr) + 1e-9
        side = np.cross(tan, nr)
        # Each edge stays out of the body by itself: no strap that cuts a curve.
        e = [out_of(p + side * s * width / 2, lift) for s in (-1, 1)]
        rings.append(q.add([e[0], e[1], e[1] + nr * thick, e[0] + nr * thick]))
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


def trim(o, line, width=0.012, thick=0.0025, inset=0.0, name="trim", outer=None):
    """A band along one of a coat's lines (`o["trino_lines"]`) or a list of
    vertices, lying on its outer side: an edging, a placket, a hem in another color."""
    co, faces, reg, nrm = _read(o)
    ids = json.loads(o["trino_lines"])[line] if isinstance(line, str) else list(line)
    P, N, on = co[ids], [], set(ids)
    tan = np.gradient(P, axis=0)
    tan /= np.linalg.norm(tan, axis=1, keepdims=True) + 1e-9
    skip = ("hem", "_lining")
    inward = []
    for k, i in enumerate(ids):
        near = [f for f, r in zip(faces, reg) if i in f and not r.endswith(skip)]
        n = np.sum([np.cross(co[f[1]] - co[f[0]], co[f[-1]] - co[f[0]]) for f in near], axis=0)
        n = n / (np.linalg.norm(n) + 1e-12)
        d = np.mean([co[list(f)].mean(0) for f in near], axis=0) - P[k]
        d = d - n * np.dot(d, n) - tan[k] * np.dot(d, tan[k])
        inward.append(d / (np.linalg.norm(d) + 1e-12))
        N.append(n)
    tree = BVHTree.FromPolygons([Vector(c) for c in co], [f for f, r in zip(faces, reg) if not r.endswith(skip)])
    q, rings = Quads(), []
    for p, n, d in zip(P, N, inward):
        a, b = p + d * inset, p + d * (inset + width)
        hit = tree.find_nearest(Vector(b))[0]
        b = np.array(hit) if hit is not None else b
        rings.append(q.add([a - n * 0.0005, a + n * thick, b + n * thick, b - n * 0.0005]))
    for a, b in zip(rings, rings[1:]):
        q.bridge(a, b, name)
    q.face(rings[0], name)
    q.face(rings[-1][::-1], name)
    out = q.object(name)
    out["trino_layer"] = name
    return out


# ---- weights and the joints of what hangs -----------------------------------
def copy_weights(o, source, only=None, limit=4):
    """Weights from the nearest point of `source`'s surface (a list is fine),
    mixed from the corners of the face it is on. A garment bends as what is
    under it does. `only`: the vertices to do."""
    objs = source if isinstance(source, (list, tuple)) else [source]
    rows, vs, fs = [], [], []
    for s in objs:
        names = [g.name for g in s.vertex_groups]
        co, f, _, _ = _read(s)
        fs += [tuple(i + len(vs) for i in p) for p in f]
        vs += [Vector(c) for c in co]
        rows += [{names[g.group]: g.weight for g in v.groups if g.weight > 0} for v in s.data.vertices]
    tree = BVHTree.FromPolygons(vs, fs)
    co = _read(o)[0]
    for i in (range(len(co)) if only is None else only):
        c, _, k, _ = tree.find_nearest(Vector(co[i]))
        w = np.array([1.0 / ((vs[j] - c).length + 1e-5) ** 2 for j in fs[k]])
        mix = {}
        for j, a in zip(fs[k], w / w.sum()):
            for n, x in rows[j].items():
                mix[n] = mix.get(n, 0) + a * x
        _give(o, i, mix, limit)


def _give(o, i, mix, limit=4):
    best = sorted(mix.items(), key=lambda kv: (-kv[1], kv[0]))[:limit]
    total = sum(w for _, w in best) or 1.0
    kept = [(n, w) for n, w in best if w / total > 0.004] or best[:1]
    total = sum(w for _, w in kept) or 1.0
    for g in list(o.data.vertices[i].groups):
        o.vertex_groups[g.group].remove([i])
    for n, w in kept:
        (o.vertex_groups.get(n) or o.vertex_groups.new(name=n)).add([i], w / total, 'REPLACE')


def tail_joints(o, chains=6, links=3, parent="hips"):
    """Chains of joints down a coat's or a skirt's tail: {name: {head, tail,
    parent}}, named `cloth_<garment>_<chain>_<link>` from the front's left edge
    around the back to the right one. A chain is what a spring turns (#399)."""
    info = json.loads(o["trino_tail"])
    rows = _tail_rows(o)
    J, name = {}, o["trino_layer"]
    for c in range(chains):
        prev = parent
        pts = [_along(r, (c / (chains - 1)) if info["open"] else c / chains, not info["open"]) for r in rows]
        zs = np.linspace(0, len(rows) - 1, links + 1)
        at = [pts[int(z)] * (1 - z % 1) + pts[min(int(z) + 1, len(rows) - 1)] * (z % 1) for z in zs]
        for k in range(links):
            n = f"cloth_{name}_{c}_{k + 1}"
            J[n] = {"head": at[k].tolist(), "tail": at[k + 1].tolist(), "parent": prev, "kind": "spring"}
            prev = n
    return J


def _tail_rows(o):
    """The tail's outer vertices by row, each in order around from the front's left."""
    co, faces, reg, _ = _read(o)
    ids = np.array(sorted({i for f, r in zip(faces, reg) if r.endswith("_tail") for i in f}))
    mid = co[ids].mean(0)
    top = json.loads(o["trino_tail"])
    turn = lambda p: math.atan2(p[0] - mid[0], -(p[1] - mid[1])) % (2 * math.pi)
    n = len({round(turn(co[i]), 3) for i in ids if co[i][2] < co[ids][:, 2].min() + 1e-3})
    order = ids[np.argsort(-co[ids][:, 2], kind="stable")]
    rows = len(order) // n
    # The first row is the waist's own, not level: the last ones are, so count from below.
    out = [order[len(order) - (k + 1) * n: len(order) - k * n] for k in range(rows)][::-1]
    return [np.array(sorted((co[i] for i in r), key=turn)) for r in out]


def _along(row, u, closed):
    row = np.vstack([row, row[:1]]) if closed else row
    k = u * (len(row) - 1)
    i = min(int(k), len(row) - 2)
    return row[i] * (1 - (k - i)) + row[i + 1] * (k - i)


def tail_weights(o, J, hold=0.22, parent="hips"):
    """The tail's weights on its chains: the two chains beside a point and the
    link at its height; the top `hold` of it stays with the hips."""
    co, faces, reg, _ = _read(o)
    info, name = json.loads(o["trino_tail"]), o["trino_layer"]
    ids = sorted({i for f, r in zip(faces, reg) if r.endswith(("_tail", "_lining")) for i in f}
                 | {i for f, r in zip(faces, reg) if r == "hem" for i in f if co[i][2] < info["top"] - 0.02 * info["length"]})
    chains = 1 + max(int(n.split("_")[-2]) for n in J if n.startswith(f"cloth_{name}_"))
    links = 1 + max(int(n.split("_")[-1]) for n in J if n.startswith(f"cloth_{name}_")) - 1
    lines = [np.array([J[f"cloth_{name}_{c}_{k + 1}"]["head"] for k in range(links)] + [J[f"cloth_{name}_{c}_{links}"]["tail"]]) for c in range(chains)]
    for i in ids:
        p = co[i]
        u = float(np.clip((info["top"] - p[2]) / info["length"], 0, 1))
        at = [np.array([np.interp(-p[2], -l[:, 2], l[:, a]) for a in range(3)]) for l in lines]
        ang = [math.atan2(a[0], -a[1]) % (2 * math.pi) for a in at]
        mine = math.atan2(p[0], -p[1]) % (2 * math.pi)
        if info["open"]:
            c = int(np.clip(np.searchsorted(ang, mine) - 1, 0, chains - 2))
            pair, w = (c, c + 1), float(np.clip((mine - ang[c]) / (ang[c + 1] - ang[c]), 0, 1))
        else:
            c = max((k for k in range(chains) if ang[k] <= mine + 1e-6), key=lambda k: ang[k], default=chains - 1)
            n = (c + 1) % chains
            span = (ang[n] - ang[c]) % (2 * math.pi)
            pair, w = (c, n), float(np.clip(((mine - ang[c]) % (2 * math.pi)) / span, 0, 1))
        w = w * w * (3 - 2 * w)
        own = float(np.clip((u - 0.04) / hold, 0, 1))
        own = own * own * (3 - 2 * own)
        x = float(np.clip(u * links - 0.5, 0, links - 1))  # the middle of a link is all its own
        k0, f = int(min(x, links - 1)), x - int(min(x, links - 1))
        f = float(np.clip((f - 0.25) / 0.5, 0, 1))
        mix = {parent: 1 - own}
        for ch, cw in zip(pair, (1 - w, w)):
            mix[f"cloth_{name}_{ch}_{k0 + 1}"] = own * cw * (1 - f)
            if k0 + 1 < links:
                mix[f"cloth_{name}_{ch}_{k0 + 2}"] = own * cw * f
        _give(o, i, mix, 4)
    return ids


def wear(o, body, J=None):
    """All of a garment's weights: the body's under it, and its own chains
    where it hangs. Do it before `hide_under` takes the skin away."""
    copy_weights(o, body)
    if J:
        tail_weights(o, J)


def rigid(o, joint):
    """One joint for a whole object: a button, a buckle, a bag."""
    for g in list(o.vertex_groups):
        o.vertex_groups.remove(g)
    o.vertex_groups.new(name=joint).add(range(len(o.data.vertices)), 1.0, 'REPLACE')


def add_joints(arm, J):
    """More joints on an armature: {name: {head, tail (or none), parent}}, as
    `tail_joints`, `lock_joints` and `face_joints` give them. A parent the
    armature has not got falls to the one above it."""
    for o in bpy.context.selected_objects:
        o.select_set(False)
    bpy.context.view_layer.objects.active = arm
    arm.select_set(True)
    bpy.ops.object.mode_set(mode='EDIT')
    eb = arm.data.edit_bones
    for n, j in J.items():
        b = eb.new(n)
        b.head = Vector(j["head"])
        b.tail = Vector(j.get("tail") or (Vector(j["head"]) + Vector((0, -0.012, 0))))
        b.align_roll(Vector((0, -1, 0)) if abs((b.tail - b.head).normalized().y) < 0.9 else Vector((0, 0, 1)))
    for n, j in J.items():
        p = j.get("parent")
        eb[n].parent = eb.get(p) if p else None
    bpy.ops.object.mode_set(mode='OBJECT')
    return arm


def joined(objs, name, limit=4):
    """One object from many, each vertex with at most `limit` weights that sum
    to 1. Regions, groups, colors, UVs and `_SLOT` go by name; nothing is welded."""
    names, groups, co, faces, reg, W, col, uv, slots = [], [], [], [], [], [], [], [], []
    has_uv = any(o.data.uv_layers.active is not None for o in objs)
    has_slot = any(o.data.attributes.get("_SLOT") is not None for o in objs)
    for o in objs:
        c, f, r, _ = _read(o)
        base = len(co)
        co += [tuple(p) for p in c]
        faces += [tuple(i + base for i in p) for p in f]
        reg += [x if x != "none" else o.name for x in r]
        g = [v.name for v in o.vertex_groups]
        for v in o.data.vertices:
            best = sorted(((g[e.group], e.weight) for e in v.groups if e.weight > 0.004), key=lambda kv: (-kv[1], kv[0]))[:limit]
            total = sum(w for _, w in best)
            if not best:
                raise ValueError(f"{o.name}: vertex {v.index} has no weight")
            W.append([(n, w / total) for n, w in best])
        at = o.data.color_attributes.get("Col")
        col += [tuple(at.data[li].color) if at else (1, 1, 1, 1) for p in o.data.polygons for li in p.loop_indices]
        if has_uv:
            layer = o.data.uv_layers.active
            if layer is not None:
                uv += [tuple(layer.uv[li].vector) for p in o.data.polygons for li in p.loop_indices]
            else:
                uv += [(0.0, 0.0) for p in o.data.polygons for _ in p.loop_indices]
        if has_slot:
            sa = o.data.attributes.get("_SLOT")
            if sa is not None and sa.domain == 'FACE':
                slots += [int(sa.data[p.index].value) for p in o.data.polygons]
            else:
                slots += [0] * len(o.data.polygons)
    me = bpy.data.meshes.new(name)
    me.from_pydata(co, [], faces)
    me.polygons.foreach_set("use_smooth", [True] * len(faces))
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    names = sorted(set(reg))
    at = me.attributes.new("region", 'INT', 'FACE')
    at.data.foreach_set("value", [names.index(r) for r in reg])
    o["trino_regions"] = json.dumps(names)
    c = me.color_attributes.new("Col", 'FLOAT_COLOR', 'CORNER')
    c.data.foreach_set("color", [x for v in col for x in v])
    me.color_attributes.active_color = c
    if has_uv:
        u = me.uv_layers.new(name="UVMap")
        u.uv.foreach_set("vector", [x for v in uv for x in v])
    if has_slot:
        s = me.attributes.new("_SLOT", 'INT', 'FACE')
        s.data.foreach_set("value", slots)
    for i, row in enumerate(W):
        for n, w in row:
            (o.vertex_groups.get(n) or o.vertex_groups.new(name=n)).add([i], w, 'REPLACE')
    return o


def tail_follow(arm, action, J, t, margin=0.022, hang=0.55):
    """Keys a tail's chains in a clip so that no leg goes through the cloth: each
    chain swings out on its hinge as far as the thighs and the shins ask, and
    its lower links hang back down by `hang`. Springs (#399) move on top of it;
    a target without springs already has cloth that gives way. `J` is
    `tail_joints`' answer. Returns the widest swing in degrees by chain."""
    sc = bpy.context.scene
    ad = arm.animation_data_create()
    ad.action = action
    if getattr(action, "slots", None):
        ad.action_slot = action.slots[0]
    chains = {}
    for n in J:
        chains.setdefault(int(n.split("_")[-2]), []).append(n)
    chains = [sorted(chains[c]) for c in sorted(chains)]
    heads = np.array([[J[n]["head"] for n in ch] + [J[ch[-1]]["tail"]] for ch in chains])  # chain, link, 3
    mid = heads[:, 0].mean(0)
    mid[1] = 0.5 * (heads[:, 0, 1].min() + heads[:, 0, 1].max())
    out = heads[:, -1] - mid
    out[:, 2] = 0
    out /= np.linalg.norm(out, axis=1, keepdims=True)
    axis = np.cross(out, [0, 0, -1.0])  # turning by +a about it swings what hangs outward
    axis *= np.sign(np.einsum("ij,ij->i", np.cross(axis, [0, 0, -1.0]), out))[:, None]
    # Columns of cloth between the chains: a leg meets those, not the joints.
    cols = []
    for c in range(len(chains) - 1):
        for w in (0.0, 0.25, 0.5, 0.75):
            cols.append((c, w))
    cols.append((len(chains) - 2, 1.0))
    legs = [(f"{s}{b}", max(max(r[1:]) for r in t[k]) * (0.92 if k == "thigh" else 1.12) + margin) for s in ("left", "right") for b, k in (("UpperLeg", "thigh"), ("LowerLeg", "shin"))]
    f0, f1 = (int(round(f)) for f in action.frame_range)
    frames = list(range(f0, f1 + 1))  # every one: the clip may hold a key of these joints there
    links = heads.shape[1] - 1
    angles = np.radians(np.arange(0, 116, 3.0))
    want = np.zeros((len(frames), len(chains), links))

    def swung(v, k):
        """`v` turned about `k` by every angle: (angles, 3)."""
        c, n = np.cos(angles)[:, None], np.sin(angles)[:, None]
        return v * c + np.cross(k, v) * n + k * np.dot(v, k) * (1 - c)

    def gap(P, a, b):
        """Distance of points (.., 3) to the segment a..b."""
        d = b - a
        k = np.clip(((P - a) @ d) / (d @ d), 0, 1)
        return np.linalg.norm(a + k[..., None] * d - P, axis=-1)

    lines = [(c, w, heads[c] * (1 - w) + heads[c + 1] * w, axis[c] * (1 - w) + axis[c + 1] * w) for c, w in cols]
    along = [np.linspace(0.35 if l == 0 else 0.0, 1, 7)[:, None] for l in range(links)]  # the top is the hips' own
    still = [(np.array(arm.data.bones[n].head_local), np.array(arm.data.bones[n].tail_local)) for n, _ in legs]
    # At rest nothing pushes: where cloth already lies nearer than the margin, that is its room.
    room = [[[min(r, gap(line[l] + along[l] * (line[l + 1] - line[l]), a, b).min() - 0.004) for (a, b), (_, r) in zip(still, legs)]
             for l in range(links)] for _, _, line, _ in lines]
    for fi, f in enumerate(frames):
        sc.frame_set(f)
        hips = arm.pose.bones["hips"]
        back = np.array(hips.bone.matrix_local @ hips.matrix.inverted())
        to = lambda p: back[:3, :3] @ np.array(p) + back[:3, 3]
        caps = [(to(arm.pose.bones[n].head), to(arm.pose.bones[n].tail)) for n, _ in legs]
        for (c, w, line, ax), rooms in zip(lines, room):
            ax = ax / np.linalg.norm(ax)
            at, above = line[0], 0.0
            for l in range(links):
                S = swung(line[l + 1] - line[l], ax)
                P = at + along[l][None] * S[:, None]
                hit = np.zeros(len(angles), bool)
                for (a, b), r in zip(caps, rooms[l]):
                    # The hinge doesn't move: what is nearer than it can't be cleared by turning.
                    hit |= (gap(P, a, b) < min(r, float(gap(at, a, b)) - 0.004)).any(1)
                need = float(angles[np.nonzero(hit)[0].max()]) + math.radians(3) if hit.any() else 0.0
                a = max(need, above * hang if l else 0.0)
                for ch, share in ((c, 1 - w), (c + 1, w)):
                    if share >= 0.25:
                        want[fi, ch, l] = max(want[fi, ch, l], a * (1.0 if share >= 0.5 else 0.8))
                at, above = at + S[np.abs(angles - a).argmin()], a
    loop = np.allclose(want[0], want[-1], atol=0.12)
    for _ in range(2):  # out in time, and back without a snap
        p, n = np.roll(want, 1, 0), np.roll(want, -1, 0)
        if loop:
            p[0], n[-1] = want[-2], want[1]
        else:
            p[0], n[-1] = want[0], want[-1]
        want = np.maximum(want, 0.5 * want + 0.25 * (p + n))
    if loop:
        want[-1] = want[0]
    for c, ch in enumerate(chains):
        for l, n in enumerate(ch):
            pb = arm.pose.bones[n]
            pb.rotation_mode = 'QUATERNION'
            rest = pb.bone.matrix_local.to_3x3()
            k = rest.inverted() @ Vector(axis[c])
            for fi, f in enumerate(frames):
                a = want[fi, c, l] - (want[fi, c, l - 1] if l else 0.0)
                pb.rotation_quaternion = Quaternion(k, a)
                pb.keyframe_insert("rotation_quaternion", frame=f, group=n)
    return [round(math.degrees(want[:, c].max())) for c in range(len(chains))]
