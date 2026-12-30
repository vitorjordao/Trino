# Smoke test of measure_tools.py.
#
#   blender --background --factory-startup --python tools/blender/smoke_measure.py -- <out_dir>
#   (`cargo xtask blender smoke` runs it with the others)
#
# Gates: shapes of known size answered within 0.5 mm; every call leaves every datablock as it
# was; gaps between edges, corners and faces, and overlaps where no corner is inside; the
# sleeve 2 mm inside an arm, closed or open at the wrist.
import os

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())

TOL = 0.05  # cm: 0.5 mm


def cylinder(name, r, h, segs=64, loc=(0, 0, 0), caps=True):
    bm = bmesh.new()
    bmesh.ops.create_cone(bm, cap_ends=caps, segments=segs, radius1=r, radius2=r, depth=h)
    return mesh_obj(name, bm, loc)


def sphere(name, r, loc):
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=64, v_segments=32, radius=r)
    return mesh_obj(name, bm, loc)


def cube_split(size):
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=size)
    bmesh.ops.split_edges(bm, edges=bm.edges)
    return bm


def main(out_dir, render, report):
    ns = load_tools(out_dir, "measure_tools.py")
    changed = []

    def ask(name, *args, **kw):
        """Call a helper, and hold it to its promises: the scene is as it was, the answer is
        JSON with a precision, and it has a text."""
        before = scene_hash()
        out = ns[name](*args, **kw)
        if scene_hash() != before:
            changed.append(name)
        json.dumps(out, allow_nan=False)
        assert 0.0 < out["precision_cm"] and len(ns["text"](out)) > 10, name
        return out

    # ---- shapes of known size --------------------------------------------
    box = add_box("Box", (0.20, 0.30, 0.40), (0, 0, 0.20))
    cylinder("Cyl", 0.10, 0.40, loc=(0, 0, 0.20))
    sphere("SphereA", 0.10, (-0.15, 0, 0.10))
    sphere("SphereB", 0.10, (0.15, 0, 0.10))
    arm = bpy.data.objects.new("Rig", bpy.data.armatures.new("Rig"))
    bpy.context.scene.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode='EDIT')
    bone = arm.data.edit_bones.new("shaft")
    bone.head, bone.tail = (0, 0, 0), (0, 0, 0.40)
    bpy.ops.object.mode_set(mode='OBJECT')
    bpy.data.objects["Cyl"].modifiers.new("Rig", 'ARMATURE').object = arm
    bpy.context.view_layer.update()

    n = 64
    cyl_area = n * 0.5 * 100.0 * math.sin(2.0 * math.pi / n)
    cyl_round = n * 20.0 * math.sin(math.pi / n)
    p = {x["name"]: x for x in ask("parts")["parts"]}
    report.checks("measure_parts", {
        "box size": (p["Box"]["size_cm"], (20, 30, 40), TOL),
        "box center": (p["Box"]["center_cm"], (0, 0, 20), TOL),
        "box triangles": (p["Box"]["triangles"], 12, None),
        "cylinder size": (p["Cyl"]["size_cm"], (20, 20, 40), TOL),
        "sphere size": (p["SphereA"]["size_cm"], (20, 20, 20), TOL),
        "sphere center": (p["SphereA"]["center_cm"], (-15, 0, 10), TOL),
        "islands": (p["SphereA"]["loose_islands"], 1, None),
    })

    front, side, top = ask("section", "Box", "Y", 0), ask("section", "Box", "X", 0), ask("section", "Box", "Z", 20)
    slanted = ask("section", "Box", (1, 0, 1), (0, 0, 20))
    cut = ask("section", "Cyl", "Z", 13)
    ball = ask("section", "SphereB", "Z", 16)
    along = ask("sections", "Cyl", "shaft", 4)
    base = ask("section", "Box", "Z", 0)
    report.checks("measure_section", {
        "box top": ([top["width_cm"], top["depth_cm"], top["perimeter_cm"]], (20, 30, 100), TOL),
        "box area": (top["area_cm2"], 600, 0.1),
        "front reads upright": ([front["width_cm"], front["depth_cm"], front["v_axis"][2]], (20, 40, 1), TOL),
        "side reads upright": ([side["width_cm"], side["depth_cm"], side["v_axis"][2]], (30, 40, 1), TOL),
        "slanted": (sorted([slanted["width_cm"], slanted["depth_cm"]]), (20 * math.sqrt(2), 30), TOL),
        "on the base": (base["area_cm2"], 600, 0.1),
        "cylinder": ([cut["width_cm"], cut["depth_cm"], cut["perimeter_cm"]], (20, 20, cyl_round), TOL),
        "cylinder area": (cut["area_cm2"], cyl_area, 0.1),
        "sphere": ([ball["width_cm"], ball["center_cm"][0]], (16, 15), TOL),
        "along a bone": ([s["width_cm"] for s in along["sections"]], (20,) * 4, TOL),
        "bone length": (along["length_cm"], 40, TOL),
        "closed": (all(ask("section", "SphereA", "Z", 0.37 + 0.71 * i)["closed"]
                       for i in range(27)), True, None),
    })

    d = {k: ask("distance", o, q) for k, o, q in (
        ("box in", "Box", (0, 0, 20)), ("box out", "Box", (15, 0, 20)), ("corner", "Box", (13, 19, 20)),
        ("cylinder", "Cyl", (4, 0, 20)), ("sphere in", "SphereA", (-15, 0, 10)),
        ("sphere out", "SphereB", (15, 0, 27)))}
    f = ask("field", "Box", "XY", cells=11, at=20.0, bounds=((-15.0, 15.0), (-20.0, 20.0)))
    fc = ask("field", "Cyl", "XZ", cells=(5, 3), at=0.0, bounds=((-16.0, 16.0), (0.0, 40.0)))
    try:
        ns["field"]("Box", "XY", cells=41)
        refused = False
    except ValueError:
        refused = True
    report.checks("measure_distance_and_field", {
        "signed": ([d[k]["signed_cm"] for k in ("box in", "box out", "corner", "cylinder", "sphere in", "sphere out")],
                   (-10, 5, 5, -6, -10, 7), TOL),
        "nearest": (d["box out"]["nearest_cm"], (10, 0, 20), TOL),
        "field center and corner": ([f["values_cm"][5][5], f["values_cm"][10][10]], (-10, math.hypot(5, 5)), TOL),
        "field of a cylinder": (fc["values_cm"][1], (6, -2, -10, -2, 6), TOL),
        "field upright": (fc["v_axis"], (0, 0, 1), 1e-6),
        "41 cells refused": (refused, True, None),
    })

    # ---- even, standing, thin --------------------------------------------
    bm = bmesh.new()
    bmesh.ops.create_grid(bm, x_segments=8, y_segments=8, size=0.1)
    bump = max(bm.verts, key=lambda v: (v.co.x < 0.09, v.co.x, -abs(v.co.y)))
    bump.co.z += 0.003
    bump_at = [c * 100.0 for c in bump.co]
    mesh_obj("Uneven", bm)
    add_box("Plate", (0.30, 0.30, 0.004), (0, 0, 0.60))
    gb, gc, gs = ask("ground", "Box", tol=0.1), ask("ground", "Cyl", tol=0.1), ask("ground", "SphereA", tol=0.01)
    sym, un = ask("symmetry", "Box"), ask("symmetry", "Uneven")
    tb, tc, tp = ask("thickness", "Box", below=25), ask("thickness", "Cyl", below=5), ask("thickness", "Plate", below=1)
    report.checks("measure_ground_symmetry_thickness", {
        "box stands": ([gb["min_z_cm"], gb["touching_area_cm2"]], (0, 600), TOL),
        "cylinder stands": (gc["touching_area_cm2"], cyl_area, 0.1),
        "a sphere touches at a point": ([gs["min_z_cm"], gs["touching_area_cm2"], gs["lowest_count"]], (0, 0, 1), TOL),
        "even box": (sym["max_diff_cm"], 0, TOL),
        "3 mm bump": (un["max_diff_cm"], 0.3, TOL),
        "bump is there": (un["where_cm"], bump_at, TOL),
        "box thickness": (tb["min_thickness_cm"], 20, TOL),
        "cylinder is not thin": (tc["clusters"], [], None),
        "plate": (tp["min_thickness_cm"], 0.4, 0.01),
        "where it is thin": (abs(tp["clusters"][0]["position_cm"][2] - 60), 0.2, TOL),
        "one place": (len(tp["clusters"]), 1, None),
    })

    # ---- a child answers in its root's axes, two loose pieces with `near` --
    root = add_box("Root", (0.1, 0.1, 0.1), (3, 0, 0), (0, 0, math.radians(90)))
    child = add_box("Child", (0.2, 0.1, 0.1), (0, 0, 1))
    child.parent = root
    bpy.context.view_layer.update()
    bm = bmesh.new()
    for r, x in ((0.06, -0.12), (0.04, 0.12)):
        bmesh.ops.create_uvsphere(bm, u_segments=24, v_segments=12, radius=r, matrix=Matrix.Translation((x, 0, 0.1)))
    mesh_obj("Two", bm)
    two, pick = ask("section", "Two", "Z", 10), ask("section", "Two", "Z", 10, near=(13, 0, 10))
    c = ask("parts", ["Root", "Child"])["parts"][1]
    report.checks("measure_axes_and_near", {
        "child": ([*c["size_cm"], *c["center_cm"]], (20, 10, 10, 0, 0, 100), TOL),
        "two outlines": (two["loop_count"], 2, None),
        "the near one": ([pick["loop_count"], pick["width_cm"]], (1, 8), TOL),
        "islands": (ask("parts", "Two")["parts"][0]["loose_islands"], 2, None),
    })

    # ---- gaps ------------------------------------------------------------
    turn = math.radians(45)
    edge = 0.1 * math.sqrt(0.5)
    add_box("BarX", (1, 0.1, 0.1), (5, 0, 0), (turn, 0, 0))
    add_box("BarY", (0.1, 1, 0.1), (5, 0, 2 * edge + 0.01), (0, turn, 0))
    add_box("CrossX", (1, 0.1, 0.1), (8, 0, 0))
    add_box("CrossY", (0.1, 1, 0.1), (8, 0, 0.08))
    add_box("Low", (0.2, 0.2, 0.2), (11, 0, 0))
    add_box("High", (0.2, 0.2, 0.2), (11, 0, 0.2))
    add_box("Inner", (0.05, 0.05, 0.05), (11, 0, 0))
    edges, cross = ask("gap", "BarX", "BarY"), ask("gap", "CrossX", "CrossY")
    apart, touch, held = ask("gap", "SphereA", "SphereB"), ask("gap", "Low", "High"), ask("gap", "Low", "Inner")
    mesh_obj("Split", cube_split(0.2), (11, 0, 0))
    split = ask("gap", "Split", "Inner")
    bpy.data.objects["SphereA"].location.x = -0.08
    bpy.data.objects["SphereB"].location.x = 0.08
    bpy.context.view_layer.update()
    over = ask("gap", "SphereA", "SphereB")
    report.checks("measure_gap", {
        "spheres": (apart["gap_cm"], 10, TOL),
        "spheres overlap": (over["gap_cm"], -4, TOL),
        "between two edges": ([edges["gap_cm"], *edges["at_a_cm"]], (1, 500, 0, 100 * edge), TOL),
        "crossed bars, no corner inside": (cross["gap_cm"], -2, TOL),
        "boxes that touch": ([touch["gap_cm"], touch["overlap"]], (0, False), TOL),
        "split at its edges, as imported": (split["gap_cm"], -7.5, TOL),
        "one inside the other": (held["gap_cm"], -7.5, TOL),
    })

    # A sleeve 4 mm outside the arm, with a dent 2 mm into it around (4.8, 0, 22).
    clear_scene()
    cylinder("Arm", 0.05, 0.40, 48, (0, 0, 0.20))
    cylinder("ArmOpen", 0.05, 0.40, 48, (0, 0, 0.20), caps=False)
    rings = []
    for z in (0.10, 0.16, 0.22, 0.28, 0.34):
        dent = [max(0.0, (math.cos(2 * math.pi * j / 48) - 0.9) / 0.1) if z == 0.22 else 0.0 for j in range(48)]
        rings.append([((0.054 - 0.006 * k) * math.cos(2 * math.pi * j / 48),
                       (0.054 - 0.006 * k) * math.sin(2 * math.pi * j / 48), z) for j, k in enumerate(dent)])
    mesh_obj("Sleeve", tube(rings))
    mesh_obj("Clear", tube([[(x, y, z) for x, y, z in ring] for ring in rings[:2] + rings[3:]]))
    closed, clear = ask("gap", "Arm", "Sleeve"), ask("gap", "Arm", "Clear")
    named, unsaid = ask("gap", "Sleeve", "ArmOpen", solid="ArmOpen"), ask("gap", "ArmOpen", "Sleeve")
    report.checks("gap_sleeve_2mm_inside_arm", {
        "closed arm": ([closed["gap_cm"], *closed["where_cm"]], (-0.2, 4.8, 0, 22), TOL),
        "open arm, named": ([named["gap_cm"], *named["where_cm"]], (-0.2, 4.8, 0, 22), TOL),
        "open arm, unsaid": ((unsaid["overlap"], "note" in unsaid), (True, True), None),
        "no dent, no overlap": ([clear["gap_cm"], clear["overlap"]], (0.4, False), TOL),
    })

    # The promise is worth what the hash sees: a nudge of a thousandth of a millimetre.
    before = scene_hash()
    bpy.data.objects["Arm"].data.vertices[0].co.x += 1e-6
    moved = scene_hash() != before
    report.gate("helpers_change_nothing", not changed and moved, {"changed_by": changed, "hash_sees_a_nudge": moved})


smoke_main(main)
