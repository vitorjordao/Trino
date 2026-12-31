# Smoke test of tools/blender/mesh_tools.py against the engine's own judge.
#
#   blender --background --factory-startup --python tools/blender/smoke_mesh.py -- <out_dir> [--no-render]
#   (or: cargo xtask blender smoke)
#
# A sphere damaged in every way `clean` mends is written to a .glb and read back, as a
# downloaded file is: `model intake` says `clean`, `clean` repairs it, and intake says
# `ready`. Then each promise alone: how far the surface moved, what is left alone, reducing,
# and a character in centimetres with its skeleton.
#
# Prints one JSON line `TRINO_BLENDER_SMOKE {...}` and exits non-zero on any failed gate.
import bmesh, bpy, json, math, os, sys, traceback
from mathutils import Matrix, Vector

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_smoke")
    os.makedirs(out_dir, exist_ok=True)
    ns = {"__name__": "trino_tools", "REPO": REPO_ROOT}
    for f in ("trino_export.py", "mesh_tools.py"):
        exec(open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8").read(), ns)
    clean, intake = ns["clean"], ns["intake"]

    report = {"blender": bpy.app.version_string, "gates": {}}
    failures = []

    def gate(name, ok, detail):
        report["gates"][name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            failures.append(name)

    def clear():
        for o in list(bpy.data.objects):
            bpy.data.objects.remove(o, do_unlink=True)

    def add(name, bm):
        me = bpy.data.meshes.new(name)
        bm.to_mesh(me)
        bm.free()
        o = bpy.data.objects.new(name, me)
        bpy.context.scene.collection.objects.link(o)
        return o

    def sphere(bm, radius, center, u=48, v=32):
        at = Matrix.Translation(center)
        made = bmesh.ops.create_uvsphere(bm, u_segments=u, v_segments=v, radius=radius, matrix=at)
        bm.faces.ensure_lookup_table()
        return made["verts"]

    def color_at(p):  # paint that says where it belongs
        return (0.2 + 0.6 * p.x, 0.2 + 0.6 * p.y, 0.2 + 0.6 * p.z)

    def export(o, name):
        path = os.path.join(out_dir, name)
        ns["export_glb"]([o.name], path, animations=False)
        return path

    def damaged():
        bm = bmesh.new()
        sphere(bm, 0.5, (0.5, 0.5, 0.5))
        # A hole of four edges, a face twice, one turned round. By place: Blender numbers the
        # sphere's faces differently in every run.
        near = lambda x, y, z: min(bm.faces, key=lambda f: (f.calc_center_median() - Vector((x, y, z))).length)
        twice = [v.co.copy() for v in near(0.95, 0.47, 0.7).verts]
        near(0.36, 0.29, 0.93).normal_flip()
        bmesh.ops.delete(bm, geom=[near(0.52, 0.02, 0.53)], context='FACES')
        bm.faces.new([bm.verts.new(p) for p in twice])
        # The lower part a hair away from the rest, and a speck.
        low = [f for f in bm.faces if f.calc_center_median().z < 0.2]
        cut = bmesh.ops.split(bm, geom=low)["geom"]
        bmesh.ops.translate(bm, vec=(0, 0, -4e-5), verts=[g for g in cut if isinstance(g, bmesh.types.BMVert)])
        sphere(bm, 0.005, (1.1, 0.5, 0.5), 8, 6)
        uv, paint = bm.loops.layers.uv.new("UVMap"), bm.loops.layers.float_color.new("Color")
        for f in bm.faces:
            f.smooth = True
            for l in f.loops:
                l[uv].uv = l.vert.co.xz
                l[paint] = (*color_at(l.vert.co), 1.0)
        return add("Damaged", bm)

    def read_back(path):
        clear()
        bpy.ops.import_scene.gltf(filepath=path)
        return next(o for o in bpy.data.objects if o.type == 'MESH')

    # ---- 1. from `clean` to `ready` -------------------------------------
    clear()
    first = export(damaged(), "mesh_damaged.glb")
    was = intake(first)
    gate("mesh_damaged", was["verdict"] == "clean"
         and all(w in was["reason"] for w in ("weld", "small holes", "specks", "doubled", "turn the faces")),
         was["reason"])
    o = read_back(first)
    r = clean(o)
    now = intake(export(o, "mesh_clean.glb"))
    gate("mesh_ready", now["verdict"] == "ready", now["reason"])
    gate("mesh_did", len(r["did"]) == 5, r["did"])
    # A deleted quad on an r=0.5, v=32 sphere is ~0.049 m tall (centre ~0.025 m from its border);
    # an r=0.005 speck has bounding-box diagonal 0.01 * sqrt(3) ~= 0.0173 m.
    gate("mesh_moved", 0.0 < r["moved"] < 1e-4 and 0.02 < r["filled"] < 0.03 and 0.015 < r["dropped"] < 0.02,
         {k: r[k] for k in ("moved", "filled", "dropped")})
    # What the vertices carried is still where it was, on the patch too, and the light falls on
    # the outside of every face.
    me = o.data
    uv, paint = me.uv_layers.active.data, me.color_attributes.active_color
    far, lit = 0.0, 1.0
    for f in me.polygons:
        for i in f.loop_indices:
            v = me.loops[i].vertex_index
            p = me.vertices[v].co
            c = paint.data[i if paint.domain == 'CORNER' else v].color
            far = max(far, (uv[i].uv - p.xz).length, (Vector(c[:3]) - Vector(color_at(p))).length)
            lit = min(lit, me.corner_normals[i].vector.dot(f.normal))
    gate("mesh_attributes", far < 0.01, f"paint and coordinates off by {far:.4f} at most")
    gate("mesh_normals", lit > 0.9, f"corner to face normal: {lit:.3f} at least")
    again = clean(o)
    gate("mesh_nothing_left", again["did"] == [] and again["moved"] < 1e-6, again)

    # ---- 2. what it leaves alone ----------------------------------------
    clear()
    bm = bmesh.new()  # a bowl, a leaf with its own back, a hollow ball
    sphere(bm, 0.5, (0, 0, 0))
    bmesh.ops.delete(bm, geom=[v for v in bm.verts if v.co.z > 0.1], context='VERTS')
    leaf = [Vector(p) for p in ((2, 0, 0), (3, 0, 0), (3, 0, 1), (2, 0, 1))]
    bm.faces.new([bm.verts.new(p) for p in leaf])
    bm.faces.new([bm.verts.new(p) for p in reversed(leaf)])
    sphere(bm, 0.5, (5, 0, 0), 16, 8)
    inner = sphere(bm, 0.3, (5, 0, 0), 16, 8)
    bmesh.ops.reverse_faces(bm, faces=list({f for v in inner for f in v.link_faces}))
    o = add("Fine", bm)
    r = clean(o)
    gate("mesh_left_alone", r["did"] == [] and r["moved"] < 1e-6, r)
    # The same ball inside out is not a hollow.
    bm = bmesh.new()
    sphere(bm, 0.5, (0, 0, 0), 16, 8)
    small = sphere(bm, 0.2, (2, 0, 0), 16, 8)
    bmesh.ops.reverse_faces(bm, faces=list({f for v in small for f in v.link_faces}))
    r = clean(add("InsideOut", bm))
    gate("mesh_inside_out", r["did"] == ["turned 128 face(s) out"], r["did"])

    # ---- 3. the distance sees both ways ---------------------------------
    square = [Vector(p) for p in ((0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0))]
    beside = [p + Vector((3, 0, 0)) for p in square]
    d = ns["surface_distance"]
    far = [d([square], [square]), d([square, beside], [square]), d([square], [square, beside])]
    gate("mesh_distance", far[0] < 1e-6 and all(abs(x - 3.0) < 1e-5 for x in far[1:]), far)

    # ---- 4. fewer triangles, only when asked ----------------------------
    clear()
    bm = bmesh.new()
    sphere(bm, 0.5, (0, 0, 0.5), 160, 80)
    o = add("Dense", bm)
    dense = intake(export(o, "mesh_dense.glb"))
    r = clean(o)
    gate("mesh_dense", dense["verdict"] == "clean" and "reduce to 10000" in dense["reason"]
         and r["did"] == [] and r["triangles"] == dense["triangles"], dense["reason"])
    r = clean(o, reduce_to=10000)
    now = intake(export(o, "mesh_reduced.glb"))
    gate("mesh_reduced", now["verdict"] == "ready" and 8000 < now["triangles"] <= 10000
         and 1e-5 < r["moved"] < 0.002, {"reason": now["reason"], "moved": r["moved"], "did": r["did"]})

    # ---- 5. a character in centimetres ----------------------------------
    clear()
    bm = bmesh.new()
    sphere(bm, 90.0, (0, 0, 90.0))
    o = add("Body", bm)
    rig = bpy.data.objects.new("Rig", bpy.data.armatures.new("Rig"))
    bpy.context.scene.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    bpy.ops.object.mode_set(mode='EDIT')
    for name, z, parent in (("hips", 0.0, None), ("head", 90.0, "hips")):
        b = rig.data.edit_bones.new(name)
        b.head, b.tail = (0, 0, z), (0, 0, z + 90.0)
        b.parent = rig.data.edit_bones.get(parent) if parent else None
    bpy.ops.object.mode_set(mode='OBJECT')
    for name, up in (("hips", False), ("head", True)):
        g = o.vertex_groups.new(name=name)
        for v in o.data.vertices:
            w = min(max(v.co.z / 180.0, 0.0), 1.0)
            g.add([v.index], w if up else 1.0 - w, 'REPLACE')
    o.parent = rig
    o.modifiers.new("Rig", 'ARMATURE').object = rig
    path = os.path.join(out_dir, "mesh_cm.glb")
    ns["export_glb"](["Rig"], path, animations=False)
    was = intake(path, "--height", "1.8")
    r = clean(o, scale=was["scale"])
    ns["export_glb"](["Rig"], path, animations=False)
    now = intake(path, "--height", "1.8")
    gate("mesh_character", "scale by 0.01" in was["reason"] and abs(now["size_m"][1] - 1.8) < 1e-3
         and now["skeleton"]["joints"] == 2 and now["skin"]["most_weights"] == 2
         and now["verdict"] == "clean" and now["reason"] == "nothing to repair; needs model bend",
         {"was": was["reason"], "now": now["reason"], "size": now["size_m"], "did": r["did"]})

    report["ok"] = not failures
    report["failed"] = failures
    return report


try:
    result = main()
except Exception:
    traceback.print_exc()
    result = {"ok": False, "gates": {}, "failed": ["exception"], "error": traceback.format_exc()[-2000:],
              "blender": bpy.app.version_string}
print("TRINO_BLENDER_SMOKE " + json.dumps(result))
sys.stdout.flush()
sys.exit(0 if result["ok"] else 1)
