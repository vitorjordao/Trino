# The ground under a building and a road over it (issue #375, ADR 0131), on the ground
# mesh's own source, in Blender.
#
# Load: exec(open(r"<repo>/tools/blender/ground_tools.py", encoding="utf-8").read(), ns)
#
#   ns["conform"]("Ground", "House", offset=-0.05, dry_run=True)   # what it would do
#   r = ns["conform"]("Ground", "House", offset=-0.05)            # the ground under the house
#   p = ns["scene_path"]("scenes/x.scene.ron", "lane")             # a path of #338, sampled by the engine
#   r = ns["road"]("Ground", p["line"], width=4.0, closed=p["closed"])
#   ns["restore"]("Ground")                                        # the heights as they were
#
# Meters, Z up, world coordinates. Only a vertex's height changes (and the same shift in
# every shape key): UVs, colors, groups and the topology stay. What each vertex was moved
# by is kept in the attribute `trino_moved`, so `restore` can take it back and a second
# run moves nothing. No randomness, so no seed: the same mesh gives the same bytes.
#
# The level ground of a `conform` is a pad (the attribute `trino_pad`): a road never moves
# it, and another conform only where its own level ground takes it. So the houses and the
# road go in either order; after a conform beside a road, run the road again so that the
# ribbon rides over the pad.
import hashlib, json, math, os, subprocess

import bpy

EPS = 1e-4          # a vertex this close to where it goes stays
WELD = 1e-5         # vertices this close are one place: a split seam does not crack
TOP = 0.2           # a face is ground when its normal's height is over this
OVERHANG = 2.0      # ground this far above the ribbon is a bridge over the road, not under it
MOVED = "trino_moved"
PAD = "trino_pad"


# ---- flat geometry (plain numbers) ----

def _segment(px, py, ax, ay, bx, by):
    """(distance, t) from a point to a segment."""
    dx, dy = bx - ax, by - ay
    q = dx * dx + dy * dy
    t = 0.0 if q == 0.0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / q))
    ex, ey = ax + dx * t - px, ay + dy * t - py
    return math.sqrt(ex * ex + ey * ey), t


def _inside(x, y, poly):
    """Even-odd; a segment (two points) holds nothing."""
    if len(poly) < 3:
        return False
    hit, (ax, ay) = False, poly[-1]
    for bx, by in poly:
        if (ay > y) != (by > y) and x < ax + (bx - ax) * (y - ay) / (by - ay):
            hit = not hit
        ax, ay = bx, by
    return hit


def _side(a, b, c):
    return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])


def _gap(a, b):
    """The distance between two polygons or segments, 0 when they touch."""
    ea, eb = list(zip(a, a[1:] + a[:1])), list(zip(b, b[1:] + b[:1]))
    for p, q in ea:
        for r, s in eb:
            if _side(p, q, r) * _side(p, q, s) < 0 and _side(r, s, p) * _side(r, s, q) < 0:
                return 0.0
    if any(_inside(x, y, b) for x, y in a) or any(_inside(x, y, a) for x, y in b):
        return 0.0
    return min([_segment(*p, *r, *s)[0] for p in a for r, s in eb] + [_segment(*p, *r, *s)[0] for p in b for r, s in ea])


def _hull(points):
    pts = sorted(set((round(x, 5), round(y, 5)) for x, y in points))

    def half(run):
        out = []
        for p in run:
            while len(out) > 1 and _side(out[-2], out[-1], p) <= 1e-9:
                out.pop()
            out.append(p)
        return out[:-1]
    return half(pts) + half(pts[::-1]) if len(pts) > 2 else pts


def _area(poly):
    return 0.5 * sum(a[0] * b[1] - a[1] * b[0] for a, b in zip(poly, poly[1:] + poly[:1]))


def _clip(poly, tri):
    """The part of a polygon inside a counter-clockwise triangle."""
    for a, b in zip(tri, tri[1:] + tri[:1]):
        out = []
        for p, q in zip(poly, poly[1:] + poly[:1]):
            u, v = _side(a, b, p), _side(a, b, q)
            if u >= 0:
                out.append(p)
            if (u > 0 > v) or (u < 0 < v):
                t = u / (u - v)
                out.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t))
        poly = out
        if not poly:
            break
    return poly


def _height(tri, z, x, y):
    """The height of a triangle's plane at (x, y)."""
    a, b, c = tri
    d = _side(a, b, c)
    u, v = _side(a, (x, y), c) / d, _side(a, b, (x, y)) / d
    return z[0] + (z[1] - z[0]) * u + (z[2] - z[0]) * v


class _Grid:
    """Which things are near a place: each is put in every cell its box covers."""

    def __init__(self, boxes, cell):
        self.cell, self.cells = max(cell, 0.25), {}
        for i, box in enumerate(boxes):
            for key in self._keys(*box):
                self.cells.setdefault(key, []).append(i)

    def _keys(self, x0, y0, x1, y1):
        c = self.cell
        return [(i, j) for i in range(math.floor(x0 / c), math.floor(x1 / c) + 1)
                for j in range(math.floor(y0 / c), math.floor(y1 / c) + 1)]

    def at(self, x, y):
        return self.cells.get((math.floor(x / self.cell), math.floor(y / self.cell)), ())

    def within(self, x0, y0, x1, y1):
        return sorted({i for key in self._keys(x0, y0, x1, y1) for i in self.cells.get(key, ())})


def _box(points, grow=0.0):
    xs, ys = [p[0] for p in points], [p[1] for p in points]
    return (min(xs) - grow, min(ys) - grow, max(xs) + grow, max(ys) + grow)


class _Region:
    """Polygons (a footprint, selected faces) or segments (a road's middle)."""

    def __init__(self, pieces, reach):
        self.pieces = pieces
        self.boxes = [_box(p) for p in pieces]
        self.grid = _Grid([_box(p, reach) for p in pieces], max(reach, 1.0))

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
                if _inside(x, y, p):
                    return (0.0, i, 0.0)
                for a, b in zip(p, p[1:] + p[:1]) if len(p) > 2 else [(p[0], p[1])]:
                    d, t = _segment(x, y, *a, *b)
                    if d < out[0]:
                        out = (d, i, t)
            return out
        found = best(self.grid.at(x, y))
        return best(range(len(self.pieces))) if found[1] < 0 and everywhere else found

    def touches(self, tri, margin):
        x0, y0, x1, y1 = _box(tri, margin)
        for i in self.grid.within(x0, y0, x1, y1):
            bx0, by0, bx1, by1 = self.boxes[i]
            if bx0 <= x1 and bx1 >= x0 and by0 <= y1 and by1 >= y0 and _gap(tri, self.pieces[i]) <= margin:
                return True
        return False


# ---- the ground mesh ----

def _object(o):
    if isinstance(o, str):
        found = bpy.data.objects.get(o)
        if found is None:
            raise ValueError(f"no object named {o!r}")
        return found
    return o


def _rows(m):
    return [[float(m[i][j]) for j in range(4)] for i in range(3)]


def _apply(m, p):
    return tuple(m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3] for i in range(3))


def _linear_inverse(m):
    (a, b, c), (d, e, f), (g, h, i) = (row[:3] for row in m)
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    if abs(det) < 1e-12:
        raise ValueError("the object is scaled to nothing")
    return det, [[(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
                 [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
                 [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det]]


def _vectors(collection, name):
    flat = [0.0] * (len(collection) * 3)
    collection.foreach_get(name, flat)
    return [tuple(flat[i:i + 3]) for i in range(0, len(flat), 3)]


def _in_object_mode(fn):
    """A ground left in edit mode is worked on in object mode and put back: in edit mode a
    mesh's attributes hold no data."""
    def run(ground, *args, **kwargs):
        obj = _object(ground)
        if obj.mode != 'EDIT':
            return fn(obj, *args, **kwargs)
        active = bpy.context.view_layer.objects.active
        bpy.context.view_layer.objects.active = obj
        bpy.ops.object.mode_set(mode='OBJECT')
        try:
            return fn(obj, *args, **kwargs)
        finally:
            bpy.context.view_layer.objects.active = obj
            bpy.ops.object.mode_set(mode='EDIT')
            bpy.context.view_layer.objects.active = active
    run.__name__, run.__doc__ = fn.__name__, fn.__doc__
    return run


class _Ground:
    """The top of a mesh in the world. Nothing here writes until `write`."""

    def __init__(self, obj):
        obj = _object(obj)
        if obj.type != 'MESH' or not obj.data.polygons:
            raise ValueError(f"{obj.name}: not a mesh with faces")
        on = [m.name for m in obj.modifiers if m.show_viewport]
        if on:
            raise ValueError(f"{obj.name}: apply or remove its modifiers first ({', '.join(on)}): what is seen is not what is edited")
        bpy.context.view_layer.update()
        self.obj, me = obj, obj.data
        self.matrix = _rows(obj.matrix_world)
        det, self.inverse = _linear_inverse(self.matrix)
        self.co = _vectors(me.vertices, "co")
        self.world = [_apply(self.matrix, p) for p in self.co]
        moved = me.attributes.get(MOVED)
        self.moved = _vectors(moved.data, "vector") if moved else [(0.0, 0.0, 0.0)] * len(self.co)
        up = self.matrix[2]
        self.z = [p[2] for p in self.world]
        self.rest = [self.z[i] - (up[0] * m[0] + up[1] * m[1] + up[2] * m[2]) for i, m in enumerate(self.moved)]
        me.calc_loop_triangles()
        self.tris = [tuple(t.vertices) for t in me.loop_triangles]
        self.flat = [tuple(self.world[i][:2] for i in t) for t in self.tris]
        self.top = []
        for t in self.tris:
            n = self.normal(t, self.rest)
            # A mirrored object shows its faces the other way round.
            self.top.append(n[2] * (1.0 if det > 0 else -1.0) > TOP)
        places = {}
        self.group = [places.setdefault((round(x / WELD), round(y / WELD), round(self.rest[i] / WELD)), i)
                      for i, (x, y, _) in enumerate(self.world)]
        pad = me.attributes.get(PAD)
        self.padded = [False] * len(self.co)
        if pad:
            pad.data.foreach_get("value", self.padded)
        self.pads = {self.group[i] for i, on in enumerate(self.padded) if on}
        self.movable = sorted({self.group[i] for t, top in zip(self.tris, self.top) if top for i in t})
        if not self.movable:
            raise ValueError(f"{obj.name}: no face looks up: nothing here is ground")
        edges = sorted(math.dist(a, b) for t, top in zip(self.flat, self.top) if top
                       for a, b in ((t[0], t[1]), (t[1], t[2])))
        self.edge = edges[len(edges) // 2]
        self.tops = [k for k, top in enumerate(self.top) if top and abs(_side(*self.flat[k])) > 1e-10]
        self.grid = _Grid([_box(self.flat[k]) for k in self.tops], max(self.edge, 0.5))

    def normal(self, t, z):
        a, b, c = ((self.world[i][0], self.world[i][1], z[i]) for i in t)
        u, v = [b[k] - a[k] for k in range(3)], [c[k] - a[k] for k in range(3)]
        n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
        l = math.sqrt(sum(k * k for k in n)) or 1.0
        return (n[0] / l, n[1] / l, n[2] / l, l / 2.0)

    def height(self, x, y, z, near=None):
        """The ground's height at (x, y): the highest, or the closest to `near`."""
        hits = []
        for j in self.grid.at(x, y):
            k = self.tops[j]
            a, b, c = self.flat[k]
            d = _side(a, b, c)
            u, v = _side(a, (x, y), c) / d, _side(a, b, (x, y)) / d
            if u >= -1e-6 and v >= -1e-6 and u + v <= 1.0 + 1e-6:
                za, zb, zc = (z[i] for i in self.tris[k])
                hits.append(za + (zb - za) * u + (zc - za) * v)
        if not hits:
            return None
        return max(hits) if near is None else min(hits, key=lambda h: (abs(h - near), -h))

    def under(self, tri, heights, z):
        """(least, most) of the ground's height above a counter-clockwise triangle, over where
        they overlap, or None. Exact: both are flat between the corners of the overlap."""
        least, most = math.inf, -math.inf
        for j in self.grid.within(*_box(tri)):
            k = self.tops[j]
            a, b, c = self.flat[k]
            za = [z[i] for i in self.tris[k]]
            if _side(a, b, c) < 0:
                b, c, za = c, b, [za[0], za[2], za[1]]
            shared = _clip([a, b, c], tri)
            if len(shared) < 3 or _area(shared) < 1e-9:
                continue
            for x, y in shared:
                d = _height((a, b, c), za, x, y) - _height(tri, heights, x, y)
                if d > OVERHANG:
                    continue
                least, most = min(least, d), max(most, d)
        return None if most == -math.inf else (least, most)

    def write(self, z, pads=()):
        """Put the vertices at the heights `z`, and mark the places `pads` as level ground."""
        obj = self.obj
        if obj.data.users > 1:
            obj.data = obj.data.copy()
        me = obj.data
        inv = self.inverse
        shift = [tuple(inv[k][2] * (z[i] - self.z[i]) for k in range(3)) for i in range(len(self.co))]
        _add(me.vertices, shift)
        for key in me.shape_keys.key_blocks if me.shape_keys else ():
            _add(key.data, shift)
        attr = me.attributes.get(MOVED) or me.attributes.new(MOVED, 'FLOAT_VECTOR', 'POINT')
        attr.data.foreach_set("vector", [m[k] + s[k] for m, s in zip(self.moved, shift) for k in range(3)])
        if pads:
            pad = me.attributes.get(PAD) or me.attributes.new(PAD, 'BOOLEAN', 'POINT')
            pad.data.foreach_set("value", [on or self.group[i] in pads for i, on in enumerate(self.padded)])
        me.update()


def _add(points, shift):
    flat = [0.0] * (len(points) * 3)
    points.foreach_get("co", flat)
    points.foreach_set("co", [v + shift[i // 3][i % 3] for i, v in enumerate(flat)])


@_in_object_mode
def restore(ground):
    """Take back every height `conform` and `road` gave a ground. Edits made by hand since stay,
    and so do a road's weights and its ribbon (an object of its own)."""
    me = ground.data
    if me.attributes.get(PAD):
        me.attributes.remove(me.attributes.get(PAD))
    attr = me.attributes.get(MOVED)
    if attr is None:
        return {"restored": 0}
    moved = _vectors(attr.data, "vector")
    back = [(-x, -y, -z) for x, y, z in moved]
    _add(me.vertices, back)
    for key in me.shape_keys.key_blocks if me.shape_keys else ():
        _add(key.data, back)
    me.attributes.remove(me.attributes.get(MOVED))
    me.update()
    return {"restored": sum(1 for m in moved if any(m))}


def _level(g, region, margin, falloff, target, amount=1.0, mode="both", hold=False):
    """New heights: every face that touches the region grown by `margin` goes to the target
    whole, so no face under it is left on a slope; from the edge of that flat part the ground
    eases back over `falloff` metres. Returns (heights, places of the flat part, its farthest
    past the margin).

    A vertex is never taken farther from where it was before any of this than one run would
    take it, so running again changes nothing. A pad stays, unless the flat part of a
    conform takes it; `hold` (a road) leaves every pad."""
    faces = [k for k, top in enumerate(g.top) if top and region.touches(list(g.flat[k]), margin)]
    flat = {g.group[i] for k in faces for i in g.tris[k]}
    # The ease starts where the level part ends, which is past the margin by up to a face:
    # measured from the footprint it would be squeezed into a steeper ramp.
    level = _Region([list(g.flat[k]) for k in faces], max(falloff, margin)) if faces else None
    new, past_most = {}, 0.0
    for v in g.movable:
        if v in g.pads and (hold or v not in flat):
            continue
        x, y = g.world[v][:2]
        if v in flat:
            w = 1.0
        else:
            u = level.nearest(x, y)[0] / falloff if level and falloff > 0 else 1.0
            if u >= 1.0:
                continue
            w = 1.0 - u * u * (3.0 - 2.0 * u)
        d, piece, t = region.nearest(x, y, everywhere=True)
        if v in flat:
            past_most = max(past_most, d - margin)
        to = target(x, y, piece, t)
        now, was = g.z[v] - to, g.rest[v] - to
        limit = abs(was) * (1.0 - w * amount)
        if abs(now) <= limit + EPS:
            continue
        h = to + (limit if now > 0 else -limit)
        if not ((mode == "raise" and h < g.z[v]) or (mode == "lower" and h > g.z[v])):
            new[v] = h
    return [new.get(p, z) for p, z in zip(g.group, g.z)], flat, past_most


def _changes(g, z):
    changed = [i for i in range(len(z)) if abs(z[i] - g.z[i]) > 0.0]
    return {
        "moved": len(changed),
        "max_raise": round(max([z[i] - g.z[i] for i in changed] + [0.0]), 4),
        "max_cut": round(max([g.z[i] - z[i] for i in changed] + [0.0]), 4),
        "moved_again": sum(1 for i in changed if any(g.moved[i])),
    }


# ---- conform ----

def _meshes(roots):
    out, todo = {}, list(roots)
    while todo:
        o = todo.pop()
        if o.type == 'MESH':
            out[o.name] = o
        todo.extend(o.children)
    return [out[k] for k in sorted(out)]


def _outline(objects, z):
    """The convex hull of where the objects' faces cross the height `z`."""
    graph = bpy.context.evaluated_depsgraph_get()
    points, low, high = [], math.inf, -math.inf
    for o in objects:
        seen = o.evaluated_get(graph)
        me = seen.to_mesh()
        me.calc_loop_triangles()
        m = _rows(seen.matrix_world)
        w = [_apply(m, p) for p in _vectors(me.vertices, "co")]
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
    out = _hull(points)
    if len(out) < 3:
        raise ValueError(f"no wall crosses the height {z:.2f} (the footprint's objects go from {low:.2f} to "
                         f"{high:.2f}): pass height=, the building's base, or the footprint as points")
    return out


def _footprint(g, footprint, height, slice_at):
    """(pieces, base height, outline or None)."""
    if footprint is None:
        me = g.obj.data
        picked = [p for p in me.polygons if p.select]
        if not picked or len(picked) == len(me.polygons):
            raise ValueError("no footprint: select some faces of the ground (not all of them), or name "
                             "the building's objects, or give points")
        verts = sorted({v for p in picked for v in p.vertices})
        me.calc_loop_triangles()
        ids = {p.index for p in picked}
        pieces = [[g.world[i][:2] for i in t.vertices] for t in me.loop_triangles if t.polygon_index in ids]
        pieces = [p for p in pieces if abs(_side(*p)) > 1e-10]
        base = height if height is not None else sum(g.z[i] for i in verts) / len(verts)
        return pieces, base, None
    items = footprint if isinstance(footprint, (list, tuple)) else [footprint]
    if items and isinstance(items[0], (list, tuple)):
        outline = [(float(p[0]), float(p[1])) for p in items]
        if len(outline) < 3:
            raise ValueError("a footprint given as points needs three of them")
        if height is None:
            raise ValueError("a footprint given as points needs height=, the building's base")
        return [outline], height, outline
    roots = [_object(o) for o in items]
    if g.obj in roots:
        raise ValueError(f"{g.obj.name} cannot be its own footprint")
    bpy.context.view_layer.update()
    base = height if height is not None else min(float(o.matrix_world.translation.z) for o in roots)
    outline = _outline(_meshes(roots), base + slice_at)
    return [outline], base, outline


def _places(pieces, step):
    """Points all over the pieces and along their edges."""
    seen = set()
    for p in pieces:
        x0, y0, x1, y1 = _box(p)
        nx, ny = max(1, math.ceil((x1 - x0) / step)), max(1, math.ceil((y1 - y0) / step))
        for i in range(nx + 1):
            for j in range(ny + 1):
                x, y = x0 + (x1 - x0) * i / nx, y0 + (y1 - y0) * j / ny
                if _inside(x, y, p):
                    seen.add((x, y))
        for (ax, ay), (bx, by) in zip(p, p[1:] + p[:1]):
            n = max(1, math.ceil(math.dist((ax, ay), (bx, by)) / step))
            seen.update((ax + (bx - ax) * k / n, ay + (by - ay) * k / n) for k in range(n))
    return sorted(seen)


def _slopes(g, z):
    """(steepest before, after) of the ground faces a move touched, in degrees, how many
    faces it crushed flat, and how many walls of the ground it changed."""
    before = after = 0.0
    crushed = walls = 0
    for t, top in zip(g.tris, g.top):
        if all(z[i] == g.z[i] for i in t):
            continue
        a, b = g.normal(t, g.z), g.normal(t, z)
        crushed += a[3] > 1e-8 and b[3] < 0.01 * a[3]
        walls += not top and abs(b[3] - a[3]) > 0.1 * a[3] + 1e-6
        if top:
            before = max(before, math.degrees(math.acos(min(1.0, abs(a[2])))))
            after = max(after, math.degrees(math.acos(min(1.0, abs(b[2])))))
    return round(before, 1), round(after, 1), crushed, walls


def _warnings(g, crushed, walls):
    out = []
    if walls:
        out.append(f"{walls} sideways faces of the ground changed height: a retaining wall or a step is within "
                   "the margin and the falloff; lower them if it should stay")
    if crushed:
        out.append(f"{crushed} faces were crushed to nothing (a step or a wall in the ground mesh)")
    if g.obj.data.has_custom_normals:
        out.append("the custom normals were kept: they no longer fit the moved surface")
    if g.obj.data.users > 1:
        out.append("the mesh was shared: this object got its own copy")
    return out


@_in_object_mode
def conform(ground, footprint=None, height=None, offset=0.0, margin=0.5, falloff=2.0, mode="both",
            slice_at=0.1, dry_run=False):
    """Level the ground under a building.

    `footprint`: the building's objects (an object, a name, or a list; children count), its
    outline being the convex hull of where their faces cross `slice_at` above the base; or a
    list of (x, y) points, any simple polygon; or None, the ground's selected faces.
    `height`: the building's base (default: the lowest origin of the objects; the selection's
    mean height). The ground goes to `height + offset`.
    `margin`: metres around the outline that are level too. `falloff`: metres over which the
    ground eases back from the level part's edge. `mode`: "both", "raise" (a garden bed: nothing goes down) or "lower".

    Returns the report; `dry_run` changes nothing."""
    if mode not in ("both", "raise", "lower"):
        raise ValueError(f"mode is both, raise or lower, not {mode!r}")
    if margin < 0 or falloff < 0:
        raise ValueError("margin and falloff are metres, 0 or more")
    g = _Ground(ground)
    pieces, base, outline = _footprint(g, footprint, height, slice_at)
    to = base + offset
    region = _Region(pieces, margin + falloff)
    z, flat, past = _level(g, region, margin, falloff, lambda x, y, piece, t: to, mode=mode)
    over = sum(1 for p in flat & g.pads if abs(z[p] - g.z[p]) > EPS)

    gap, missed, places = 0.0, 0, _places(pieces, 0.25)
    for x, y in places:
        h = g.height(x, y, z, near=to)
        if h is None:
            missed += 1
            continue
        d = h - to
        gap = max(gap, abs(d) if mode == "both" else max(0.0, -d if mode == "raise" else d))
    before, after, crushed, walls = _slopes(g, z)
    report = {
        "op": "conform", "ground": g.obj.name, "dry_run": dry_run, "mode": mode,
        "height": round(to, 4),
        "outline": [[round(x, 3), round(y, 3)] for x, y in outline] if outline else None,
        **_changes(g, z),
        "gap": round(gap, 4),
        "uncovered": round(missed / max(1, len(places)), 4),
        "flat_past_margin": round(past, 3),
        "pads_moved": over,
        "slope_before_deg": before, "slope_deg": after,
        "crushed_faces": crushed, "walls_changed": walls,
        "warnings": _warnings(g, crushed, walls),
    }
    if missed:
        report["warnings"].append(f"{report['uncovered']:.0%} of the footprint has no ground under it")
    if over:
        report["warnings"].append(f"{over} vertices of an earlier pad went to this one's height: the two footprints "
                                  "are closer than the ground's edges allow")
    if past > max(margin, 0.5):
        report["warnings"].append(f"the level part reaches {past:.2f} m past the margin: the ground's edges are "
                                  f"{g.edge:.2f} m long, subdivide it around the building")
    if not dry_run:
        # Where "raise" or "lower" kept the ground off the height, it is not a pad.
        g.write(z, {p for p in flat if abs(z[p] - to) <= 2 * EPS})
    return report


# ---- road ----

def engine_to_blender(p, mirror_x=True):
    """A place in the engine (x, up, z) as Blender has it, for a model exported with glTF's
    Y up; `mirror_x` as the ground's manifest entry says."""
    return (-p[0] if mirror_x else p[0], -p[2], p[1])


def scene_path(scene, entity, mirror_x=True, within=None, key=None, step=0.5, smooth=False, closed=False):
    """A path of #338 as `road` takes it: `cargo xtask scene path`, which places and samples it
    as the engine does. `within` names the ground's entity when it does not stand at the
    origin. Returns {"line", "closed", "length"}, the line in Blender's coordinates."""
    cmd = ["cargo", "xtask", "scene", "path", scene, entity, "--step", str(step), "--json"]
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


def _stations(line, closed, width, step):
    """Places along the middle of a road: (x, y, z, s), the way to the right of each (longer
    on a corner, so the edges stay parallel), and the length."""
    pts = []
    for p in line:
        p = (float(p[0]), float(p[1]), float(p[2]))
        if not pts or math.dist(p[:2], pts[-1][:2]) > 1e-4:
            pts.append(p)
    if closed and len(pts) > 1 and math.dist(pts[0][:2], pts[-1][:2]) <= 1e-4:
        pts.pop()
    if len(pts) < (3 if closed else 2):
        raise ValueError("a road needs two places apart (three when closed)")
    ends = list(zip(pts, pts[1:] + pts[:1])) if closed else list(zip(pts, pts[1:]))
    out, s = [], 0.0
    for a, b in ends:
        length = math.dist(a[:2], b[:2])
        n = max(1, math.ceil(length / step - 1e-9))
        out += [(*(a[i] + (b[i] - a[i]) * k / n for i in range(3)), s + length * k / n) for k in range(n)]
        s += length
    if not closed:
        out.append((*pts[-1], s))

    def right(a, b):
        l = math.dist(a[:2], b[:2])
        return ((b[1] - a[1]) / l, -(b[0] - a[0]) / l)
    sides, n = [], len(out)
    for i in range(n):
        before = right(out[i - 1], out[i]) if closed or i else right(out[0], out[1])
        after = right(out[i], out[(i + 1) % n]) if closed or i + 1 < n else before
        q = 1.0 + before[0] * after[0] + before[1] * after[1]
        if q < 0.2:
            raise ValueError(f"the path turns back on itself at {out[i][3]:.1f} m")
        sides.append(((before[0] + after[0]) / q, (before[1] + after[1]) / q))
    for i in range(n if closed else n - 1):
        j = (i + 1) % n
        for d in (-width / 2, width / 2):
            a = (out[i][0] + sides[i][0] * d, out[i][1] + sides[i][1] * d)
            b = (out[j][0] + sides[j][0] * d, out[j][1] + sides[j][1] * d)
            if (b[0] - a[0]) * (out[j][0] - out[i][0]) + (b[1] - a[1]) * (out[j][1] - out[i][1]) <= 1e-9:
                raise ValueError(f"the path bends tighter than half the road's width at {out[i][3]:.1f} m: "
                                 "widen the bend or narrow the road")
    return out, sides, s


def _profile(stations, heights, over, closed, length):
    """Each height, averaged over `over` metres around it; an open road's ends stay."""
    out = []
    for i, p in enumerate(stations):
        half = over / 2 if closed else min(over / 2, p[3], length - p[3])
        near = [heights[j] for j, q in enumerate(stations)
                if (min(abs(q[3] - p[3]), length - abs(q[3] - p[3])) if closed else abs(q[3] - p[3])) <= half + 1e-6]
        out.append(sum(near) / len(near))
    return out


def _colors(me, name):
    a = me.color_attributes[name]
    flat = [0.0] * (len(a.data) * 4)
    a.data.foreach_get("color", flat)
    at = [l.vertex_index for l in me.loops] if a.domain == 'CORNER' else list(range(len(me.vertices)))
    return a, flat, at


def _weigh(obj, name, channel, weights, dry_run):
    """Raise a color attribute's channel to `weights` per vertex; what was painted higher
    stays. Returns how many vertices it raised."""
    me = obj.data
    if me.color_attributes.get(name) is None:
        if dry_run:
            return sum(1 for w in weights if w > EPS)
        active, render = me.color_attributes.active_color, me.color_attributes.render_color_index
        active = active.name if active else None
        render = me.color_attributes[render].name if render >= 0 and me.color_attributes else None
        if not me.color_attributes:
            # The exporter takes the active color as the model's: weights alone would
            # paint the ground black in the game.
            white = me.color_attributes.new("Color", 'FLOAT_COLOR', 'CORNER')
            white.data.foreach_set("color", [1.0] * (len(me.loops) * 4))
            active = render = white.name
        new = me.color_attributes.new(name, 'FLOAT_COLOR', 'CORNER')
        name = new.name                     # Blender renames it when something else has the name
        me.color_attributes[name].data.foreach_set("color", [0.0, 0.0, 0.0, 1.0] * len(me.loops))
        me.color_attributes.active_color = me.color_attributes[active]
        me.color_attributes.render_color_index = [a.name for a in me.color_attributes].index(render)
    attr, flat, at = _colors(me, name)
    # A byte color is stored as sRGB: near 1 one step of it is 0.009 of the weight. Less than
    # that is the same weight, so a second run raises nothing.
    close = 0.006 if attr.data_type == 'BYTE_COLOR' else 1e-4
    raised = set()
    for i, v in enumerate(at):
        if weights[v] > flat[i * 4 + channel] + close:
            raised.add(v)
            flat[i * 4 + channel] = weights[v]
    if not dry_run and raised:
        attr.data.foreach_set("color", flat)
        me.update()
    return len(raised)


def _digest(obj):
    """What a road object holds, so that hand work on it is not thrown away."""
    me = obj.data
    out = [[round(c, 4) for v in me.vertices for c in v.co], [list(p.vertices) for p in me.polygons],
           [[round(c, 4) for d in uv.data for c in d.uv] for uv in me.uv_layers],
           sorted(a.name for a in me.color_attributes), [g.name for g in obj.vertex_groups]]
    for a in sorted(me.color_attributes, key=lambda a: a.name):
        out.append([round(c, 3) for d in a.data for c in d.color])
    return hashlib.sha256(json.dumps(out).encode()).hexdigest()


def _ribbon(g, name, verts, faces, uvs, material):
    old = bpy.data.objects.get(name)
    me = bpy.data.meshes.new(name)
    if old:
        bpy.context.view_layer.update()
        m = _rows(old.matrix_world)
        inv = _linear_inverse(m)[1]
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
        g.obj.users_collection[0].objects.link(old)
    old["trino_road"] = _digest(old)


@_in_object_mode
def road(ground, line, width=4.0, closed=False, name="road", strip=(0.0, 1.0), repeat=None,
         heights="ground", level_over=None, flatten=1.0, margin=0.3, falloff=1.5, lift=0.02, across=4,
         step=0.5, layer="Layers", channel=0, border=0.8, strength=1.0, material=None, replace=False,
         dry_run=False):
    """A ribbon along `line` (Blender world places; `scene_path` reads the engine's), the
    ground levelled across it, and a layer's weight painted at its borders.

    `strip`: the band (v0, v1) of a trim sheet it wears, across the road; U runs along it,
    one repeat each `repeat` metres (default the width; a closed road's is adjusted to meet).
    `heights`: "ground" follows the ground, averaged over `level_over` metres (default the
    width); "path" takes the line's own. `flatten`: 0 leaves the ground, 1 levels it across
    the road and its `margin`, easing back over `falloff`.
    `layer`, `channel`: the color attribute and channel (0..2) raised to `strength` at the
    border and down to 0 `border` metres out; None paints nothing. Where the attribute is
    new, the active color stays what it was.

    The ribbon is `lift` over the ground and raised where the ground would show through it.
    It is generated: running again replaces it, and refuses when it was edited by hand."""
    if heights not in ("ground", "path"):
        raise ValueError(f"heights is ground or path, not {heights!r}")
    if not (width > 0 and step > 0 and across >= 1 and 0 <= flatten <= 1 and channel in (0, 1, 2)):
        raise ValueError("width and step are over 0, across 1 or more, flatten 0 to 1, channel 0 to 2")
    old = bpy.data.objects.get(name)
    if old is not None and ("trino_road" not in old or (old["trino_road"] != _digest(old) and not replace)):
        why = "is not a road this made" if "trino_road" not in old else "was edited by hand: pass replace=True to lose that"
        raise ValueError(f"{name} {why} (or pass another name=)")
    g = _Ground(ground)
    if g.obj.name == name:
        raise ValueError("the road needs a name of its own")
    stations, sides, length = _stations(line, closed, width, step)
    n, half = len(stations), width / 2
    if heights == "ground":
        under = [g.height(p[0], p[1], g.rest, near=p[2]) for p in stations]
        missing = [p for p, h in zip(stations, under) if h is None]
        if missing:
            raise ValueError(f"no ground under {len(missing)} of {n} places, the first at {missing[0][3]:.1f} m: "
                             "pass heights='path' to take the road's heights from the line")
        profile = _profile(stations, under, width if level_over is None else level_over, closed, length)
    else:
        profile = [p[2] for p in stations]

    spans = n if closed else n - 1
    middle = [[stations[i][:2], stations[(i + 1) % n][:2]] for i in range(spans)]

    def target(x, y, piece, t):
        return profile[piece] + (profile[(piece + 1) % n] - profile[piece]) * t
    z = g.z
    if flatten:
        z = _level(g, _Region(middle, half + margin + falloff), half + margin, falloff, target,
                   amount=flatten, hold=True)[0]

    # The ribbon.
    offsets = [-half + width * k / across for k in range(across + 1)]
    verts, off = [], 0
    for i, p in enumerate(stations):
        for d in offsets:
            x, y = p[0] + sides[i][0] * d, p[1] + sides[i][1] * d
            h = g.height(x, y, z, near=profile[i])
            off += h is None
            verts.append([x, y, (profile[i] if h is None else h) + lift])
    times = length / (repeat or width)
    if closed:
        times = max(1, round(times))
    faces, uvs = [], []
    for i in range(spans):
        j = (i + 1) % n
        s0, s1 = stations[i][3], length if closed and j == 0 else stations[j][3]
        for k in range(across):
            corners = [(i, k, s0), (i, k + 1, s0), (j, k + 1, s1), (j, k, s1)]
            for tri in ((0, 1, 2), (0, 2, 3)):
                faces.append([corners[c][0] * (across + 1) + corners[c][1] for c in tri])
                uvs += [(corners[c][2] / length * times, strip[0] + (strip[1] - strip[0]) * corners[c][1] / across)
                        for c in tri]

    def over(face):
        return g.under([tuple(verts[v][:2]) for v in face], [verts[v][2] for v in face], z)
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
        h = [g.height(p[0] + sides[i][0] * d, p[1] + sides[i][1] * d, z, near=profile[i]) for d in offsets]
        mid = g.height(p[0], p[1], z, near=profile[i])
        cross = max([cross] + [abs(v - mid) for v in h if v is not None and mid is not None])

    weighted = 0
    if layer is not None:
        edge = _Region(middle, half + border)
        weights = [0.0] * len(g.co)
        for v in {i for k in g.tops for i in g.tris[k]}:
            d = edge.nearest(*g.world[v][:2])[0]
            u = (d - half) / border if border > 0 else (0.0 if d <= half else 1.0)
            if u < 1.0:
                u = max(0.0, u)
                weights[v] = strength * (1.0 - u * u * (3.0 - 2.0 * u))

    along = max((abs(profile[(i + 1) % n] - profile[i]) /
                 max(1e-9, math.dist(stations[i][:2], stations[(i + 1) % n][:2])) for i in range(spans)), default=0.0)
    before, after, crushed, walls = _slopes(g, z)
    report = {
        "op": "road", "ground": g.obj.name, "object": name, "dry_run": dry_run,
        "length": round(length, 3), "places": n, "triangles": len(faces), "width": width,
        "repeat": round(length / times, 4),
        "grade_deg": round(math.degrees(math.atan(along)), 1),
        **_changes(g, z),
        "cross_fall": round(cross, 4),
        "clearance": round(-max(f[1] for f in found), 4) if found else None,
        "float": round(-min(f[0] for f in found), 4) if found else None,
        "raised_to_clear": round(max(raised), 4),
        "off_ground": round(off / len(verts), 4),
        "slope_before_deg": before, "slope_deg": after,
        "crushed_faces": crushed, "walls_changed": walls,
        "warnings": _warnings(g, crushed, walls),
    }
    if off:
        report["warnings"].append(f"{report['off_ground']:.0%} of the ribbon has no ground under it")
    if layer is not None and g.edge > max(border, 0.01):
        report["warnings"].append(f"the ground's edges are {g.edge:.2f} m long and the border {border:.2f} m: "
                                  "the weight will not follow it, subdivide along the road")
    if not dry_run:
        g.write(z)
        _ribbon(g, name, verts, faces, uvs, material)
    if layer is not None:
        report["weighted"] = _weigh(g.obj, layer, channel, weights, dry_run)
    return report
