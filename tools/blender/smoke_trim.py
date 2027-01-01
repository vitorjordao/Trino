# Smoke test of tools/blender/trim_tools.py against the engine's own judge.
#
#   blender --background --factory-startup --python tools/blender/smoke_trim.py -- <out_dir>
#   (or: cargo xtask blender smoke)
#
# A curved cornice and a box are mapped with `map_faces` onto the `doorway`
# layout: `model inspect --trim doorway` finds no strip problem. Then one face
# is moved across two strips, and the gate fails naming the face and the strip.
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
    seen = ns["report"](obj, layout)
    gate("trim_report",
         len(seen["strips"]["cornice"]) == 8 and len(seen["strips"]["molding"]) == 1
         and not (seen["across"] or seen["padding"] or seen["outside"]),
         {k: len(v) for k, v in seen["strips"].items()})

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
    moved = ns["report"](obj, layout)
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
