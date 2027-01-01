# A one-room house on a slope, the worked example of `environment-art` (stages 2, 5, 6 and 8).
#   blender -b --factory-startup --python-exit-code 1 -P cottage.py -- <engine repo> <project dir> [front.png [side.png]]
# It writes assets/shared/models/cottage{,_room,_lite}.glb and the pictures in <project dir>/target/art/.
import math, os, sys
import bpy
import numpy as np

ARGS = sys.argv[sys.argv.index("--") + 1:]
REPO, OUT = (os.path.abspath(a) for a in ARGS[:2])
ns = {"REPO": REPO, "SCRATCH": f"{OUT}/target/art"}
os.makedirs(ns["SCRATCH"], exist_ok=True)
for f in ("ref_tools.py", "qa_render.py", "trino_export.py"):
    exec(open(f"{REPO}/tools/blender/{f}", encoding="utf-8").read(), ns)
bpy.ops.wm.read_factory_settings(use_empty=True)

# The plan, in metres (Blender: Z up, the front looks at -Y; z = 0 is the floor inside).
W, D, EAVE, RIDGE, DEEP, THICK = 5.4, 4.2, 2.5, 4.6, 3.0, 0.35  # DEEP: the foundation under the floor
DOOR, WINDOW = (-1.7, -0.75, 0.0, 1.95), (0.7, 1.45, 0.95, 1.75)  # x0, x1, z0, z1, off the axis on purpose
FOOT = 0.95                                                      # stone up to here, plaster above
SPAN = {"stone": 1.0, "plaster": 2.0, "tiles": 1.0, "timber": 1.0}  # metres one repeat of the texture covers
# Each surface's color, linear: it goes in the vertices, where every target and every tool draws it.
TINT = {"tiles": (0.55, 0.14, 0.065), "plaster": (0.91, 0.76, 0.55), "timber": (0.30, 0.18, 0.11)}
HX, HY, TOP = W / 2, D / 2, RIDGE + 0.12


def age(p):
    """Crooked at the foot, straighter above, a ridge that sags. The same point always moves the
    same way, so parts that touched still touch."""
    x, y, z = p
    foot = max(0.0, 1.0 - max(z, 0.0) / RIDGE) ** 2
    lean = 0.05 * foot * math.sin(1.7 * x + 2.3 * y)
    sag = 0.07 * max(0.0, z - EAVE) / (RIDGE - EAVE) * math.cos(math.pi * x / (W + 0.8))
    return (x * (1 + 0.02 * foot) + lean, y * (1 + 0.02 * foot) + 0.6 * lean, z - sag)


def dirt(p, mat):
    """Vertex color (multiplies the texture): the surface's own, dark at the ground and under the eaves."""
    z = p[2]
    k = 0.45 + 0.55 * min(1.0, max(0.0, z / FOOT))
    if mat == "plaster" and z > EAVE - 0.01:
        k *= 0.7
    r, g, b = TINT.get(mat, (1.0, 1.0, 1.0))
    return (k * r, k * 0.97 * g, k * 0.92 * b, 1.0)


class Part:
    def __init__(self, name):
        self.name, self.v, self.f, self.uv, self.col, self.of, self.mats = name, [], [], [], [], [], []

    def face(self, pts, mat, along=None):
        """A flat face, counter-clockwise seen from outside. UVs are metres / SPAN, so every face has one density."""
        P = [np.array(p, float) for p in pts]
        n = np.cross(P[1] - P[0], P[2] - P[0])
        n /= np.linalg.norm(n)
        u = np.array(along, float) if along else (np.array([-n[1], n[0], 0.0]) if abs(n[2]) < 0.95 else np.array([1.0, 0.0, 0.0]))
        u /= np.linalg.norm(u)
        v = np.cross(n, u)
        if mat not in self.mats:
            self.mats.append(mat)
        i = len(self.v)
        self.v += [age(p) for p in P]
        self.f.append(tuple(range(i, i + len(P))))
        self.of.append(self.mats.index(mat))
        self.uv += [((p @ u) / SPAN[mat], (p @ v) / SPAN[mat]) for p in P]
        self.col += [dirt(p, mat) for p in P]

    def wall(self, axis, at, side, a0, a1, z0, z1, mat, holes=(), step=1.4):
        """A wall in the plane `axis` = `at`, seen from `side` (+1/-1). It is cut at the holes and every
        `step` metres at most: `age` and `dirt` only act on vertices."""
        def cuts(lo, hi, own):
            keep = {lo, hi, *(h for h in own if lo < h < hi)}
            even = np.linspace(lo, hi, max(1, math.ceil((hi - lo) / step)) + 1).round(3).tolist()
            return sorted(keep | {e for e in even if min(abs(e - k) for k in keep) > 0.25})  # no slivers
        xs, zs = cuts(a0, a1, [h for q in holes for h in q[:2]]), cuts(z0, z1, [h for q in holes for h in q[2:]])
        for xa, xb in zip(xs, xs[1:]):
            for za, zb in zip(zs, zs[1:]):
                if any(q[0] < (xa + xb) / 2 < q[1] and q[2] < (za + zb) / 2 < q[3] for q in holes):
                    continue
                c = [(x, at, z) if axis == "y" else (at, x, z) for x, z in ((xa, za), (xb, za), (xb, zb), (xa, zb))]
                self.face(c if (side < 0) == (axis == "y") else c[::-1], mat)

    def beam(self, lo, hi, mat, step=1.4):
        """A bar, without the face that touches the wall behind it (+Y). Cut along its length like the
        wall, so it bends with it."""
        k = 0 if hi[0] - lo[0] > hi[2] - lo[2] else 2  # it runs along X or Z
        along, mid = ((1, 0, 0) if k == 0 else (0, 0, 1)), np.add(lo, hi) / 2
        cuts = np.linspace(lo[k], hi[k], max(1, math.ceil((hi[k] - lo[k]) / step)) + 1).tolist()

        def p(t, w, y):
            return (t, y, w) if k == 0 else (w, y, t)
        l, h, near, far = lo[2 - k], hi[2 - k], lo[1], hi[1]
        quads = [((p(t, l, near), p(t, h, near), p(t, h, far), p(t, l, far)), (0, 1, 0)) for t in (cuts[0], cuts[-1])]
        for a, b in zip(cuts, cuts[1:]):
            quads += [((p(a, u, v), p(b, u, v), p(b, w, x), p(a, w, x)), along)
                      for u, v, w, x in ((l, near, h, near), (l, far, l, near), (h, near, h, far))]
        for q, u in quads:
            out = np.cross(np.subtract(q[1], q[0]), np.subtract(q[2], q[0])) @ (np.mean(q, axis=0) - mid)
            self.face(q if out > 0 else q[::-1], mat, u)

    def object(self):
        me = bpy.data.meshes.new(self.name)
        me.from_pydata(self.v, [], self.f)
        for name in self.mats:  # the material's NAME picks the texture in the manifest; its color stays white
            mat = bpy.data.materials.get(name) or bpy.data.materials.new(name)
            next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED").inputs["Base Color"].default_value = (1, 1, 1, 1)
            me.materials.append(mat)
        me.polygons.foreach_set("material_index", self.of)
        me.uv_layers.new(name="UVMap").data.foreach_set("uv", [c for p in self.uv for c in p])
        me.color_attributes.new("Col", "FLOAT_COLOR", "CORNER").data.foreach_set("color", [c for p in self.col for c in p])
        ob = bpy.data.objects.new(self.name, me)
        bpy.context.collection.objects.link(ob)
        return ob


def shell(name, lite=False):
    p = Part(name)
    # The light one is flat, and still cut so that no edge runs 3 m away from the camera: a textured
    # draw with a longer one leaves the N64's RSP.
    step, holes = (2.8, (DOOR,)) if lite else (1.4, (DOOR, WINDOW))
    for z0, z1, mat in ((-DEEP, 0.0, "stone"), (0.0, FOOT, "stone"), (FOOT, EAVE, "plaster")):
        p.wall("y", -HY, -1, -HX, HX, z0, z1, mat, holes, step)
        p.wall("y", HY, +1, -HX, HX, z0, z1, mat, (), step)
        p.wall("x", HX, +1, -HY, HY, z0, z1, mat, (), step)
        p.wall("x", -HX, -1, -HY, HY, z0, z1, mat, (), step)
    for s in (-1, 1):  # gables
        for a, b in (((-1, 0), (0, 1)) if lite else ((-1, 1),)):
            p.face([(s * HX, s * a * HY, EAVE), (s * HX, s * b * HY, EAVE), (s * HX, 0, RIDGE)], "plaster")
    over, tile = 0.4, 0.12  # the roof stands past the wall and has a thickness: its edge is what the eye reads
    low = EAVE - over * (RIDGE - EAVE) / HY
    xs = [round(float(x), 3) for x in np.linspace(-HX - 0.3, HX + 0.3, 4 if lite else 7)]
    for s in (-1, 1):
        def at(x, t, up):
            return (x, s * (HY + over) * (1 - t), low + (RIDGE - low) * t + up)
        for xa, xb in zip(xs, xs[1:]):
            a, b = (xa, xb) if s < 0 else (xb, xa)
            p.face([at(a, 0, 0), at(b, 0, 0), at(b, 0, tile), at(a, 0, tile)], "tiles")
            for t, u in (((0, 0.5), (0.5, 1)) if lite else ((0, 1),)):
                p.face([at(a, t, tile), at(b, t, tile), at(b, u, tile), at(a, u, tile)], "tiles")
                p.face([at(b, t, 0), at(a, t, 0), at(a, u, 0), at(b, u, 0)], "timber")  # or the edge floats from below
        for x in (xs[0], xs[-1]):
            g = [at(x, 0, 0), at(x, 1, 0), at(x, 1, tile), at(x, 0, tile)]
            p.face(g if (x > 0) == (s < 0) else g[::-1], "timber", along=np.subtract(g[1], g[0]).tolist())
    for x0, x1, z0, z1 in holes:  # an opening shows the wall's thickness
        y0, y1 = -HY, -HY + THICK
        p.face([(x0, y0, z0), (x0, y1, z0), (x0, y1, z1), (x0, y0, z1)], "timber", along=(0, 0, 1))
        p.face([(x1, y1, z0), (x1, y0, z0), (x1, y0, z1), (x1, y1, z1)], "timber", along=(0, 0, 1))
        p.face([(x0, y0, z1), (x0, y1, z1), (x1, y1, z1), (x1, y0, z1)], "timber")
        p.face([(x0, y1, z0), (x0, y0, z0), (x1, y0, z0), (x1, y1, z0)], "timber")
    if lite:
        return p.object()
    for x in (-HX, -0.55, HX - 0.16):  # posts stand proud of the plaster and carry the eaves beam
        p.beam((x, -HY - 0.06, FOOT), (x + 0.16, -HY, 2.28), "timber")
    p.beam((-HX - 0.05, -HY - 0.08, 2.28), (HX + 0.05, -HY, 2.46), "timber")
    return p.object()


def room(name):
    """The inside is its own model: another light, another cell, and nothing of it costs when it is hidden."""
    p, ix, iy, top = Part(name), HX - THICK, HY - THICK, EAVE - 0.1
    p.wall("y", -iy, +1, -ix, ix, 0.0, top, "plaster", (DOOR, WINDOW))
    p.wall("y", iy, -1, -ix, ix, 0.0, top, "plaster")
    p.wall("x", ix, -1, -iy, iy, 0.0, top, "plaster")
    p.wall("x", -ix, +1, -iy, iy, 0.0, top, "plaster")
    fx, fy = ix + 0.04, iy + 0.04  # into the walls: they bend between other cuts, and light came through the joint
    for x0, x1, y0, y1 in ((a, a + fx, b, b + fy) for a in (-fx, 0) for b in (-fy, 0)):  # quarters, for the N64
        p.face([(x0, y0, 0), (x1, y0, 0), (x1, y1, 0), (x0, y1, 0)], "stone")
        p.face([(x0, y1, top - 0.02), (x1, y1, top - 0.02), (x1, y0, top - 0.02), (x0, y0, top - 0.02)], "timber")
    return p.object()


parts = [shell("cottage"), room("cottage_room"), shell("cottage_lite", lite=True)]
for o in parts:
    ns["export_glb"]([o.name], f"{OUT}/assets/shared/models/{o.name}.glb", animations=False)
    o.hide_render = True
ART, LOOK = f"{OUT}/target/art", ((0, 0, 2.3), 8.0)
tiles = []
for drawing, yaw in zip(ARGS[2:4], (0, 90)):  # stage 2: each drawing at true size, then the house from the same place
    # TOP: the drawing's highest pixel over its lowest, in metres. With a chimney it is the chimney's.
    plane = ns["elevation"](drawing, height_m=TOP, yaw=float(yaw), name=f"drawing{yaw}")["plane"]
    tiles.append(ns["shot"](f"{ART}/_tile.png", yaw, 0, *LOOK, res=520))
    plane.hide_render, parts[0].hide_render = True, False
    ns["orient_mode"](True, "cottage")
    tiles.append(ns["shot"](f"{ART}/_tile.png", yaw, 0, *LOOK, res=520))
    ns["orient_mode"](False, "cottage")
    parts[0].hide_render = True
if tiles:
    ns["sheet"](f"{ART}/drawing.png", tiles, 2)
parts[0].hide_render = False
ns["orient_mode"](True, "cottage")
ns["turntable"]("orient.png", (0, 0, 0.8), 9.5)
ns["orient_mode"](False, "cottage")
ns["view_mode"]("silhouette", parts[0])
ns["turntable"]("silhouette.png", (0, 0, 2.3), 8.0)
ns["view_mode"](None)
