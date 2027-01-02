# The engine's original plants (issue #374, ADR 0130): a grass tuft, a fern, a
# patch of ivy and a bush, made by this script alone (CC0-1.0).
#
#   blender --background --factory-startup --python tools/blender/foliage_models.py
#   ... -- --render <dir>     # and one picture of the four
#
# Then the acceptance gate, per plant:
#   cargo xtask model inspect assets/shared/models/foliage/grass.glb
#
# The N64 draws thousands of these: flat colors per vertex, no texture, open
# leaves of a few triangles (draw them double-sided). Each has its root at the
# origin (the wind bends by the height above it) and normals that lean up, so
# both sides of a blade are lit alike. Ivy grows flat: its up axis is out of
# the wall it is scattered on (`align: 1`).
import bpy, math, os, sys

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(REPO, "assets", "shared", "models", "foliage")


class Dice:
    """A fixed sequence: the same plants on every run."""

    def __init__(self, seed):
        self.s = seed

    def __call__(self, lo=0.0, hi=1.0):
        self.s = (self.s * 1103515245 + 12345) % (1 << 31)
        return lo + (hi - lo) * ((self.s >> 8) % 65536) / 65536.0


def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def unit(v):
    l = math.sqrt(sum(x * x for x in v)) or 1.0
    return tuple(x / l for x in v)


def add(a, b, k=1.0):
    return tuple(x + y * k for x, y in zip(a, b))


class Plant:
    """Vertices with their linear color and normal (Blender's Z up)."""

    def __init__(self):
        self.verts, self.colors, self.normals, self.faces = [], [], [], []

    def vert(self, p, color, normal):
        self.verts.append(p)
        self.colors.append(color)
        self.normals.append(unit(normal))
        return len(self.verts) - 1

    def tri(self, a, b, c):
        self.faces.append((a, b, c))

    def object(self, name):
        me = bpy.data.meshes.new(name)
        me.from_pydata(self.verts, [], self.faces)
        col = me.color_attributes.new("Col", "FLOAT_COLOR", "POINT")
        for i, c in enumerate(self.colors):
            col.data[i].color = (*c, 1.0)
        me.color_attributes.active_color = me.color_attributes["Col"]
        for p in me.polygons:
            p.use_smooth = True
        me.normals_split_custom_set_from_vertices(self.normals)
        mat = bpy.data.materials.new(name)
        mat.use_nodes = True
        ob = bpy.data.objects.new(name, me)
        me.materials.append(mat)
        bpy.context.scene.collection.objects.link(ob)
        return ob


def grass():
    """Eight blades, three triangles each (24)."""
    p, dice = Plant(), Dice(7)
    low, high = (0.035, 0.11, 0.012), (0.23, 0.46, 0.06)
    for k in range(8):
        a = k * math.tau / 8 + dice(-0.3, 0.3)
        out = (math.cos(a), math.sin(a), 0.0)
        side = (-out[1], out[0], 0.0)
        root = add((0.0, 0.0, 0.0), out, dice(0.02, 0.11))
        h, lean, half = dice(0.22, 0.42), dice(0.03, 0.16), dice(0.018, 0.028)
        mid = add(add(root, out, lean * 0.35), (0, 0, 1), h * 0.62)
        tip = add(add(root, out, lean), (0, 0, 1), h)
        n = add((0.0, 0.0, 1.0), out, 0.35)
        c_mid = mix(low, high, 0.6)
        a0 = p.vert(add(root, side, half), low, n)
        a1 = p.vert(add(root, side, -half), low, n)
        b0 = p.vert(add(mid, side, half * 0.65), c_mid, n)
        b1 = p.vert(add(mid, side, -half * 0.65), c_mid, n)
        t = p.vert(tip, high, n)
        p.tri(a0, a1, b0)
        p.tri(a1, b1, b0)
        p.tri(b0, b1, t)
    return p


def fern():
    """Six arched fronds of five leaflet pairs (60)."""
    p, dice = Plant(), Dice(23)
    stem, leaf = (0.03, 0.09, 0.015), (0.10, 0.34, 0.05)
    for k in range(6):
        a = k * math.tau / 6 + dice(-0.25, 0.25)
        out = (math.cos(a), math.sin(a), 0.0)
        side = (-out[1], out[0], 0.0)
        reach, h = dice(0.38, 0.55), dice(0.28, 0.44)

        def spine(t):
            # Up and out, the tip hanging.
            return add(add((0.0, 0.0, 0.0), out, reach * t), (0, 0, 1), h * math.sin(t * 2.3) + 0.01)

        for i in range(5):
            t0, t1 = i / 5.0, (i + 1) / 5.0
            s0, s1 = spine(t0), spine(t1)
            wide = 0.11 * (1.0 - t0 * 0.75)
            for sgn in (1.0, -1.0):
                tip = add(add(spine(t0 + 0.17), side, wide * sgn), (0, 0, -1), wide * 0.25)
                n = add(add((0.0, 0.0, 1.0), out, 0.25), side, 0.2 * sgn)
                q0 = p.vert(s0, mix(stem, leaf, t0), n)
                q1 = p.vert(s1, mix(stem, leaf, t1), n)
                q2 = p.vert(tip, leaf, n)
                if sgn > 0:
                    p.tri(q0, q2, q1)
                else:
                    p.tri(q0, q1, q2)
    return p


def ivy():
    """Nine folded leaves lying on their surface, four triangles each (36)."""
    p, dice = Plant(), Dice(41)
    for k in range(9):
        a = dice(0.0, math.tau)
        r = 0.03 + 0.18 * math.sqrt(k / 9.0)
        at = k * 2.4
        c = (r * math.cos(at), r * math.sin(at), 0.012 + 0.006 * k)
        u = (math.cos(a), math.sin(a), 0.0)
        v = (-u[1], u[0], 0.0)
        size = dice(0.085, 0.125)
        shade = dice()
        base = mix((0.02, 0.08, 0.018), (0.07, 0.22, 0.04), shade)
        lit = mix(base, (0.16, 0.38, 0.08), 0.5)
        n = (dice(-0.3, 0.3), dice(-0.3, 0.3), 1.0)
        mid = p.vert(add(c, (0, 0, 1), size * 0.18), lit, n)
        ring = [
            p.vert(add(c, u, size), lit, n),
            p.vert(add(add(c, v, size * 0.7), u, -size * 0.15), base, n),
            p.vert(add(c, u, -size * 0.6), base, n),
            p.vert(add(add(c, v, -size * 0.7), u, -size * 0.15), base, n),
        ]
        for i in range(4):
            p.tri(mid, ring[i], ring[(i + 1) % 4])
    return p


def bush():
    """A dark core (20) under twenty-six leaf cards (52)."""
    p, dice = Plant(), Dice(59)
    center, radius = (0.0, 0.0, 0.34), 0.34
    g = (1.0 + math.sqrt(5.0)) / 2.0
    ico = [(-1, g, 0), (1, g, 0), (-1, -g, 0), (1, -g, 0), (0, -1, g), (0, 1, g),
           (0, -1, -g), (0, 1, -g), (g, 0, -1), (g, 0, 1), (-g, 0, -1), (-g, 0, 1)]
    faces = [(0, 11, 5), (0, 5, 1), (0, 1, 7), (0, 7, 10), (0, 10, 11), (1, 5, 9), (5, 11, 4),
             (11, 10, 2), (10, 7, 6), (7, 1, 8), (3, 9, 4), (3, 4, 2), (3, 2, 6), (3, 6, 8),
             (3, 8, 9), (4, 9, 5), (2, 4, 11), (6, 2, 10), (8, 6, 7), (9, 8, 1)]
    dark, mid, light = (0.015, 0.055, 0.012), (0.045, 0.16, 0.03), (0.14, 0.36, 0.07)
    core = [p.vert(add(center, unit(v), radius * 0.82), mix(dark, mid, max(0.0, unit(v)[2])), unit(v))
            for v in ico]
    for a, b, c in faces:
        p.tri(core[a], core[b], core[c])
    for k in range(26):
        # Spread over the sphere, fewer underneath.
        z = 1.0 - 1.55 * (k + 0.5) / 26.0
        a = k * 2.39996
        flat = math.sqrt(max(0.0, 1.0 - z * z))
        d = (flat * math.cos(a), flat * math.sin(a), z)
        c = add(center, d, radius * dice(0.88, 0.98))
        side = unit((-d[1], d[0], 0.0))
        up = unit((d[1] * side[2] - d[2] * side[1], d[2] * side[0] - d[0] * side[2],
                   d[0] * side[1] - d[1] * side[0]))
        size = dice(0.15, 0.2)
        t = max(0.0, min(1.0, (z + 0.4) / 1.4))
        col = mix(mid, light, t * dice(0.6, 1.0))
        n = add(d, (0, 0, 1), 0.5)
        v0 = p.vert(add(c, up, size), col, n)
        v1 = p.vert(add(c, side, size * 0.65), mix(col, dark, 0.3), n)
        v2 = p.vert(add(add(c, up, -size * 0.7), d, size * 0.25), mix(col, dark, 0.3), n)
        v3 = p.vert(add(c, side, -size * 0.65), mix(col, dark, 0.3), n)
        p.tri(v0, v1, v2)
        p.tri(v0, v2, v3)
    return p


PLANTS = {"grass": (grass, 24), "fern": (fern, 60), "ivy": (ivy, 36), "bush": (bush, 72)}


def picture(objects, path):
    for i, ob in enumerate(objects):
        ob.location.x = i * 0.95
    scene = bpy.context.scene
    cam = bpy.data.cameras.new("cam")
    cam.type, cam.ortho_scale = "ORTHO", 4.0
    co = bpy.data.objects.new("cam", cam)
    scene.collection.objects.link(co)
    tilt = math.radians(62)
    co.rotation_euler = (tilt, 0.0, 0.0)
    co.location = (1.42, -5.0 * math.sin(tilt), 0.25 + 5.0 * math.cos(tilt))
    scene.camera = co
    scene.world = bpy.data.worlds.new("sky")
    scene.display.shading.background_type = "VIEWPORT"
    scene.display.shading.background_color = (0.45, 0.55, 0.65)
    scene.render.engine = "BLENDER_WORKBENCH"
    scene.display.shading.light = "FLAT"
    scene.view_settings.view_transform = "Standard"
    scene.display.shading.color_type = "VERTEX"
    scene.render.resolution_x, scene.render.resolution_y = 1200, 420
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ns = {"REPO": REPO}
    exec(open(os.path.join(REPO, "tools", "blender", "trino_export.py"), encoding="utf-8").read(), ns)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    objects = []
    for name, (make, budget) in PLANTS.items():
        plant = make()
        tris = len(plant.faces)
        if tris > budget:
            raise SystemExit(f"{name}: {tris} triangles, over its {budget}")
        ob = plant.object(name)
        objects.append(ob)
        ns["export_glb"]([ob.name], os.path.join(OUT, name + ".glb"), animations=False)
        print(f"FOLIAGE {name}: {tris} triangles, {len(plant.verts)} vertices")
    if "--render" in argv:
        out = os.path.abspath(argv[argv.index("--render") + 1])
        picture(objects, os.path.join(out, "plants.png"))


main()
