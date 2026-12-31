# Smoke test of bend_tools.py (`cargo xtask blender smoke` runs it with the others).
#
#   blender --background --factory-startup --python tools/blender/smoke_bend.py -- <out_dir>
#
# Gates: a flat strip sheared by a known angle reads that angle; an elbow with one loop is
# worse than the same with three; the pose, the clip and the mesh are as they were.
import bpy, json, math, os, sys, traceback

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))


def rig(name, bones):
    arm = bpy.data.objects.new(name, bpy.data.armatures.new(name))
    bpy.context.scene.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode='EDIT')
    last = None
    for bone, head, tail in bones:
        b = arm.data.edit_bones.new(bone)
        b.head, b.tail, b.parent = head, tail, last
        last = b
    bpy.ops.object.mode_set(mode='OBJECT')
    return arm


def skinned(name, verts, faces, arm, weights):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    o.modifiers.new("Rig", 'ARMATURE').object = arm
    for bone in arm.data.bones:
        o.vertex_groups.new(name=bone.name)
    for i, w in enumerate(weights):
        for bone, x in w.items():
            if x > 0.0:
                o.vertex_groups[bone].add([i], x, 'REPLACE')
    return o


def limb(name, arm, loops, sides=16, radius=0.05):
    """A tube up +Z, its elbow at 0.3, with a ring at each `(height, share of the lower bone)`."""
    verts = [(radius * math.cos(a), radius * math.sin(a), z)
             for z, _ in loops for a in (2 * math.pi * s / sides for s in range(sides))]
    faces = [(r * sides + s, r * sides + (s + 1) % sides, (r + 1) * sides + (s + 1) % sides, (r + 1) * sides + s)
             for r in range(len(loops) - 1) for s in range(sides)]
    weights = [{"upper": 1.0 - w, "lower": w} for _, w in loops for _ in range(sides)]
    return skinned(name, verts, faces, arm, weights)


def main():
    ns = {"__name__": "trino_tools"}
    exec(open(os.path.join(REPO_ROOT, "tools", "blender", "bend_tools.py"), encoding="utf-8").read(), ns)
    bend = ns["bend_quads"]
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    report = {"blender": bpy.app.version_string, "gates": {}}

    def gate(name, ok, detail):
        report["gates"][name] = {"ok": bool(ok), "detail": detail}

    bones = [("upper", (0, 0, 0), (0, 0, 0.3)), ("lower", (0, 0, 0.3), (0, 0, 0.6))]
    arm = rig("Rig", bones)
    # A square whose top edge follows "lower" and turns about its own left corner, the joint.
    square = skinned("Square", [(0, 0, 0.2), (0.1, 0, 0.2), (0.1, 0, 0.3), (0, 0, 0.3)], [(0, 1, 2, 3)],
                     arm, [{"upper": 1.0}, {"upper": 1.0}, {"lower": 1.0}, {"lower": 1.0}])
    # A turn in the square's own plane opens that corner by the whole angle. Closing it, the
    # corner across goes from 90 degrees to 163.2: its sides point to 140 and to -56.8.
    plane = max(("X", "Z"), key=lambda a: bend(square, arm, {"lower": (a, 40)})["max_angle_change_deg"])
    turned = bend(square, arm, {"lower": (plane, 40)})
    other = bend(square, arm, {"lower": (plane, -40)})
    gate("bend_known_angle",
         abs(turned["max_angle_change_deg"] - 40.0) < 0.1 and abs(other["max_angle_change_deg"] - 73.22) < 0.1
         and turned["bad_share"] == 0.0 and turned["quads"] == 1, [turned, other])
    far = bend(square, arm, {"lower": (plane, 65)})
    back = bend(square, arm, {"lower": (plane, -65)})
    gate("bend_bad_corner", far["bad_share"] == 1.0 and back["bad_share"] == 1.0 and far["bad_share_rest"] == 0.0,
         [far["bad_share"], back["bad_share"]])

    # Rings 5 cm apart, and the loops of the fold: one, or three.
    ends = [(0.05 * k, 0.0) for k in range(5)], [(0.05 * k, 1.0) for k in range(8, 13)]
    one = limb("One", arm, ends[0] + [(0.3, 0.5)] + ends[1])
    three = limb("Three", arm, ends[0] + [(0.25, 0.17), (0.3, 0.5), (0.35, 0.83)] + ends[1])
    pose = {"lower": ("X", 100)}
    a, b = bend(one, arm, pose), bend(three, arm, pose)
    gate("bend_one_loop_or_three", b["max_angle_change_deg"] < a["max_angle_change_deg"] - 5.0,
         {"one": a["max_angle_change_deg"], "three": b["max_angle_change_deg"]})

    # A clip that poses the arm, a pose on top: both must be there afterwards.
    lower = arm.pose.bones["lower"]
    lower.rotation_mode = 'XYZ'
    lower.rotation_euler = (0.3, 0.0, 0.0)
    lower.keyframe_insert("rotation_euler", frame=1)
    before = [list(r) for r in lower.matrix_basis], arm.animation_data.action.name, lower.rotation_mode
    again = bend(one, arm, pose)
    after = [list(r) for r in lower.matrix_basis], arm.animation_data.action.name, lower.rotation_mode
    same = all(abs(x - y) < 1e-6 for p, q in zip(before[0], after[0]) for x, y in zip(p, q))
    gate("bend_puts_the_pose_back", same and before[1:] == after[1:], after[1:])
    gate("bend_measures_from_rest", again == a, [again, a])
    try:
        bend(one, arm, {"elbow": ("X", 10)})
        gate("bend_unknown_bone", False, "accepted")
    except ValueError as e:
        gate("bend_unknown_bone", "elbow" in str(e), str(e))

    report["failed"] = [k for k, g in report["gates"].items() if not g["ok"]]
    report["ok"] = not report["failed"]
    print("TRINO_BLENDER_SMOKE " + json.dumps(report))
    return 0 if report["ok"] else 1


try:
    code = main()
except Exception:
    traceback.print_exc()
    print("TRINO_BLENDER_SMOKE " + json.dumps({"ok": False, "error": traceback.format_exc()[-2000:]}))
    code = 2
sys.exit(code)
