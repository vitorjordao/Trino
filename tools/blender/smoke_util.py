# Shared by the smoke scripts (`cargo xtask blender smoke`), executed into their globals:
#   exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py")).read())
import bpy, bmesh, hashlib, json, math, os, sys, traceback
import numpy as np
from mathutils import Matrix, Vector

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))


def load_tools(out_dir, *files):
    ns = {"__name__": "trino_tools", "SCRATCH": out_dir, "REPO": REPO_ROOT}
    for f in files:
        exec(open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8").read(), ns)
    return ns


def clear_scene():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for col in (bpy.data.meshes, bpy.data.materials, bpy.data.armatures, bpy.data.cameras, bpy.data.lights):
        for item in list(col):
            if item.users == 0:
                col.remove(item)


def mesh_obj(name, bm, location=(0, 0, 0)):
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    o = bpy.data.objects.new(name, me)
    o.location = location
    bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    return o


def add_box(name, size, center=(0, 0, 0), rot=(0, 0, 0)):
    """A box of `size` metres whose mesh holds its size (no object scale)."""
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Diagonal((*size, 1.0)))
    o = mesh_obj(name, bm, center)
    o.rotation_euler = rot
    bpy.context.view_layer.update()
    return o


def tube(rings, close=False):
    """Quads between rings of points (lists of equal length); `close` joins the last to the first."""
    bm = bmesh.new()
    vs = [[bm.verts.new(p) for p in ring] for ring in rings]
    n = len(vs[0])
    for a, b in list(zip(vs, vs[1:])) + ([(vs[-1], vs[0])] if close else []):
        for j in range(n):
            bm.faces.new((a[j], a[(j + 1) % n], b[(j + 1) % n], b[j]))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return bm


def limb(at, bend_deg=0.0, taper=0.0, pinch=1.0, segs=12, radius=0.055):
    """An open limb with one ring at each distance of `at` (metres along it, 0 = the middle of
    the elbow). It runs up +Z, folds toward -Y over 12 cm, and thins by `taper` per metre.
    `pinch` < 1 draws the rings together on the inner side, > 1 on the outer one.
    Returns (bmesh, joints) with the joints where the two straight bones meet."""
    bend, half = math.radians(bend_deg), 0.06
    r_arc = 2.0 * half / bend if bend > 0.0 else 0.0

    def frame(s):  # -> center and tangent angle
        if bend == 0.0 or s <= -half:
            return Vector((0.0, 0.0, s)), 0.0
        a = bend * min(s + half, 2.0 * half) / (2.0 * half)
        c = Vector((0.0, -r_arc * (1.0 - math.cos(a)), -half + r_arc * math.sin(a)))
        return c + Vector((0.0, -math.sin(a), math.cos(a))) * max(s - half, 0.0), a

    rings = []
    for s in at:
        r = radius - taper * s
        ring = []
        for j in range(segs):
            ang = 2.0 * math.pi * (j + 0.5) / segs
            side = -math.cos(ang)  # -1 on the inner side
            squeeze = pinch if side < 0.0 and pinch < 1.0 else (1.0 / pinch if side > 0.0 and pinch > 1.0 else 1.0)
            c, a = frame(s * squeeze if abs(s) < 0.1 else s)
            ring.append(c + Vector((r * math.sin(ang), r * side * math.cos(a), r * side * math.sin(a))))
        rings.append(ring)
    elbow = Vector((0.0, 0.0, -half + r_arc * math.tan(bend / 2.0) if bend > 0.0 else 0.0))
    joints = {
        "upper": {"head": [0.0, 0.0, at[0]], "tail": list(elbow), "kind": "none"},
        "elbow_l": {"head": list(elbow), "tail": list(frame(at[-1])[0]), "kind": "bend"},
    }
    return tube(rings), joints


def scene_hash():
    """Hash of every datablock's content: the plain properties of each one, the attributes and
    indices of the meshes, modifiers, custom properties, selection. Floats at full precision."""
    h = hashlib.sha256()

    def feed(*val):
        h.update(repr(val).encode("utf-8"))

    def plain(x):
        for p in sorted(x.bl_rna.properties, key=lambda p: p.identifier):
            if p.identifier in ("rna_type", "pixels"):  # pixels: as bytes, below
                continue
            if p.type == 'POINTER':
                v = getattr(x, p.identifier)
                feed(p.identifier, getattr(v, "name", None))
            elif p.type != 'COLLECTION':
                v = getattr(x, p.identifier)
                feed(p.identifier, [tuple(r) if hasattr(r, "__len__") else r for r in v]
                     if getattr(p, "is_array", False) else (sorted(v) if isinstance(v, set) else v))

    kinds = {'FLOAT': ("value", 1), 'INT': ("value", 1), 'BOOLEAN': ("value", 1), 'INT8': ("value", 1),
             'FLOAT_VECTOR': ("vector", 3), 'FLOAT2': ("vector", 2), 'INT32_2D': ("value", 2),
             'INT16_2D': ("value", 2), 'BYTE_COLOR': ("color", 4), 'FLOAT_COLOR': ("color", 4),
             'QUATERNION': ("value", 4)}
    for col in sorted(p.identifier for p in bpy.data.bl_rna.properties if p.type == 'COLLECTION'):
        if col == "all_ids":  # the others again
            continue
        for item in getattr(bpy.data, col):
            feed(col, item.name, item.users)
            if col not in ("screens", "workspaces", "window_managers"):  # the windows, no content
                plain(item)
            feed(sorted((k, str(item[k])) for k in item.keys()))
    for img in bpy.data.images:
        if img.type == 'IMAGE':  # not the buffers a render writes
            buf = np.empty(len(img.pixels), np.float32)
            img.pixels.foreach_get(buf)
            h.update(buf.tobytes())
    for o in bpy.data.objects:
        for m in o.modifiers:
            plain(m)
        feed(o.name, o.select_get(), [g.name for g in o.vertex_groups])
    for me in bpy.data.meshes:
        for a in sorted(me.attributes, key=lambda a: a.name):  # their order says nothing
            feed(me.name, a.name, a.domain, a.data_type)
            field, n = kinds[a.data_type]
            buf = np.empty(len(a.data) * n, np.float32 if n > 2 or 'FLOAT' in a.data_type else np.int32)
            if a.data_type == 'BOOLEAN':
                buf = np.empty(len(a.data), bool)
            a.data.foreach_get(field, buf)
            h.update(buf.tobytes())
        # (the corners' vertices are the attribute `.corner_vert`)
        assert ".corner_vert" in me.attributes or len(me.polygons) == 0
        sides = np.empty(len(me.polygons), np.int32)
        me.polygons.foreach_get("loop_total", sides)
        h.update(sides.tobytes())
        feed([m and m.name for m in me.materials],
             me.color_attributes.active_color_index, me.color_attributes.render_color_index)
    sc = bpy.context.scene
    plain(sc.render)
    plain(sc.view_settings)
    active = bpy.context.view_layer.objects.active
    feed(active and active.name, bpy.context.mode)
    return h.hexdigest()


class Report:
    def __init__(self):
        self.data = {"blender": bpy.app.version_string, "gates": {}}
        self.failed = []

    def gate(self, name, ok, detail):
        self.data["gates"][name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            self.failed.append(name)

    def checks(self, name, table):
        """A gate made of many: {check: (got, wanted, tolerance)}; it names the ones that miss."""
        def near(got, want, tol):
            if isinstance(want, (list, tuple)) and tol is not None:
                return len(got) == len(want) and all(near(g, w, tol) for g, w in zip(got, want))
            return got == want if tol is None else got is not None and abs(got - want) <= tol
        missed = {k: {"got": g, "wanted": w} for k, (g, w, t) in table.items() if not near(g, w, t)}
        self.gate(name, not missed, missed or f"{len(table)} checks")


def smoke_main(main):
    """Run `main(out_dir, render, report)` and print the line xtask reads."""
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_smoke")
    os.makedirs(out_dir, exist_ok=True)
    report = Report()
    try:
        clear_scene()
        main(out_dir, "--no-render" not in argv, report)
        data = {**report.data, "ok": not report.failed, "failed": report.failed, "out_dir": out_dir}
    except Exception:
        traceback.print_exc()
        data = {**report.data, "ok": False, "failed": ["exception"], "error": traceback.format_exc()[-2000:]}
    print("TRINO_BLENDER_SMOKE " + json.dumps(data))
    sys.stdout.flush()
    sys.exit(0 if data["ok"] else 1)
