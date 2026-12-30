# The standard humanoid rig, end to end in Blender (issue #395).
#
#   blender --background --factory-startup --python tools/blender/rig_test.py -- <out_dir> [--no-render]
#   (or: cargo test -p xtask --test blender_rig -- --ignored, which also bakes and
#   plays what this exports; it skips cleanly without Blender)
#
#   1. an adult and a child from body_tools on the three tiers: joints and
#      weights within the tier, a clean `weights_report`, the same weights twice;
#   2. a planted defect for each line of `weights_report`, found where it is;
#   3. the helper joints, by name;
#   4. walk, run, idle and wave on the full skeleton and carried to the smaller
#      ones, exported as <build>_<tier>.glb;
#   5. `tiers_walk.png`, the walk on the three side by side (not with --no-render).
#
# Prints one JSON line `TRINO_BLENDER_SMOKE {...}` and exits non-zero on any
# failed gate.
import bpy, json, os, sys, traceback

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
TIERS = ("full", "low", "parts")


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_rig")
    render = "--no-render" not in argv
    os.makedirs(out_dir, exist_ok=True)

    ns = {"__name__": "trino_tools", "SCRATCH": out_dir, "REPO": REPO_ROOT}
    for f in ("qa_render.py", "rig_tools.py", "body_tools.py", "trino_export.py", "humanoid_clips.py"):
        exec(open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8").read(), ns)
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)

    report = {"blender": bpy.app.version_string, "gates": {}}
    failures = []

    def gate(name, ok, detail):
        report["gates"][name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            failures.append(name)

    # What crates/asset-pipeline/src/humanoid.skeleton.ron says too: the Rust side compares.
    # In a file: a line past 8 KB comes out with Blender's own output inside it.
    skeleton = {
        "parents": ns["HUMANOID_PARENTS"],
        "helpers": {h[0]: h[1] for h in ns["HUMANOID_HELPERS"]},
        "tiers": {t: [ns["HUMANOID_TIERS"][t]["max_joints"], ns["HUMANOID_TIERS"][t]["max_weights"]] for t in TIERS},
        "swallow": {
            t: {n: k for n in ns["HUMANOID_PARENTS"] if (k := ns["swallow_target"](t, n)) != n} for t in TIERS
        },
    }
    with open(os.path.join(out_dir, "skeleton.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(skeleton, f, indent=1, sort_keys=True)

    def weights(obj):
        names = [g.name for g in obj.vertex_groups]
        return [sorted((names[g.group], round(g.weight, 6)) for g in v.groups) for v in obj.data.vertices]

    # ---- 1. three tiers of two builds --------------------------------------
    rigs = {}
    for build in ("adult", "child"):
        t = ns["proportions"](build)
        for tier in TIERS:
            if tier == "parts":
                meshes = ns["body_parts"](t)
                arm = ns["humanoid"](ns["body_joints"](t), tier, name=f"{build}_{tier}_rig")
                ns["parts_rig"](meshes, arm)
            else:
                meshes = [ns["body"](t, tier=tier, name=f"{build}_{tier}")]
                arm = ns["humanoid"](meshes[0], tier)
            rigs[build, tier] = (arm, meshes)
            spec = ns["HUMANOID_TIERS"][tier]
            reps = [ns["weights_report"](m) for m in meshes]
            most = max(len(v.groups) for m in meshes for v in m.data.vertices)
            gate(
                f"{build}_{tier}",
                all(r["ok"] for r in reps) and len(arm.data.bones) <= spec["max_joints"] and most <= spec["max_weights"],
                {"joints": len(arm.data.bones), "weights": most, "counts": [r["counts"] for r in reps if not r["ok"]]},
            )
    arm, (low,) = rigs["adult", "low"]
    before = weights(low)
    ns["weights_by_rule"](low, arm)
    gate("weights_repeat", weights(low) == before, {"vertices": len(before)})

    # ---- 2. planted defects ------------------------------------------------
    def plant(kind, change):
        """One defect in one vertex of a copy: `weights_report` finds it there."""
        bad = low.copy()
        bad.data = low.data.copy()
        bpy.context.scene.collection.objects.link(bad)
        v = max(bad.data.vertices, key=lambda v: v.co.x)  # the left hand's end
        change(bad, v.index)
        rep = ns["weights_report"](bad)
        found = [i[0] if isinstance(i, tuple) else i for i in rep[kind]]
        gate(f"finds_{kind}", not rep["ok"] and v.index in found and len(found) == 1, {"vertex": v.index, "counts": rep["counts"]})
        bpy.data.objects.remove(bad, do_unlink=True)

    def only(o, i, ws):
        for g in o.vertex_groups:
            g.remove([i])
        for n, w in ws.items():
            o.vertex_groups[n].add([i], w, 'REPLACE')

    plant("unweighted", lambda o, i: only(o, i, {}))
    plant("bad_sum", lambda o, i: only(o, i, {"leftHand": 0.7}))
    plant("over_limit", lambda o, i: only(o, i, {"leftHand": 0.5, "leftLowerArm": 0.3, "leftUpperArm": 0.2}))
    plant("cross_side", lambda o, i: only(o, i, {"leftHand": 0.6, "rightHand": 0.4}))
    plant("sides_differ", lambda o, i: only(o, i, {"leftLowerArm": 1.0}))

    # ---- 3. helper joints --------------------------------------------------
    helped = ns["body"](ns["proportions"]("adult"), tier="full", name="helped")
    extra = ns["humanoid"](helped, "full", helpers=True)
    names = {h[0] for h in ns["HUMANOID_HELPERS"]}
    pulled = {n for n in names if any(g.group == helped.vertex_groups[n].index for v in helped.data.vertices for g in v.groups)}
    gate(
        "helpers",
        names <= {b.name for b in extra.data.bones} and pulled == names and ns["weights_report"](helped)["ok"],
        {"joints": len(extra.data.bones), "without_weight": sorted(names - pulled)},
    )
    for o in (helped, extra):
        bpy.data.objects.remove(o, do_unlink=True)

    # ---- 4. clips ----------------------------------------------------------
    for build in ("adult", "child"):
        src = rigs[build, "full"][0]
        acts = ns["build_clips"](src)
        for tier in TIERS:
            arm = rigs[build, tier][0]
            mine = acts if tier == "full" else {n: ns["transfer_action"](src, a, arm) for n, a in acts.items()}
            rigs[build, tier] += (mine,)
        for tier in TIERS:
            arm, _, mine = rigs[build, tier]
            ns["stash_armature_clips"](arm, mine)
            exp = ns["export_glb"]([arm.name], os.path.join(out_dir, f"{build}_{tier}.glb"))
            gate(f"{build}_{tier}_export", os.path.getsize(exp["path"]) > 0, {"path": exp["path"]})

    # The child's clips left the adult's alone, and a second build takes the place of the first.
    count = len(bpy.data.actions)
    ns["build_clip"](rigs["child", "full"][0], "idle")
    mine = [a for _, _, acts in rigs.values() for a in acts.values()]
    gate("actions_kept", len(bpy.data.actions) == count == len(mine), {"actions": len(bpy.data.actions), "clips": len(mine)})

    # ---- 5. the walk on the three, side by side ------------------------------
    if render:
        sc = bpy.context.scene
        ns["vertex_color_mode"](False)
        tall = ns["proportions"]("adult")["landmarks"]["skull_top"][2]
        tiles = []
        for tier in TIERS:
            arm, meshes, mine = rigs["adult", tier]
            for o in bpy.data.objects:
                if o.type == 'MESH':
                    o.hide_render = o not in meshes
            ns["_set_action"](arm, mine["walk"])
            for i in range(8):
                sc.frame_set(round(mine["walk"].frame_range[1] * i / 8))
                tiles.append(ns["shot"](os.path.join(out_dir, "_tile.png"), 90, 4, (0, 0, tall * 0.52), tall * 1.12, res=200))
            arm.animation_data.action = None
            ns["reset_pose"](arm)
        ns["sheet"](os.path.join(out_dir, "tiers_walk.png"), tiles, 8)
        os.remove(os.path.join(out_dir, "_tile.png"))

    report["ok"] = not failures
    report["failed"] = failures
    report["out_dir"] = out_dir
    print("TRINO_BLENDER_SMOKE " + json.dumps(report), flush=True)
    return 0 if not failures else 1


try:
    code = main()
except Exception:
    traceback.print_exc()
    print("TRINO_BLENDER_SMOKE " + json.dumps({"ok": False, "error": traceback.format_exc()[-2000:]}), flush=True)
    code = 2
sys.exit(code)
