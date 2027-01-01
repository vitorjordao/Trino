# Smoke test of tools/blender/trim_tools.py against the engine's own judge.
#
#   blender --background --factory-startup --python tools/blender/smoke_trim.py -- <out_dir>
#   (or: cargo xtask blender smoke)
#
# A curved cornice and a box are mapped with `map_faces` onto the `doorway`
# layout, and the sides of a thick wall and of its mirrored twin (upright and
# not mirrored): `model inspect --trim doorway` finds no strip problem. Then one
# face is moved across two strips, and the gate fails naming the face and the
# strip. Rows of quads that run across `along` (a wall of two courses, a
# pillar's sides) keep `along`, and a coarse arch is warned about.
#
# Prints one JSON line `TRINO_BLENDER_SMOKE {...}` and exits non-zero on any failed gate.
import bmesh, bpy, json, math, os, subprocess, sys, traceback

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_smoke")
    os.makedirs(out_dir, exist_ok=True)
    ns = {"__name__": "trino_tools", "REPO": REPO_ROOT}
    for f in ("trino_export.py", "trim_tools.py"):
        exec(open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8").read(), ns)
    ns["REPO"] = REPO_ROOT
    layout = ns["load_layout"]("doorway")

    report = {"blender": bpy.app.version_string, "gates": {}}
    failures = []

    def gate(name, ok, detail):
        report["gates"][name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            failures.append(name)

    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)

    # A quarter-round cornice: 8 quads in a row, and a box side.
    me = bpy.data.meshes.new("trim_smoke")
    verts, faces = [], []
    height = (layout["strips"]["cornice"]["h"] - 16) / layout["density"]
    for i in range(9):
        a = math.radians(i * 90 / 8)
        x, y = 2.0 * math.sin(a), 2.0 - 2.0 * math.cos(a)
        verts += [(x, y, 0.0), (x, y, height)]
    for i in range(8):
        faces.append((2 * i, 2 * i + 2, 2 * i + 3, 2 * i + 1))
    base = len(verts)
    verts += [(3.0, 0.0, 0.0), (4.0, 0.0, 0.0), (4.0, 0.0, 0.1875), (3.0, 0.0, 0.1875)]
    faces.append((base, base + 1, base + 2, base + 3))
    me.from_pydata(verts, [], faces)
    me.update()
    me.materials.append(bpy.data.materials.new("trim"))
    obj = bpy.data.objects.new("trim_smoke", me)
    bpy.context.scene.collection.objects.link(obj)

    curved = ns["map_faces"](obj, list(range(8)), "cornice", along="x", layout=layout)
    flat = ns["map_faces"](obj, [8], "molding", along="x", layout=layout)
    density = layout["density"]
    gate("trim_curve_straight",
         len(curved) == 1 and curved[0]["straightened"]
         and abs(curved[0]["along_px_m"] - density) < 1
         and abs(curved[0]["across_px_m"] - density) < 1,
         curved)
    seen = ns["trim_report"](obj, layout)
    gate("trim_report",
         len(seen["strips"]["cornice"]) == 8 and len(seen["strips"]["molding"]) == 1
         and not (seen["across"] or seen["padding"] or seen["outside"]),
         {k: len(v) for k, v in seen["strips"].items()})

    # A wall with thickness, its four sides one ring, and its mirrored twin
    # (a negative scale): every face upright and not mirrored.
    def wall(name, scale):
        wall = bpy.data.meshes.new(name)
        x, y, z = 1.0, 0.25, (layout["strips"]["plank"]["h"] - 16) / layout["density"]
        corners = [(-x, -y, 0), (x, -y, 0), (x, y, 0), (-x, y, 0),
                   (-x, -y, z), (x, -y, z), (x, y, z), (-x, y, z)]
        wall.from_pydata(corners, [], [(0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)])
        wall.update()
        wall.materials.append(bpy.data.materials["trim"])
        o = bpy.data.objects.new(name, wall)
        bpy.context.scene.collection.objects.link(o)
        o.scale.x = scale
        # (Just scaled: `map_faces` has to see it by itself.)
        ns["map_faces"](o, [0, 1, 2, 3], "plank", along="x", layout=layout)
        uvs = wall.uv_layers.active.data
        wrong = []
        for poly in wall.polygons:
            loops = list(poly.loop_indices)
            uv = [uvs[i].uv for i in loops]
            area = sum(uv[i - 1].x * uv[i].y - uv[i].x * uv[i - 1].y for i in range(len(uv)))
            high = [uvs[i].uv.y for i in loops if wall.vertices[wall.loops[i].vertex_index].co.z > 0]
            low = [uvs[i].uv.y for i in loops if wall.vertices[wall.loops[i].vertex_index].co.z == 0]
            # Seen from outside, a mirrored object's loops turn the other way.
            if area * scale <= 0 or min(high) <= max(low):
                wrong.append(poly.index)
        seen = ns["trim_report"](o, layout)
        clean = not (seen["across"] or seen["padding"] or seen["outside"])
        gate(f"trim_{name}", not wrong and clean and len(seen["strips"]["plank"]) == 4,
             {"upside_down_or_mirrored": wrong, "plank": len(seen["strips"]["plank"])})
        bpy.data.objects.remove(o, do_unlink=True)

    wall("wall", 1.0)
    wall("wall_mirrored", -1.0)

    def thrown(name, verts, quads):
        me = bpy.data.meshes.new(name)
        me.from_pydata(verts, [], quads)
        me.update()
        o = bpy.data.objects.new(name, me)
        bpy.context.scene.collection.objects.link(o)
        return o

    def u_runs(o, axis):
        """Per face: whether U runs along the world axis and V does not."""
        uvs = o.data.uv_layers.active.data
        out = []
        for poly in o.data.polygons:
            loops = list(poly.loop_indices)
            at = [o.data.vertices[o.data.loops[i].vertex_index].co for i in loops]
            # Two corners that differ along `axis` alone.
            a, b = next((a, b) for a in range(4) for b in range(4)
                        if at[b][axis] - at[a][axis] > 1e-6
                        and all(abs(at[b][k] - at[a][k]) < 1e-6 for k in range(3) if k != axis))
            d = uvs[loops[b]].uv - uvs[loops[a]].uv
            out.append(abs(d.x) > 1e-4 and abs(d.y) < 1e-5)
        return out

    # Two courses of a wall, one on the other, along x.
    half = (layout["strips"]["plank"]["h"] - 16) / layout["density"] / 2
    o = thrown("courses", [(x, 0.0, k * half) for k in range(3) for x in (0.0, 2.0)],
               [(0, 1, 3, 2), (2, 3, 5, 4)])
    found = ns["map_faces"](o, [0, 1], "plank", along="x", layout=layout)
    gate("trim_stacked", all(u_runs(o, 0)) and len(found) == 1 and not found[0]["warnings"], found)
    bpy.data.objects.remove(o, do_unlink=True)

    # The four sides of a pillar, U up it.
    ring = [(0.0, 0.0), (0.4, 0.0), (0.4, 0.4), (0.0, 0.4)]
    o = thrown("pillar", [(x, y, z) for z in (0.0, 1.5) for x, y in ring],
               [(i, (i + 1) % 4, (i + 1) % 4 + 4, i + 4) for i in range(4)])
    found = ns["map_faces"](o, [0, 1, 2, 3], "plank", along="z", layout=layout)
    gate("trim_pillar",
         all(u_runs(o, 2)) and len(found) == 4 and not any(f["warnings"] for f in found), found)
    bpy.data.objects.remove(o, do_unlink=True)

    # A flat arch cut every 45 degrees, the band too wide for its radius: said.
    verts = []
    for i in range(5):
        a = math.radians(180 - i * 45)
        verts += [(r * math.cos(a), 0.0, r * math.sin(a)) for r in (0.4, 0.4 + 2 * half)]
    o = thrown("arch", verts, [(2 * i, 2 * i + 2, 2 * i + 3, 2 * i + 1) for i in range(4)])
    found = ns["map_faces"](o, [0, 1, 2, 3], "plank", along="x", layout=layout)
    said = [w for f in found for w in f["warnings"]]
    gate("trim_arch_warned",
         len(found) == 1 and found[0]["straightened"] and any("stretched" in w for w in said), said)
    bpy.data.objects.remove(o, do_unlink=True)

    def inspect(name):
        path = os.path.join(out_dir, name)
        ns["export_glb"](["trim_smoke"], path, animations=False)
        p = subprocess.run(["cargo", "xtask", "model", "inspect", path, "--trim", "doorway", "--json"],
                           cwd=REPO_ROOT, capture_output=True, text=True)
        try:
            return json.loads(p.stdout)
        except ValueError:
            return {"ok": False, "errors": [p.stderr[-2000:]], "warnings": []}

    clean = inspect("trim_smoke.glb")
    strip = clean.get("trim", [{}])[0]
    gate("trim_inspect_clean",
         clean["ok"] and strip.get("issues") == []
         and strip.get("strips", {}).get("cornice") == 16,
         {"errors": clean["errors"], "trim": strip})

    # One face slid down half a strip: across the cornice and the beam.
    layer = obj.data.uv_layers.active.data
    for loop in obj.data.polygons[3].loop_indices:
        layer[loop].uv[1] -= 64.0 / layout["size"][1]
    moved = ns["trim_report"](obj, layout)
    broken = inspect("trim_smoke_moved.glb")
    named = [e for e in broken["errors"] if "`cornice`" in e and "`beam`" in e and "face " in e]
    gate("trim_inspect_moved",
         not broken["ok"] and len(named) == 2 and len(moved["across"]) == 1,
         {"errors": broken["errors"], "report": moved["across"]})

    report["ok"], report["failed"] = not failures, failures
    return report


try:
    result = main()
except Exception:
    result = {"ok": False, "failed": ["exception"], "error": traceback.format_exc(), "gates": {}}
print("TRINO_BLENDER_SMOKE " + json.dumps(result))
sys.exit(0 if result["ok"] else 1)
