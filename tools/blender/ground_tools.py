# The ground under a building and a road over it (issue #375, ADR 0131), on the ground
# mesh's own source, in Blender.
#
# Load: exec(open(r"<repo>/tools/blender/ground_tools.py", encoding="utf-8").read(), ns)
#
#   ns["conform"]("Ground", "House", offset=-0.05, dry_run=True)   # what it would do
#   r = ns["conform"]("Ground", "House", offset=-0.05)            # the ground under the house
#   p = ns["scene_path"]("scenes/x.scene.ron", "lane", False)      # a path of #338, sampled by the engine
#   r = ns["road"]("Ground", p["line"], width=4.0, closed=p["closed"])
#   ns["restore"]("Ground", "House")                               # that house gone, the road kept
#   ns["restore"]("Ground")                                        # the heights as they were
#
# Meters, Z up, world coordinates. Only a vertex's height changes (and the same shift in
# every shape key): UVs, colors, groups and the topology stay. No randomness, so no seed:
# the same mesh gives the same bytes.
#
# Each call is an operation with a name (a building's, a road's), kept with its arguments
# on the mesh, and every call does them all again, in the order they were first given, from
# the untouched ground. So moving a house and calling `conform` again gives what a first run
# at the new place gives, and so does a lower height or a smaller margin. The untouched
# ground is the mesh less `trino_moved` (what each vertex was moved by), so edits made by
# hand since stay, outside what an operation levels.
#
# The level ground of a `conform` is a pad: a road never moves it, and another conform only
# where its own level ground takes it. So the houses and the road go in either order.
#
# A ground cut into several objects is passed as a list: the level part is one for all of
# them, so their borders stay together. Faces over other ground (a bridge deck, a ledge)
# are left alone and counted.
#
# Every top-level private name starts with `_ground` or `_Ground`: the tools share one
# namespace (`xtask/tests/art_tools.rs`).
import hashlib, json, math, os, subprocess

import bpy

_GROUND_EPS = 1e-4          # a vertex this close to where it goes stays
_GROUND_WELD = 1e-4         # vertices this close are one place: a split seam does not crack
_GROUND_TOP = 0.2           # a face is ground when its normal's height is over this
_GROUND_OVERHANG = 2.0      # a face this far over what it would go to, with ground under it
_GROUND_UNDER = 0.5         # ... this far below, is over the ground and not part of it
_GROUND_MOVED = "trino_moved"
_GROUND_STATE = "trino_ground"
_GROUND_CELLS = 256         # a face over more grid cells than this is looked at everywhere


# ---- flat geometry (plain numbers) ----

def _ground_segment(px, py, ax, ay, bx, by):
    """(distance, t) from a point to a segment."""
    dx, dy = bx - ax, by - ay
    q = dx * dx + dy * dy
    t = 0.0 if q == 0.0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / q))
    ex, ey = ax + dx * t - px, ay + dy * t - py
    return math.sqrt(ex * ex + ey * ey), t


def _ground_inside(x, y, poly):
    """Even-odd; a segment (two points) holds nothing."""
    if len(poly) < 3:
        return False
    hit, (ax, ay) = False, poly[-1]
    for bx, by in poly:
        if (ay > y) != (by > y) and x < ax + (bx - ax) * (y - ay) / (by - ay):
            hit = not hit
        ax, ay = bx, by
    return hit


def _ground_side(a, b, c):
    return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])


def _ground_gap(a, b):
    """The distance between two polygons or segments, 0 when they touch."""
    ea, eb = list(zip(a, a[1:] + a[:1])), list(zip(b, b[1:] + b[:1]))
    for p, q in ea:
        for r, s in eb:
            if _ground_side(p, q, r) * _ground_side(p, q, s) < 0 and _ground_side(r, s, p) * _ground_side(r, s, q) < 0:
                return 0.0
    if any(_ground_inside(x, y, b) for x, y in a) or any(_ground_inside(x, y, a) for x, y in b):
        return 0.0
    return min([_ground_segment(*p, *r, *s)[0] for p in a for r, s in eb]
               + [_ground_segment(*p, *r, *s)[0] for p in b for r, s in ea])


def _ground_hull(points):
    pts = sorted(set((round(x, 5), round(y, 5)) for x, y in points))

    def half(run):
        out = []
        for p in run:
            while len(out) > 1 and _ground_side(out[-2], out[-1], p) <= 1e-9:
                out.pop()
            out.append(p)
        return out[:-1]
    return half(pts) + half(pts[::-1]) if len(pts) > 2 else pts


def _ground_area(poly):
    return 0.5 * sum(a[0] * b[1] - a[1] * b[0] for a, b in zip(poly, poly[1:] + poly[:1]))


def _ground_clip(poly, tri):
    """The part of a polygon inside a counter-clockwise triangle."""
    for a, b in zip(tri, tri[1:] + tri[:1]):
        out = []
        for p, q in zip(poly, poly[1:] + poly[:1]):
            u, v = _ground_side(a, b, p), _ground_side(a, b, q)
            if u >= 0:
                out.append(p)
            if (u > 0 > v) or (u < 0 < v):
                t = u / (u - v)
                out.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t))
        poly = out
        if not poly:
            break
    return poly


def _ground_plane(tri, z, x, y):
    """The height of a triangle's plane at (x, y)."""
    a, b, c = tri
    d = _ground_side(a, b, c)
    u, v = _ground_side(a, (x, y), c) / d, _ground_side(a, b, (x, y)) / d
    return z[0] + (z[1] - z[0]) * u + (z[2] - z[0]) * v


def _ground_box(points, grow=0.0):
    xs, ys = [p[0] for p in points], [p[1] for p in points]
    return (min(xs) - grow, min(ys) - grow, max(xs) + grow, max(ys) + grow)


def _ground_meets(a, b):
    return a[0] <= b[2] and a[2] >= b[0] and a[1] <= b[3] and a[3] >= b[1]


class _GroundGrid:
    """Which things are near a place: each is put in every cell its box covers, and one that
    covers too many is near everywhere."""

    def __init__(self, boxes, cell):
        self.cell, self.cells, self.wide = max(cell, 0.25), {}, []
        c = self.cell
        for n, (x0, y0, x1, y1) in enumerate(boxes):
            i0, i1 = math.floor(x0 / c), math.floor(x1 / c)
            j0, j1 = math.floor(y0 / c), math.floor(y1 / c)
            if (i1 - i0 + 1) * (j1 - j0 + 1) > _GROUND_CELLS:
                self.wide.append(n)
                continue
            for i in range(i0, i1 + 1):
                for j in range(j0, j1 + 1):
                    self.cells.setdefault((i, j), []).append(n)

    def at(self, x, y):
        found = self.cells.get((math.floor(x / self.cell), math.floor(y / self.cell)), [])
        return found + self.wide if self.wide else found

    def within(self, x0, y0, x1, y1):
        c = self.cell
        i0, i1 = math.floor(x0 / c), math.floor(x1 / c)
        j0, j1 = math.floor(y0 / c), math.floor(y1 / c)
        if (i1 - i0 + 1) * (j1 - j0 + 1) > len(self.cells):
            found = {n for (i, j), ids in self.cells.items() if i0 <= i <= i1 and j0 <= j <= j1 for n in ids}
        else:
            found = {n for i in range(i0, i1 + 1) for j in range(j0, j1 + 1) for n in self.cells.get((i, j), ())}
        return sorted(found.union(self.wide))


class _GroundRegion:
    """Polygons (a footprint, level faces) or segments (a road's middle)."""

    def __init__(self, pieces, reach):
        self.pieces = pieces
        self.boxes = [_ground_box(p) for p in pieces]
        self.grid = _GroundGrid([_ground_box(p, reach) for p in pieces], max(reach, 1.0))
        self.box = _ground_box([p for piece in pieces for p in piece], reach)

    def nearest(self, x, y, everywhere=False):
        """(distance, piece, t): 0 inside a polygon. Farther than the reach is (inf, -1, 0),
        unless `everywhere`."""
        def best(ids):
            out = (math.inf, -1, 0.0)
            for i in ids:
                x0, y0, x1, y1 = self.boxes[i]
                ax, ay = max(x0 - x, 0.0, x - x1), max(y0 - y, 0.0, y - y1)
                if ax * ax + ay * ay > out[0] * out[0]:
                    continue                        # its box is farther than what was found
                p = self.pieces[i]
                if _ground_inside(x, y, p):
                    return (0.0, i, 0.0)
                for a, b in zip(p, p[1:] + p[:1]) if len(p) > 2 else [(p[0], p[1])]:
                    d, t = _ground_segment(x, y, *a, *b)
                    if d < out[0]:
                        out = (d, i, t)
            return out
        found = best(self.grid.at(x, y))
        return best(range(len(self.pieces))) if found[1] < 0 and everywhere else found

    def touches(self, tri, margin):
        box = _ground_box(tri, margin)
        if not _ground_meets(box, self.box):
            return False
        return any(_ground_meets(box, self.boxes[i]) and _ground_gap(tri, self.pieces[i]) <= margin
                   for i in self.grid.within(*box))


# ---- the ground meshes ----

def _ground_object(o):
    if isinstance(o, str):
        found = bpy.data.objects.get(o)
        if found is None:
            raise ValueError(f"no object named {o!r}")
        return found
    return o


def _ground_rows(m):
    return [[float(m[i][j]) for j in range(4)] for i in range(3)]


def _ground_apply(m, p):
    return tuple(m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3] for i in range(3))


def _ground_turn(m, v):
    return tuple(m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] for i in range(3))


def _ground_inverse(m):
    (a, b, c), (d, e, f), (g, h, i) = (row[:3] for row in m)
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    if abs(det) < 1e-12:
        raise ValueError("the object is scaled to nothing")
    return det, [[(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
                 [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
                 [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det]]


def _ground_vectors(collection, name):
    flat = [0.0] * (len(collection) * 3)
    collection.foreach_get(name, flat)
    return [tuple(flat[i:i + 3]) for i in range(0, len(flat), 3)]


def _ground_add(points, shift):
    flat = [0.0] * (len(points) * 3)
    points.foreach_get("co", flat)
    points.foreach_set("co", [v + shift[i // 3][i % 3] for i, v in enumerate(flat)])


def _ground_in_object_mode(fn):
    """One ground or a list of them, as a list of objects. A ground left in edit mode is
    worked on in object mode and put back: in edit mode a mesh's attributes hold no data."""
    def run(ground, *args, **kwargs):
        named = ground if isinstance(ground, (list, tuple)) else [ground]
        objs = list(dict.fromkeys(_ground_object(o) for o in named))
        if not objs:
            raise ValueError("no ground: name one object or a list of them")
        editing = next((o for o in objs if o.mode == 'EDIT'), None)
        if editing is None:
            return fn(objs, *args, **kwargs)
        active = bpy.context.view_layer.objects.active
        bpy.context.view_layer.objects.active = editing
        bpy.ops.object.mode_set(mode='OBJECT')
        try:
            return fn(objs, *args, **kwargs)
        finally:
            bpy.context.view_layer.objects.active = editing
            bpy.ops.object.mode_set(mode='EDIT')
            bpy.context.view_layer.objects.active = active
    run.__name__, run.__doc__ = fn.__name__, fn.__doc__
    return run


class _GroundMesh:
    """One object of the ground, in the world. Nothing here writes until `write`."""

    def __init__(self, obj):
        if obj.type != 'MESH' or not obj.data.polygons:
            raise ValueError(f"{obj.name}: not a mesh with faces")
        on = [m.name for m in obj.modifiers if m.show_viewport]
        if on:
            raise ValueError(f"{obj.name}: apply or remove its modifiers first ({', '.join(on)}): "
                             "what is seen is not what is edited")
        bpy.context.view_layer.update()
        self.obj, me = obj, obj.data
        self.matrix = _ground_rows(obj.matrix_world)
        det, self.inverse = _ground_inverse(self.matrix)
        self.sign = 1.0 if det > 0 else -1.0     # a mirrored object shows its faces the other way round
        self.co = _ground_vectors(me.vertices, "co")
        self.world = [_ground_apply(self.matrix, p) for p in self.co]
        self.state = json.loads(me[_GROUND_STATE]) if _GROUND_STATE in me else None
        moved = me.attributes.get(_GROUND_MOVED)
        self.moved = _ground_vectors(moved.data, "vector") if moved else [(0.0, 0.0, 0.0)] * len(self.co)
        if moved and self.state and self._applied():
            was = self.state["linear"]
            self.moved = [_ground_turn(self.inverse, _ground_turn(was, v)) for v in self.moved]
        up = self.matrix[2]
        self.z = [p[2] for p in self.world]
        self.rest = [self.z[i] - (up[0] * m[0] + up[1] * m[1] + up[2] * m[2]) for i, m in enumerate(self.moved)]
        self.key = [(round(x / _GROUND_WELD), round(y / _GROUND_WELD), round(self.rest[i] / _GROUND_WELD))
                    for i, (x, y, _) in enumerate(self.world)]
        me.calc_loop_triangles()
        self.tris = [tuple(t.vertices) for t in me.loop_triangles]

    def _applied(self):
        """The object's rotation or scale was applied to the mesh since: the linear part
        differs and so do the vertices (an object only turned or scaled keeps them)."""
        turned = any(abs(a - b) > 1e-6 for x, y in zip(self.state["linear"], self.matrix) for a, b in zip(x, y[:3]))
        return turned and any(i >= len(self.co) or math.dist(self.co[i], at) > 1e-4 for i, *at in self.state["samples"])

    def normal(self, t, z):
        a, b, c = ((self.world[i][0], self.world[i][1], z[i]) for i in t)
        u, v = [b[k] - a[k] for k in range(3)], [c[k] - a[k] for k in range(3)]
        n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
        l = math.sqrt(sum(k * k for k in n)) or 1.0
        return (n[0] / l, n[1] / l, n[2] / l, l / 2.0)

    def focus(self, box):
        """Index the faces in `box`, where the operations work; the rest is never looked at."""
        x0, y0, x1, y1 = box
        xy = [p[:2] for p in self.world]
        self.near, self.tops, self.flat = [], [], {}
        for k, (a, b, c) in enumerate(self.tris):
            p, q, r = xy[a], xy[b], xy[c]
            if (min(p[0], q[0], r[0]) > x1 or max(p[0], q[0], r[0]) < x0
                    or min(p[1], q[1], r[1]) > y1 or max(p[1], q[1], r[1]) < y0):
                continue
            self.near.append(k)
            if (self.normal((a, b, c), self.rest)[2] * self.sign > _GROUND_TOP
                    and abs(_ground_side(p, q, r)) > 1e-10):
                self.tops.append(k)
                self.flat[k] = (p, q, r)
        edges = sorted(math.dist(a, b) for t in self.flat.values() for a, b in ((t[0], t[1]), (t[1], t[2])))
        self.edge = edges[len(edges) // 2] if edges else 1.0
        self.grid = _GroundGrid([_ground_box(self.flat[k]) for k in self.tops], max(self.edge, 0.5))

    def write(self, z, state):
        """Put the vertices at the heights `z` and keep the operations on the mesh."""
        obj = self.obj
        if obj.data.users > 1:
            obj.data = obj.data.copy()
        me = obj.data
        inv = self.inverse
        shift = [tuple(inv[k][2] * (z[i] - self.z[i]) for k in range(3)) for i in range(len(self.co))]
        if any(z[i] != self.z[i] for i in range(len(z))):
            _ground_add(me.vertices, shift)
            for key in me.shape_keys.key_blocks if me.shape_keys else ():
                _ground_add(key.data, shift)
        # What an untouched vertex was moved by stays to the bit: no drift from run to run.
        moved = [m if z[i] == self.z[i] else tuple(inv[k][2] * (z[i] - self.rest[i]) for k in range(3))
                 for i, m in enumerate(self.moved)]
        attr = me.attributes.get(_GROUND_MOVED) or me.attributes.new(_GROUND_MOVED, 'FLOAT_VECTOR', 'POINT')
        attr.data.foreach_set("vector", [v for m in moved for v in m])
        me.update()
        n = len(me.vertices)
        state = dict(state, linear=[row[:3] for row in self.matrix],
                     samples=[[i, *me.vertices[i].co] for i in sorted({0, n // 3, 2 * n // 3, n - 1})])
        me[_GROUND_STATE] = json.dumps(state, separators=(",", ":"))


def _ground_height(meshes, x, y, z, near=None):
    """The ground's height at (x, y) in the state `z` (a list for each mesh): the highest,
    or the closest to `near`."""
    hits = []
    for g, high in zip(meshes, z):
        for j in g.grid.at(x, y):
            k = g.tops[j]
            a, b, c = g.flat[k]
            d = _ground_side(a, b, c)
            u, v = _ground_side(a, (x, y), c) / d, _ground_side(a, b, (x, y)) / d
            if u >= -1e-6 and v >= -1e-6 and u + v <= 1.0 + 1e-6:
                za, zb, zc = (high[i] for i in g.tris[k])
                hits.append(za + (zb - za) * u + (zc - za) * v)
    if not hits:
        return None
    return max(hits) if near is None else min(hits, key=lambda h: (abs(h - near), -h))


def _ground_below(meshes, x, y, height):
    """Is there untouched ground at (x, y) lower than `height`?"""
    h = _ground_height(meshes, x, y, [g.rest for g in meshes], near=-1e9)
    return h is not None and h < height


def _ground_under(meshes, z, tri, heights):
    """(least, most) of the ground's height above a counter-clockwise triangle, over where
    they overlap, or None. Exact: both are flat between the corners of the overlap."""
    least, most = math.inf, -math.inf
    for g, high in zip(meshes, z):
        for j in g.grid.within(*_ground_box(tri)):
            k = g.tops[j]
            a, b, c = g.flat[k]
            za = [high[i] for i in g.tris[k]]
            if _ground_side(a, b, c) < 0:
                b, c, za = c, b, [za[0], za[2], za[1]]
            shared = _ground_clip([a, b, c], tri)
            if len(shared) < 3 or _ground_area(shared) < 1e-9:
                continue
            for x, y in shared:
                d = _ground_plane((a, b, c), za, x, y) - _ground_plane(tri, heights, x, y)
                if d > _GROUND_OVERHANG:
                    continue                        # a bridge over the road, not ground under it
                least, most = min(least, d), max(most, d)
    return None if most == -math.inf else (least, most)


# ---- the road's middle ----

def _ground_stations(line, closed, width, step):
    """Places along the middle of a road, each [x, y, z, s, left edge, right edge], and the
    plan length. On a corner the inner edge is one point (the edges' crossing) for every
    place that reaches it, so the ribbon never folds over itself."""
    pts = []
    for p in line:
        p = (float(p[0]), float(p[1]), float(p[2]))
        if not pts or math.dist(p[:2], pts[-1][:2]) > 1e-4:
            pts.append(p)
    if closed and len(pts) > 1 and math.dist(pts[0][:2], pts[-1][:2]) <= 1e-4:
        pts.pop()
    if len(pts) < (3 if closed else 2):
        raise ValueError("a road needs two places apart (three when closed)")
    m, half = len(pts), width / 2
    spans = m if closed else m - 1
    lengths = [math.dist(pts[k][:2], pts[(k + 1) % m][:2]) for k in range(spans)]
    rights = [((pts[(k + 1) % m][1] - pts[k][1]) / lengths[k], -(pts[(k + 1) % m][0] - pts[k][0]) / lengths[k])
              for k in range(spans)]
    # For each corner: (how far along each leg it reaches, the inner side, its point, the
    # way to the right).
    corners, at = [], 0.0
    for k in range(m):
        a = rights[(k - 1) % spans] if closed or k > 0 else rights[0]
        b = rights[k] if closed or k < spans else rights[-1]
        q = 1.0 + a[0] * b[0] + a[1] * b[1]
        if q < 0.2:
            raise ValueError(f"the path turns back on itself at {at:.1f} m")
        side = ((a[0] + b[0]) / q, (a[1] + b[1]) / q)
        cross = a[0] * b[1] - a[1] * b[0]            # of the right sides, as of the ways: > 0 turns left
        reach = half * abs(cross) / q
        inner = -1 if cross > 0 else 1
        point = (pts[k][0] + side[0] * half * inner, pts[k][1] + side[1] * half * inner)
        corners.append((reach if reach > 1e-9 else 0.0, inner, point, side))
        at += lengths[k] if k < spans else 0.0
    for k in range(spans):
        (ra, sa, _, _), (rb, sb, _, _) = corners[k], corners[(k + 1) % m]
        if (ra + rb if sa == sb else max(ra, rb)) > lengths[k] + 1e-9:
            raise ValueError(f"the path bends tighter than half the road's width near {sum(lengths[:k]):.1f} m: "
                             "widen the bend, move its places apart or narrow the road")

    def place(k, u, s):
        """The station `u` of the way along leg k (u = 0 is its corner)."""
        a, b = pts[k], pts[(k + 1) % m]
        p = [a[i] + (b[i] - a[i]) * u for i in range(3)]
        along, length = u * lengths[k], lengths[k]
        n = corners[k][3] if u == 0.0 else rights[k]
        edges = {d: (p[0] + n[0] * half * d, p[1] + n[1] * half * d) for d in (-1, 1)}
        here, there = corners[k], corners[(k + 1) % m]
        for reach, inner, point, _ in ([here] if here[0] and along <= here[0] + 1e-6 else []) + (
                [there] if there[0] and length - along <= there[0] + 1e-6 else []):
            edges[inner] = point
        return [p[0], p[1], p[2], s, edges[-1], edges[1]]

    out, s = [], 0.0
    for k in range(spans):
        n = max(1, math.ceil(lengths[k] / step - 1e-9))
        out += [place(k, j / n, s + lengths[k] * j / n) for j in range(n)]
        s += lengths[k]
    if not closed:
        last, n = pts[-1], rights[-1]
        out.append([last[0], last[1], last[2], s,
                    (last[0] - n[0] * half, last[1] - n[1] * half), (last[0] + n[0] * half, last[1] + n[1] * half)])
    return out, s


def _ground_profile(stations, heights, over, closed, length):
    """Each height, averaged over `over` metres around it; an open road's ends stay."""
    out = []
    for p in stations:
        half = over / 2 if closed else min(over / 2, p[3], length - p[3])
        near = [heights[j] for j, q in enumerate(stations)
                if (min(abs(q[3] - p[3]), length - abs(q[3] - p[3])) if closed else abs(q[3] - p[3])) <= half + 1e-6]
        out.append(sum(near) / len(near))
    return out


class _GroundRoad:
    """A road operation laid out: its places, their heights and its middle line."""

    def __init__(self, op):
        self.op = op
        self.stations, self.length = _ground_stations(op["line"], op["closed"], op["width"], op["step"])
        n = len(self.stations)
        self.spans = n if op["closed"] else n - 1
        self.middle = [[tuple(self.stations[i][:2]), tuple(self.stations[(i + 1) % n][:2])] for i in range(self.spans)]
        self.profile = None
        self.lost = 0       # places with no ground under them any more, for a road being replayed

    def heights(self, meshes, strict):
        op, stations = self.op, self.stations
        if op["heights"] == "path":
            self.profile = [p[2] for p in stations]
            return
        rest = [g.rest for g in meshes]
        under = [_ground_height(meshes, p[0], p[1], rest, near=p[2]) for p in stations]
        missing = [p for p, h in zip(stations, under) if h is None]
        if missing and strict:
            raise ValueError(f"{op['id']}: no ground under {len(missing)} of {len(stations)} places, the first at "
                             f"{missing[0][3]:.1f} m: pass heights='path' to take the road's heights from the line")
        # A road laid before the ground under it was cut away must not stop the other calls.
        self.lost = len(missing)
        under = [p[2] if h is None else h for p, h in zip(stations, under)]
        over = op["width"] if op["level_over"] is None else op["level_over"]
        self.profile = _ground_profile(stations, under, over, op["closed"], self.length)

    def target(self, piece, t):
        a, b = self.profile[piece], self.profile[(piece + 1) % len(self.profile)]
        return a + (b - a) * t


def _ground_overlap(a, b, apart, skip):
    """The first span of road `a` that runs within `apart` of road `b`, as metres along `a`,
    or None. `skip` metres along leave a road its own neighbours out (b is a)."""
    reach = _GroundRegion(b.middle, apart)
    for i, span in enumerate(a.middle):
        for j in reach.grid.within(*_ground_box(span, apart)):
            if skip is not None:
                along = abs(a.stations[i][3] - b.stations[j][3])
                if a.op["closed"]:
                    along = min(along, a.length - along)
                if along <= skip:
                    continue
            if _ground_gap(span, b.middle[j]) < apart - 1e-3:
                return a.stations[i][3]
    return None


# ---- one operation ----

def _ground_level(meshes, op, laid, z, pads):
    """The heights after `op` on the state `z`, and what it did.

    Every face that touches the footprint (or the road) grown by the margin goes to the
    target whole, so no face under it is left on a slope; from the edge of that flat part
    the ground eases back over `falloff` metres. A face over other ground (`_GROUND_OVERHANG`
    above the target) and its vertices stay."""
    if op["op"] == "conform":
        margin, falloff, amount, mode, hold = op["margin"], op["falloff"], 1.0, op["mode"], False
        region = _GroundRegion(op["pieces"], margin + falloff)
        low = op["to"]

        def target(piece, t):
            return op["to"]
    else:
        half = op["width"] / 2
        margin, falloff, amount, mode, hold = half + op["margin"], op["falloff"], op["flatten"], "both", True
        region = _GroundRegion(laid.middle, margin + falloff)
        low, target = min(laid.profile), laid.target
    out = [list(h) for h in z]
    info = {"flat": set(), "past": 0.0, "overhangs": 0}
    if not amount:
        return out, info
    over, fixed = [set() for _ in meshes], set()
    for g, skipped in zip(meshes, over):
        for k in g.tops:
            mean = sum(g.rest[i] for i in g.tris[k]) / 3.0
            if mean - low <= _GROUND_OVERHANG:
                continue
            x, y = sum(p[0] for p in g.flat[k]) / 3.0, sum(p[1] for p in g.flat[k]) / 3.0
            d, piece, t = region.nearest(x, y)       # not everywhere: that is the whole road per face
            if (piece >= 0 and d <= margin + falloff and mean - target(piece, t) > _GROUND_OVERHANG
                    and _ground_below(meshes, x, y, mean - _GROUND_UNDER)):
                skipped.add(k)
                fixed.update(g.key[i] for i in g.tris[k])
        info["overhangs"] += len(skipped)
    rim, flat = {}, set()
    for g, skipped in zip(meshes, over):
        for k in g.tops:
            if k in skipped or not region.touches(list(g.flat[k]), margin):
                continue
            t = g.tris[k]
            flat.update(g.key[i] for i in t)
            for i, j, far in ((t[0], t[1], t[2]), (t[1], t[2], t[0]), (t[2], t[0], t[1])):
                a, b = g.key[i], g.key[j]
                if b < a:
                    a, b, i, j = b, a, j, i
                seg = [(g.world[i][0], g.world[i][1]), (g.world[j][0], g.world[j][1])]
                side = _ground_side(seg[0], seg[1], g.world[far]) > 0
                was = rim.get((a, b))
                if was is None:
                    rim[(a, b)] = (seg, side)
                elif was[1] != side:
                    rim[(a, b)] = (None, side)      # a face on each side: inside the level part
    # The ease starts where the level part ends, which is past the margin by up to a face:
    # measured from the footprint it would be squeezed into a steeper ramp. It is one for
    # every object of the ground, so their borders stay together. From outside, the distance
    # to the level part is the distance to its rim.
    edges = [seg for seg, _ in rim.values() if seg]
    level = _GroundRegion(edges, max(falloff, margin)) if edges else None
    movable = {g.key[i] for g in meshes for k in g.tops for i in g.tris[k]}
    for g, high, new in zip(meshes, z, out):
        for i, key in enumerate(g.key):
            if key not in movable or key in fixed or (key in pads and (hold or key not in flat)):
                continue
            x, y = g.world[i][0], g.world[i][1]
            if key in flat:
                w = 1.0
            else:
                u = level.nearest(x, y)[0] / falloff if level and falloff > 0 else 1.0
                if u >= 1.0:
                    continue
                w = 1.0 - u * u * (3.0 - 2.0 * u)
            d, piece, t = region.nearest(x, y, everywhere=True)
            if key in flat:
                info["past"] = max(info["past"], d - margin)
            h = high[i] + (target(piece, t) - high[i]) * w * amount
            if not ((mode == "raise" and h < high[i]) or (mode == "lower" and h > high[i])):
                new[i] = h
    info["flat"] = flat - fixed
    return out, info


# ---- what an operation did ----

def _ground_changes(meshes, before, after):
    steps = [b - a for x, y in zip(before, after) for a, b in zip(x, y) if abs(b - a) > _GROUND_EPS]
    return {
        "moved": len(steps),
        "max_raise": round(max([d for d in steps if d > 0] + [0.0]), 4),
        "max_cut": round(max([-d for d in steps if d < 0] + [0.0]), 4),
    }


def _ground_slopes(meshes, before, after):
    """(steepest before, after) of the ground faces an operation touched, in degrees, how
    many faces it crushed flat, and how many walls of the ground it changed."""
    steep = [0.0, 0.0]
    crushed = walls = 0
    for g, x, y in zip(meshes, before, after):
        tops = set(g.tops)
        for k in g.near:
            t = g.tris[k]
            if all(abs(y[i] - x[i]) <= _GROUND_EPS for i in t):
                continue
            a, b = g.normal(t, x), g.normal(t, y)
            crushed += a[3] > 1e-8 and b[3] < 0.01 * a[3]
            walls += k not in tops and abs(b[3] - a[3]) > 0.1 * a[3] + 1e-6
            if k in tops:
                for n, face in enumerate((a, b)):
                    steep[n] = max(steep[n], math.degrees(math.acos(min(1.0, abs(face[2])))))
    return round(steep[0], 1), round(steep[1], 1), crushed, walls


def _ground_open(meshes, before, after):
    """How many moved places are on an open border of the ground (all its objects taken
    together): where it ends, or where another object that was not passed goes on."""
    moved = {g.key[i] for g, x, y in zip(meshes, before, after) for i in range(len(x))
             if abs(y[i] - x[i]) > _GROUND_EPS}
    edges = {}
    for g in meshes:
        for t in g.tris:
            for i, j in ((t[0], t[1]), (t[1], t[2]), (t[2], t[0])):
                a, b = g.key[i], g.key[j]
                if a in moved or b in moved:
                    edge = (a, b) if a < b else (b, a)
                    edges[edge] = edges.get(edge, 0) + 1
    return len({k for edge, count in edges.items() if count == 1 for k in edge if k in moved})


# ---- the operations of a ground ----

def _ground_load(objs):
    """The meshes, and the operations their mesh data keeps."""
    meshes = [_GroundMesh(o) for o in objs]
    names = {o.name for o in objs}
    ops = []
    for g in meshes:
        if not g.state:
            continue
        # A copy of a ground carries the names of the original's set, and is none of them.
        absent = [] if g.obj.name not in g.state["grounds"] else sorted(
            n for n in g.state["grounds"] if n not in names and n in bpy.data.objects)
        if absent:
            raise ValueError(f"{g.obj.name} was worked on together with {', '.join(absent)}: pass them all as "
                             "a list, or their border cracks")
        for op in g.state["ops"]:
            same = next((o for o in ops if (o["op"], o["id"]) == (op["op"], op["id"])), None)
            if same is None:
                ops.append(op)
            elif same != op:
                raise ValueError(f"the grounds disagree about {op['id']!r}: restore them and run it again")
    return meshes, ops


def _ground_focus(meshes, ops):
    """Index the part of the ground the operations can reach: the faces that touch what they
    level, however long, and the ease around those."""
    boxes, eases = [], []
    for op in ops:
        if op["op"] == "conform":
            boxes.append(_ground_box([p for piece in op["pieces"] for p in piece], op["margin"]))
            eases.append(op["falloff"])
        else:
            # A sharp corner's outer point is up to 1.6 widths from the line.
            boxes.append(_ground_box(op["line"], 2.0 * op["width"] + op["margin"]))
            eases.append(max(op["falloff"], op["border"] if op["layer"] is not None else 0.0))
    if not boxes:
        return
    reach = list(boxes)
    for g in meshes:
        xy = [p[:2] for p in g.world]
        for a, b, c in g.tris:
            p, q, r = xy[a], xy[b], xy[c]
            x0, y0 = min(p[0], q[0], r[0]), min(p[1], q[1], r[1])
            x1, y1 = max(p[0], q[0], r[0]), max(p[1], q[1], r[1])
            for n, box in enumerate(boxes):
                if x0 <= box[2] and x1 >= box[0] and y0 <= box[3] and y1 >= box[1]:
                    got = reach[n]
                    reach[n] = (min(got[0], x0), min(got[1], y0), max(got[2], x1), max(got[3], y1))
    reach = [(b[0] - e, b[1] - e, b[2] + e, b[3] + e) for b, e in zip(reach, eases)]
    box = (min(b[0] for b in reach) - 1.0, min(b[1] for b in reach) - 1.0,
           max(b[2] for b in reach) + 1.0, max(b[3] for b in reach) + 1.0)
    for g in meshes:
        g.focus(box)
    if not any(g.tops for g in meshes):
        if not any(g.normal(t, g.rest)[2] * g.sign > _GROUND_TOP for g in meshes for t in g.tris):
            names = ", ".join(g.obj.name for g in meshes)
            raise ValueError(f"{names}: no face looks up: nothing here is ground")


def _ground_replay(meshes, ops, which=None):
    """Every operation in order from the untouched ground. Returns the heights, the roads
    laid out, and (before, after, info) of the operation `which`."""
    z = [list(g.rest) for g in meshes]
    pads, roads, asked = set(), {}, None
    for n, op in enumerate(ops):
        laid = None
        if op["op"] == "road":
            laid = roads[op["id"]] = _GroundRoad(op)
            laid.heights(meshes, strict=n == which)
        after, info = _ground_level(meshes, op, laid, z, pads)
        if op["op"] == "conform":
            # Where "raise" or "lower" kept the ground off the height, it is not a pad.
            info["held"] = sum(1 for g, x, y in zip(meshes, z, after) for i, k in enumerate(g.key)
                               if k in pads and k in info["flat"] and abs(y[i] - x[i]) > _GROUND_EPS)
            pads |= {k for g, y in zip(meshes, after) for i, k in enumerate(g.key)
                     if k in info["flat"] and abs(y[i] - op["to"]) <= 2 * _GROUND_EPS}
        if n == which:
            asked = (z, after, info)
        z = after
    # A vertex already where it goes stays to the bit, so a second run writes the same bytes.
    z = [[was if abs(h - was) <= _GROUND_EPS else h for was, h in zip(g.z, high)] for g, high in zip(meshes, z)]
    return z, roads, asked


def _ground_put(ops, op):
    """The operations with `op` in the place of the one it replaces, or at the end."""
    same = [n for n, o in enumerate(ops) if (o["op"], o["id"]) == (op["op"], op["id"])]
    out = list(ops)
    if same:
        out[same[0]] = op
        return out, same[0]
    return out + [op], len(out)


def _ground_warnings(meshes, before, after, info, walls, crushed):
    out = []
    if walls:
        out.append(f"{walls} sideways faces of the ground changed height: a retaining wall or a step is within "
                   "the margin and the falloff; lower them if it should stay")
    if crushed:
        out.append(f"{crushed} faces were crushed to nothing (a step or a wall in the ground mesh)")
    if info["overhangs"]:
        out.append(f"{info['overhangs']} faces over other ground (a bridge, a ledge) were left where they are")
    border = _ground_open(meshes, before, after)
    if border:
        out.append(f"{border} moved vertices are on an open border: if the ground goes on in another object, "
                   "pass both as a list or it cracks there (at the edge of the world this is nothing)")
    if any(g.obj.data.has_custom_normals for g in meshes):
        out.append("the custom normals were kept: they no longer fit the moved surface")
    if any(g.obj.data.users > 1 for g in meshes):
        out.append("a mesh was shared: its object got its own copy")
    return out


# ---- the ribbons ----

def _ground_ribbon(meshes, z, laid):
    """The mesh of a road over the heights `z`: vertices, faces, UVs and its numbers."""
    op, stations, profile = laid.op, laid.stations, laid.profile
    n, across, lift, strip = len(stations), op["across"], op["lift"], op["strip"]
    index, verts, rows, off = {}, [], [], 0
    for i, p in enumerate(stations):
        row = []
        for k in range(across + 1):
            d = -1.0 + 2.0 * k / across
            edge = p[4] if d < 0 else p[5]
            x, y = p[0] + (edge[0] - p[0]) * abs(d), p[1] + (edge[1] - p[1]) * abs(d)
            # A corner's inner point is one vertex for all the places that reach it.
            key = ("edge", round(x, 6), round(y, 6)) if abs(d) == 1.0 else ("inside", i, k)
            if key not in index:
                h = _ground_height(meshes, x, y, z, near=profile[i])
                off += h is None
                index[key] = len(verts)
                verts.append([x, y, (profile[i] if h is None else h) + lift])
            row.append(index[key])
        rows.append(row)
    # U runs along the road as it lies, slopes and all.
    run = [0.0]
    for i in range(laid.spans):
        j = (i + 1) % n
        run.append(run[-1] + math.hypot(math.dist(stations[i][:2], stations[j][:2]), profile[j] - profile[i]))
    times = run[-1] / (op["repeat"] or op["width"])
    if op["closed"]:
        times = max(1, round(times))
    faces, uvs = [], []
    for i in range(laid.spans):
        j = (i + 1) % n
        for k in range(across):
            corners = [(i, k, run[i]), (i, k + 1, run[i]), (j, k + 1, run[i + 1]), (j, k, run[i + 1])]
            for tri in ((0, 1, 2), (0, 2, 3)):
                face = [rows[corners[c][0]][corners[c][1]] for c in tri]
                if len(set(face)) < 3:
                    continue
                faces.append(face)
                uvs += [(corners[c][2] / run[-1] * times,
                         strip[0] + (strip[1] - strip[0]) * corners[c][1] / across) for c in tri]

    def over(face):
        return _ground_under(meshes, z, [tuple(verts[v][:2]) for v in face], [verts[v][2] for v in face])
    raised = [0.0] * len(verts)
    for face in faces:
        found = over(face)
        if found and found[1] + lift / 2 > 0:
            for v in face:
                raised[v] = max(raised[v], found[1] + lift / 2)
    for v, up in enumerate(raised):
        verts[v][2] += up
    found = [f for f in map(over, faces) if f]

    cross = 0.0
    for i, p in enumerate(stations):
        h = [_ground_height(meshes, p[4][0] + (p[5][0] - p[4][0]) * k / across,
                            p[4][1] + (p[5][1] - p[4][1]) * k / across, z, near=profile[i])
             for k in range(across + 1)]
        mid = _ground_height(meshes, p[0], p[1], z, near=profile[i])
        cross = max([cross] + [abs(v - mid) for v in h if v is not None and mid is not None])
    grade = max((abs(profile[(i + 1) % n] - profile[i]) /
                 max(1e-9, math.dist(stations[i][:2], stations[(i + 1) % n][:2])) for i in range(laid.spans)),
                default=0.0)
    return verts, faces, uvs, {
        "length": round(laid.length, 3), "places": n, "triangles": len(faces), "width": op["width"],
        "repeat": round(run[-1] / times, 4),
        "grade_deg": round(math.degrees(math.atan(grade)), 1),
        "cross_fall": round(cross, 4),
        "clearance": round(-max(f[1] for f in found), 4) if found else None,
        "float": round(-min(f[0] for f in found), 4) if found else None,
        "raised_to_clear": round(max(raised), 4),
        "off_ground": round(off / len(verts), 4),
    }


def _ground_digest(obj):
    """What a road object holds, so that hand work on it is not thrown away."""
    me = obj.data
    out = [[round(c, 4) for v in me.vertices for c in v.co], [list(p.vertices) for p in me.polygons],
           [[round(c, 4) for d in uv.data for c in d.uv] for uv in me.uv_layers],
           sorted(a.name for a in me.color_attributes), [g.name for g in obj.vertex_groups]]
    for a in sorted(me.color_attributes, key=lambda a: a.name):
        out.append([round(c, 3) for d in a.data for c in d.color])
    return hashlib.sha256(json.dumps(out).encode()).hexdigest()


def _ground_edited(obj):
    return "trino_road" not in obj or obj["trino_road"] != _ground_digest(obj)


def _ground_put_ribbon(collection, name, verts, faces, uvs, material):
    old = bpy.data.objects.get(name)
    me = bpy.data.meshes.new(name)
    if old:
        bpy.context.view_layer.update()
        m = _ground_rows(old.matrix_world)
        inv = _ground_inverse(m)[1]
        verts = [tuple(sum(inv[r][k] * (p[k] - m[k][3]) for k in range(3)) for r in range(3)) for p in verts]
    me.from_pydata(verts, [], faces)
    me.uv_layers.new(name="UVMap").data.foreach_set("uv", [c for uv in uvs for c in uv])
    me.polygons.foreach_set("use_smooth", [True] * len(faces))
    if material:
        me.materials.append(bpy.data.materials.get(material) or bpy.data.materials.new(material))
    elif old:
        for kept in old.data.materials:
            me.materials.append(kept)
    me.update()
    if old:
        before, old.data = old.data, me
        if not before.users:
            bpy.data.meshes.remove(before)
        me.name = name
    else:
        old = bpy.data.objects.new(name, me)
        collection.objects.link(old)
    old["trino_road"] = _ground_digest(old)


# ---- the painted weights ----

def _ground_colors(me, name):
    a = me.color_attributes[name]
    flat = [0.0] * (len(a.data) * 4)
    a.data.foreach_get("color", flat)
    at = [l.vertex_index for l in me.loops] if a.domain == 'CORNER' else list(range(len(me.vertices)))
    return a, flat, at


def _ground_layer(me, name):
    """A new color attribute for weights, all 0. Returns the name Blender gave it."""
    active, render = me.color_attributes.active_color, me.color_attributes.render_color_index
    active = active.name if active else None
    render = me.color_attributes[render].name if render >= 0 and me.color_attributes else None
    if not me.color_attributes:
        # The exporter takes the active color as the model's: weights alone would paint
        # the ground black in the game.
        white = me.color_attributes.new("Color", 'FLOAT_COLOR', 'CORNER')
        white.data.foreach_set("color", [1.0] * (len(me.loops) * 4))
        active = render = white.name
    new = me.color_attributes.new(name, 'FLOAT_COLOR', 'CORNER')
    name = new.name                     # Blender renames it when something else has the name
    me.color_attributes[name].data.foreach_set("color", [0.0, 0.0, 0.0, 1.0] * len(me.loops))
    me.color_attributes.active_color = me.color_attributes[active]
    me.color_attributes.render_color_index = [a.name for a in me.color_attributes].index(render)
    return name


def _ground_paint(g, layer, channel, weights, names, dry_run):
    """Raise a channel of a color attribute to `weights` (one a vertex, None when no road
    paints it any more) over what was there before any road painted; what was painted
    higher stays, and so does what a person painted since. `names` maps a wanted layer to
    the one Blender made. Returns how many vertices the roads raise."""
    me = g.obj.data
    name = names.get(layer, layer)
    if me.color_attributes.get(name) is None:
        if weights is None or not any(w > _GROUND_EPS for w in weights):
            return 0
        if dry_run:
            return sum(1 for w in weights if w > _GROUND_EPS)
        name = names[layer] = _ground_layer(me, name)
    attr, flat, at = _ground_colors(me, name)
    current = flat[channel::4]
    track = f"trino_paint_{channel}_{name}"[:60]
    kept = me.attributes.get(track)
    base = current
    if kept:
        pairs = _ground_vectors(kept.data, "vector")
        base = [was if abs(now - out) <= 1e-6 else now for now, (was, out, _) in zip(current, pairs)]
    # A byte color is stored as sRGB: near 1 one step of it is 0.009 of the weight. Less
    # than that is the same weight.
    close = 0.006 if attr.data_type == 'BYTE_COLOR' else 1e-4
    out = [weights[v] if weights and weights[v] > b + close else b for v, b in zip(at, base)]
    raised = len({v for v, now, b in zip(at, out, base) if now != b})
    if dry_run:
        return raised
    if any(abs(a - b) > 1e-6 for a, b in zip(out, current)):
        flat[channel::4] = out
        attr.data.foreach_set("color", flat)
    if weights is None:
        if kept:
            me.attributes.remove(me.attributes.get(track))
    else:
        domain = attr.domain
        _, stored, _ = _ground_colors(me, name)          # as the attribute holds it
        kept = me.attributes.get(track) or me.attributes.new(track, 'FLOAT_VECTOR', domain)
        kept.data.foreach_set("vector", [v for b, s in zip(base, stored[channel::4]) for v in (b, s, 0.0)])
    me.update()
    return raised


def _ground_weights(meshes, roads, layer, channel):
    """One weight a vertex for each mesh, the most any road of this layer gives it."""
    out = [[0.0] * len(g.key) for g in meshes]
    found = False
    for laid in roads.values():
        op = laid.op
        if (op["layer"], op["channel"]) != (layer, channel):
            continue
        found = True
        half, border = op["width"] / 2, op["border"]
        edge = _GroundRegion(laid.middle, half + border)
        for g, weights in zip(meshes, out):
            for v in {i for k in g.tops for i in g.tris[k]}:
                d = edge.nearest(g.world[v][0], g.world[v][1])[0]
                u = (d - half) / border if border > 0 else (0.0 if d <= half else 1.0)
                if u < 1.0:
                    u = max(0.0, u)
                    weights[v] = max(weights[v], op["strength"] * (1.0 - u * u * (3.0 - 2.0 * u)))
    return out if found else [None] * len(meshes)


# ---- writing it all ----

def _ground_commit(meshes, ops, z, roads, asked, dry_run, dropped=()):
    """Write the heights, the ribbons and the weights. Returns (changed vertices, what each
    road's ribbon measured, how many vertices `asked` road raises, ribbons left alone).
    `dropped` are road operations taken away, whose weights go."""
    changed = sum(1 for g, high in zip(meshes, z) for a, b in zip(g.z, high) if a != b)
    ribbons, kept = {}, []
    for name, laid in roads.items():
        old = bpy.data.objects.get(name)
        if name != asked and (old is None or _ground_edited(old)):
            kept.append(name)
            continue
        ribbons[name] = _ground_ribbon(meshes, z, laid)
    layers = []
    for op in [o for o in ops if o["op"] == "road"] + [o for o in dropped if o["op"] == "road"]:
        if op["layer"] is not None and (op["layer"], op["channel"]) not in layers:
            layers.append((op["layer"], op["channel"]))
    names = {}
    for g in meshes:
        names.update((g.state or {}).get("layers", {}))
    weighted = 0
    for layer, channel in layers:
        for g, weights in zip(meshes, _ground_weights(meshes, roads, layer, channel)):
            count = _ground_paint(g, layer, channel, weights, names, dry_run)
            if asked and (roads[asked].op["layer"], roads[asked].op["channel"]) == (layer, channel):
                weighted += count
    if not dry_run:
        state = {"v": 1, "grounds": sorted(g.obj.name for g in meshes), "ops": ops, "layers": names}
        for g, high in zip(meshes, z):
            g.write(high, state)
        for name, (verts, faces, uvs, _) in ribbons.items():
            _ground_put_ribbon(meshes[0].obj.users_collection[0], name, verts, faces, uvs, roads[name].op["material"])
    return changed, {name: r[3] for name, r in ribbons.items()}, weighted, kept


def _ground_lost(roads):
    return [f"road {n!r} has no ground under {laid.lost} of its places any more: the line's heights stand in "
            "there" for n, laid in roads.items() if laid.lost]


def _ground_report_name(objs):
    return objs[0].name if len(objs) == 1 else [o.name for o in objs]


@_ground_in_object_mode
def restore(objs, name=None):
    """Take back every height, weight and operation `conform` and `road` gave a ground; with
    `name`, only that building or road, the others staying as a first run without it. Edits
    made by hand since stay, and so do the ribbons (objects of their own)."""
    meshes, ops = _ground_load(objs)
    gone = [o for o in ops if name is None or o["id"] == name]
    if name is not None and not gone:
        raise ValueError(f"no operation named {name!r}: there are {', '.join(repr(o['id']) for o in ops) or 'none'}")
    left = [o for o in ops if o not in gone]
    _ground_focus(meshes, ops)
    if left:
        z, roads, _ = _ground_replay(meshes, left)
        changed = _ground_commit(meshes, left, z, roads, None, False, dropped=gone)[0]
        return {"restored": changed, "removed": [o["id"] for o in gone], "left": [o["id"] for o in left]}
    names = {}
    for g in meshes:
        names.update((g.state or {}).get("layers", {}))
    for g in meshes:
        for op in gone:
            if op["op"] == "road" and op["layer"] is not None:
                _ground_paint(g, op["layer"], op["channel"], None, names, False)
    restored = 0
    for g in meshes:
        me = g.obj.data
        if me.attributes.get(_GROUND_MOVED) is not None:
            back = [(-x, -y, -z) for x, y, z in g.moved]
            _ground_add(me.vertices, back)
            for key in me.shape_keys.key_blocks if me.shape_keys else ():
                _ground_add(key.data, back)
            me.attributes.remove(me.attributes.get(_GROUND_MOVED))
            restored += sum(1 for m in g.moved if any(m))
        if _GROUND_STATE in me:
            del me[_GROUND_STATE]
        me.update()
    return {"restored": restored, "removed": [o["id"] for o in gone], "left": []}


# ---- conform ----

def _ground_meshes_of(roots):
    out, todo = {}, list(roots)
    while todo:
        o = todo.pop()
        if o.type == 'MESH':
            out[o.name] = o
        todo.extend(o.children)
    return [out[k] for k in sorted(out)]


def _ground_outline(objects, z):
    """The convex hull of where the objects' faces cross the height `z`, and their lowest
    point."""
    graph = bpy.context.evaluated_depsgraph_get()
    points, low, high = [], math.inf, -math.inf
    for o in objects:
        seen = o.evaluated_get(graph)
        me = seen.to_mesh()
        me.calc_loop_triangles()
        m = _ground_rows(seen.matrix_world)
        w = [_ground_apply(m, p) for p in _ground_vectors(me.vertices, "co")]
        low, high = min([low] + [p[2] for p in w]), max([high] + [p[2] for p in w])
        for t in me.loop_triangles:
            for i, j in zip(t.vertices, list(t.vertices[1:]) + [t.vertices[0]]):
                a, b = w[i], w[j]
                if a[2] == z:
                    points.append(a[:2])
                elif (a[2] - z) * (b[2] - z) < 0:
                    k = (z - a[2]) / (b[2] - a[2])
                    points.append((a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k))
        seen.to_mesh_clear()
    out = _ground_hull(points)
    if len(out) < 3:
        raise ValueError(f"no wall crosses the height {z:.2f} (the footprint's objects go from {low:.2f} to "
                         f"{high:.2f}): pass height=, the building's base, or the footprint as points")
    return out, low


def _ground_footprint(meshes, footprint, height, slice_at):
    """(pieces, base height, outline or None, the objects or None, their lowest point)."""
    if footprint is None:
        pieces, heights, faces, picked = [], [], 0, 0
        for g in meshes:
            me = g.obj.data
            chosen = {p.index: p for p in me.polygons if p.select}
            faces, picked = faces + len(me.polygons), picked + len(chosen)
            # The selection's height is the untouched ground's, whatever was done to it.
            heights += [g.rest[v] for v in sorted({v for p in chosen.values() for v in p.vertices})]
            me.calc_loop_triangles()
            pieces += [[g.world[i][:2] for i in t.vertices] for t in me.loop_triangles if t.polygon_index in chosen]
        if not picked or picked == faces:
            raise ValueError("no footprint: select some faces of the ground (not all of them), or name "
                             "the building's objects, or give points")
        pieces = [p for p in pieces if abs(_ground_side(*p)) > 1e-10]
        base = height if height is not None else sum(heights) / len(heights)
        return pieces, base, None, None, None
    items = footprint if isinstance(footprint, (list, tuple)) else [footprint]
    if items and isinstance(items[0], (list, tuple)):
        outline = [(float(p[0]), float(p[1])) for p in items]
        if len(outline) < 3:
            raise ValueError("a footprint given as points needs three of them")
        if height is None:
            raise ValueError("a footprint given as points needs height=, the building's base")
        return [outline], height, outline, None, None
    roots = [_ground_object(o) for o in items]
    for g in meshes:
        if g.obj in roots:
            raise ValueError(f"{g.obj.name} cannot be its own footprint")
    bpy.context.view_layer.update()
    base = height if height is not None else min(float(o.matrix_world.translation.z) for o in roots)
    outline, low = _ground_outline(_ground_meshes_of(roots), base + slice_at)
    return [outline], base, outline, roots, low


def _ground_places(pieces, step):
    """Points all over the pieces and along their edges."""
    seen = set()
    for p in pieces:
        x0, y0, x1, y1 = _ground_box(p)
        nx, ny = max(1, math.ceil((x1 - x0) / step)), max(1, math.ceil((y1 - y0) / step))
        for i in range(nx + 1):
            for j in range(ny + 1):
                x, y = x0 + (x1 - x0) * i / nx, y0 + (y1 - y0) * j / ny
                if _ground_inside(x, y, p):
                    seen.add((x, y))
        for (ax, ay), (bx, by) in zip(p, p[1:] + p[:1]):
            n = max(1, math.ceil(math.dist((ax, ay), (bx, by)) / step))
            seen.update((ax + (bx - ax) * k / n, ay + (by - ay) * k / n) for k in range(n))
    return sorted(seen)


@_ground_in_object_mode
def conform(objs, footprint=None, height=None, offset=0.0, margin=0.5, falloff=2.0, mode="both",
            slice_at=0.1, name=None, dry_run=False):
    """Level the ground under a building.

    `footprint`: the building's objects (an object, a name, or a list; children count), its
    outline being the convex hull of where their faces cross `slice_at` above the base; or a
    list of (x, y) points, any simple polygon; or None, the ground's selected faces.
    `name`: the building's, by which a later call replaces this one (default: the first
    object's; points and selections need it).
    `height`: the building's base (default: the lowest origin of the objects; the selection's
    mean height). The ground goes to `height + offset`.
    `margin`: metres around the outline that are level too. `falloff`: metres over which the
    ground eases back from the level part's edge. `mode`: "both", "raise" (a garden bed:
    nothing goes down) or "lower".

    Returns the report; `dry_run` changes nothing."""
    if mode not in ("both", "raise", "lower"):
        raise ValueError(f"mode is both, raise or lower, not {mode!r}")
    if margin < 0 or falloff < 0:
        raise ValueError("margin and falloff are metres, 0 or more")
    meshes, ops = _ground_load(objs)
    pieces, base, outline, roots, low = _ground_footprint(meshes, footprint, height, slice_at)
    if name is None:
        if not roots:
            raise ValueError("pass name=, the building this ground is for: a later call with it replaces this one")
        name = roots[0].name
    to = base + offset
    op = {"op": "conform", "id": name, "pieces": [[list(p) for p in piece] for piece in pieces],
          "to": to, "margin": margin, "falloff": falloff, "mode": mode}
    ops, which = _ground_put(ops, op)
    _ground_focus(meshes, ops)
    z, roads, (before, after, info) = _ground_replay(meshes, ops, which)

    gap, missed, places = 0.0, 0, _ground_places(pieces, 0.25)
    for x, y in places:
        h = _ground_height(meshes, x, y, z, near=to)
        if h is None:
            missed += 1
            continue
        d = h - to
        gap = max(gap, abs(d) if mode == "both" else max(0.0, -d if mode == "raise" else d))
    slope_before, slope, crushed, walls = _ground_slopes(meshes, before, after)
    warnings = _ground_warnings(meshes, before, after, info, walls, crushed) + _ground_lost(roads)
    changed, _, _, kept = _ground_commit(meshes, ops, z, roads, None, dry_run)
    report = {
        "op": "conform", "ground": _ground_report_name(objs), "name": name, "dry_run": dry_run, "mode": mode,
        "height": round(to, 4),
        "below_base": round(max(0.0, base - low), 4) if low is not None else None,
        "outline": [[round(x, 3), round(y, 3)] for x, y in outline] if outline else None,
        **_ground_changes(meshes, before, after),
        "changed": changed,
        "gap": round(gap, 4),
        "uncovered": round(missed / max(1, len(places)), 4),
        "flat_past_margin": round(info["past"], 3),
        "pads_moved": info["held"],
        "overhangs": info["overhangs"],
        "slope_before_deg": slope_before, "slope_deg": slope,
        "crushed_faces": crushed, "walls_changed": walls,
        "operations": [o["id"] for o in ops],
        "warnings": warnings,
    }
    if missed:
        warnings.append(f"{report['uncovered']:.0%} of the footprint has no ground under it")
    if info["held"]:
        warnings.append(f"{info['held']} vertices of an earlier pad went to this one's height: the two footprints "
                        "are closer than the ground's edges allow")
    edge = max(g.edge for g in meshes)
    if info["past"] > max(margin, 0.5):
        warnings.append(f"the level part reaches {info['past']:.2f} m past the margin: the ground's edges are "
                        f"{edge:.2f} m long, subdivide it around the building")
    warnings += [f"the ribbon of {n!r} is gone or was edited by hand: it was left as it is" for n in kept]
    return report


# ---- road ----

def engine_to_blender(p, mirror_x):
    """A place in the engine (x, up, z) as Blender has it, for a model exported with glTF's
    Y up; `mirror_x` as the ground's manifest entry says."""
    return (-p[0] if mirror_x else p[0], -p[2], p[1])


def scene_path(scene, entity, mirror_x, within=None, key=None, step=0.5, smooth=False, closed=False,
               project=None):
    """A path of #338 as `road` takes it: `cargo xtask scene path`, which places and samples it
    as the engine does. `mirror_x` is the ground model's in the manifest (False unless it says
    so). `within` names the ground's entity when it does not stand at the origin; `project` a
    game's folder, outside the engine (`scene` is then relative to it). Returns
    {"line", "closed", "length"}, the line in Blender's coordinates."""
    cmd = ["cargo", "xtask", "scene", "path", scene, entity, "--step", str(step), "--json"]
    cmd += ["--project", os.path.abspath(project)] if project else []
    cmd += ["--within", within] if within else []
    cmd += ["--key", key] if key else []
    cmd += ["--smooth"] if smooth else []
    cmd += ["--closed"] if closed else []
    p = subprocess.run(cmd, cwd=globals().get("REPO") or os.getcwd(), capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(p.stderr[-2000:])
    out = json.loads(p.stdout)
    return {"line": [engine_to_blender(q, mirror_x) for q in out["samples"]],
            "closed": out["closed"], "length": out["length"]}


@_ground_in_object_mode
def road(objs, line, width=4.0, closed=False, name="road", strip=(0.0, 1.0), repeat=None,
         heights="ground", level_over=None, flatten=1.0, margin=0.3, falloff=1.5, lift=0.02, across=4,
         step=0.5, layer="Layers", channel=0, border=0.8, strength=1.0, material=None, replace=False,
         dry_run=False):
    """A ribbon along `line` (Blender world places; `scene_path` reads the engine's), the
    ground levelled across it, and a layer's weight painted at its borders.

    `name`: the ribbon object's, by which a later call replaces this road.
    `strip`: the band (v0, v1) of a trim sheet it wears, across the road; U runs along it,
    one repeat each `repeat` metres (default the width; a closed road's is adjusted to meet).
    `heights`: "ground" follows the untouched ground, averaged over `level_over` metres
    (default the width); "path" takes the line's own. `flatten`: 0 leaves the ground, 1
    levels it across the road and its `margin`, easing back over `falloff`.
    `layer`, `channel`: the color attribute and channel (0..2) raised to `strength` at the
    border and down to 0 `border` metres out; None paints nothing. Where the attribute is
    new, the active color stays what it was.

    The ribbon is `lift` over the ground and raised where the ground would show through it.
    It is generated: running again replaces it, and refuses when it was edited by hand.
    A road over itself or over another road is not supported: the report warns."""
    if heights not in ("ground", "path"):
        raise ValueError(f"heights is ground or path, not {heights!r}")
    if not (width > 0 and step > 0 and across >= 1 and 0 <= flatten <= 1 and channel in (0, 1, 2)):
        raise ValueError("width and step are over 0, across 1 or more, flatten 0 to 1, channel 0 to 2")
    old = bpy.data.objects.get(name)
    if old is not None and ("trino_road" not in old or (_ground_edited(old) and not replace)):
        why = "is not a road this made" if "trino_road" not in old else "was edited by hand: pass replace=True to lose that"
        raise ValueError(f"{name} {why} (or pass another name=)")
    if any(o.name == name for o in objs):
        raise ValueError("the road needs a name of its own")
    meshes, ops = _ground_load(objs)
    op = {"op": "road", "id": name, "line": [[float(c) for c in p[:3]] for p in line], "width": width,
          "closed": bool(closed), "strip": list(strip), "repeat": repeat, "heights": heights,
          "level_over": level_over, "flatten": flatten, "margin": margin, "falloff": falloff, "lift": lift,
          "across": int(across), "step": step, "layer": layer, "channel": channel, "border": border,
          "strength": strength, "material": material}
    replaced = [o for o in ops if (o["op"], o["id"]) == ("road", name)]
    ops, which = _ground_put(ops, op)
    _ground_stations(op["line"], op["closed"], width, step)      # refuse before any work
    _ground_focus(meshes, ops)
    z, roads, (before, after, info) = _ground_replay(meshes, ops, which)

    laid = roads[name]
    slope_before, slope, crushed, walls = _ground_slopes(meshes, before, after)
    warnings = _ground_warnings(meshes, before, after, info, walls, crushed) + _ground_lost(roads)
    changed, ribbons, weighted, kept = _ground_commit(meshes, ops, z, roads, name, dry_run, dropped=replaced)
    own = _ground_overlap(laid, laid, width, 2.0 * width)
    crosses = [n for n, other in roads.items()
               if n != name and _ground_overlap(laid, other, (width + other.op["width"]) / 2, None) is not None]
    report = {
        "op": "road", "ground": _ground_report_name(objs), "object": name, "dry_run": dry_run,
        **ribbons[name],
        **_ground_changes(meshes, before, after),
        "changed": changed,
        "overhangs": info["overhangs"],
        "slope_before_deg": slope_before, "slope_deg": slope,
        "crushed_faces": crushed, "walls_changed": walls,
        "self_overlap_at": None if own is None else round(own, 2),
        "crosses": crosses,
        "operations": [o["id"] for o in ops],
        "warnings": warnings,
    }
    if layer is not None:
        report["weighted"] = weighted
    if report["off_ground"]:
        warnings.append(f"{report['off_ground']:.0%} of the ribbon has no ground under it")
    if own is not None:
        warnings.append(f"the road runs over itself at {own:.1f} m: crossings are not supported (the two "
                        "ribbons flicker)")
    if crosses:
        warnings.append(f"the road runs over {', '.join(map(repr, crosses))}: crossings and junctions are not "
                        "supported (the ribbons flicker and each levels the other's ground)")
    edge = max(g.edge for g in meshes)
    if layer is not None and edge > max(border, 0.01):
        warnings.append(f"the ground's edges are {edge:.2f} m long and the border {border:.2f} m: "
                        "the weight will not follow it, subdivide along the road")
    warnings += [f"the ribbon of {n!r} is gone or was edited by hand: it was left as it is" for n in kept]
    return report
