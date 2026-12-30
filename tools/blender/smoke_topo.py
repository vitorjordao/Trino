# Smoke test of topo_check.py and of the named regions.
#
#   blender --background --factory-startup --python tools/blender/smoke_topo.py -- <out_dir>
#   (`cargo xtask blender smoke` runs it with the others)
#
# Gates: fixtures with ONE defect each, where the check of that defect speaks and no other
# does, beside sound ones where none does; 1, 2, 3 and 5 loops at a joint counted right on
# straight, bent and tapered limbs; regions and joints leave the exported bytes alone.
import os

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())

NEAR_JOINT = {1: [0.0], 2: [-0.03, 0.03], 3: [-0.04, 0.0, 0.04], 5: [-0.05, -0.025, 0.0, 0.025, 0.05]}


def torus(major=0.30, minor=0.06, segs=16, sides=8, center=(0, 0, 0.30)):
    """All quads, no pole, closed, even in X: nothing to report."""
    cx, cy, cz = center
    rings = []
    for i in range(segs):
        t = 2.0 * math.pi * (i + 0.5) / segs
        rings.append([(cx + (major + minor * math.cos(p)) * math.sin(t),
                       cy + (major + minor * math.cos(p)) * math.cos(t), cz + minor * math.sin(p))
                      for p in (2.0 * math.pi * j / sides for j in range(sides))])
    return tube(rings, close=True)


def cube(cuts, size=0.40):
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=size)
    if cuts:
        bmesh.ops.subdivide_edges(bm, edges=list(bm.edges), cuts=cuts, use_grid_fill=True)
    return bm


def merged(*bms):
    out = bmesh.new()
    for bm in bms:
        me = bpy.data.meshes.new("_merge")
        bm.to_mesh(me)
        bm.free()
        out.from_mesh(me)
        bpy.data.meshes.remove(me)
    return out


def mirror_of(faces, f):
    c = f.calc_center_median()
    return min(faces, key=lambda g: (g.calc_center_median() - Vector((-c.x, c.y, c.z))).length)


def main(out_dir, render, report):
    ns = load_tools(out_dir, "color_tools.py", "trino_export.py", "topo_check.py")
    region = ns["set_region"]
    caps = {"open_borders": {"cap_bot": 12, "cap_top": 12}}
    # A limb has few rings along the bones and many at the joint: that is no jump to report here.
    loose_density = {**caps, "density_max_ratio": 20.0}

    def limb_obj(loops, edit=None, paint=True, **shape):
        far = [0.24, 0.40]
        bm, joints = limb([-x for x in reversed(far)] + NEAR_JOINT[loops] + far, **shape)
        if edit:
            bm.edges.ensure_lookup_table()
            edit(bm)
        o = mesh_obj("Limb", bm)
        first = 2 * 12
        region(o, "cap_bot", range(12))
        region(o, "cap_top", range(len(o.data.polygons) - 12, len(o.data.polygons)))
        if paint:
            region(o, "elbow_l", range(first, len(o.data.polygons) - first))
        o["trino_joints"] = json.dumps(joints)
        return o

    # ---- one defect each ---------------------------------------------------
    def diaphragm():
        bm = torus(sides=4)
        bm.verts.ensure_lookup_table()
        for ring in (0, 15):
            bm.faces.new([bm.verts[ring * 4 + j] for j in range(4)])
        return mesh_obj("Fx", bm)

    def one_flipped():
        bm = torus()
        bm.faces.ensure_lookup_table()
        bm.faces[0].normal_flip()
        return mesh_obj("Fx", bm)

    def inside_out():
        bm = torus()
        bmesh.ops.reverse_faces(bm, faces=bm.faces)
        return mesh_obj("Fx", bm)

    def doubled():
        bm = torus()
        bmesh.ops.duplicate(bm, geom=list(bm.faces))
        return mesh_obj("Fx", bm)

    def flat_quad():
        # The middle quad of the top is squeezed onto a line; its rows are eased so that no
        # neighbour is twice another.
        bm = cube(4)
        for v in bm.verts:
            x, y = v.co.x, v.co.y
            if v.co.z > 0.199:
                if abs(x) < 0.05 and abs(abs(y) - 0.04) < 0.01:
                    v.co.x *= 1.03 if y < 0 else 0.97
                    v.co.y = 0.0
                elif abs(x) < 0.16 and abs(abs(y) - 0.04) < 0.01:
                    v.co.y = math.copysign(0.055, y)
                elif abs(x) < 0.16 and abs(abs(y) - 0.12) < 0.01:
                    v.co.y = math.copysign(0.105, y)
        return mesh_obj("Fx", bm)

    def hole():
        bm = torus()
        bm.faces.remove(min(bm.faces, key=lambda f: abs(f.calc_center_median().x) - f.calc_center_median().z))
        return mesh_obj("Fx", bm)

    def two_pieces():
        o = mesh_obj("Fx", merged(torus(), torus(0.18, 0.04, center=(0, 0, 0.60))))
        region(o, "ring", lambda c, n: c.z > 0.5)
        return o

    def stray_vertex():
        bm = torus()
        bm.verts.new((0, 0, 0.9))
        return mesh_obj("Fx", bm)

    def some_triangles():
        bm = cube(7)
        picked, used = [], set()
        for f in sorted(bm.faces, key=lambda f: [round(c, 4) for c in f.calc_center_median().zyx]):
            pair = (f, mirror_of(bm.faces, f))
            vs = {v for g in pair for v in g.verts}
            if f.calc_center_median().x > 0.06 and len(picked) < 14 and not vs & used \
                    and all(len(v.link_edges) == 4 for v in vs):
                picked += pair
                used |= vs
        bmesh.ops.triangulate(bm, faces=picked)
        return mesh_obj("Fx", bm)

    def star():
        # Two opposite corners of a quad become one vertex with six edges, on both sides.
        bm = torus()
        f = next(f for f in bm.faces if f.calc_center_median().x > 0.25 and f.calc_center_median().z > 0.31)
        for g in (f, mirror_of(bm.faces, f)):
            a = g.verts[0] if g is f else min(g.verts, key=lambda v: (v.co - mate).length)
            mate = Vector((-a.co.x, a.co.y, a.co.z))
            b = max(g.verts, key=lambda v: (v.co - a.co).length)
            bmesh.ops.pointmerge(bm, verts=[a, b], merge_co=0.5 * (a.co + b.co))
        return mesh_obj("Fx", bm)

    def corner_named(name):
        o = mesh_obj("Fx", cube(3))
        region(o, name, lambda c, n: c.x > 0.12 and c.y < -0.12 and c.z > 0.12)
        return o

    def turned_edges(at):
        # Two edges along the limb turned, mirrored: poles of 3 and 5, still all quads.
        def edit(bm):
            def lengthwise(side):
                spot = Vector((side * 0.053, 0.0, at))
                along = [e for e in bm.edges
                         if len(e.link_faces) == 2 and abs((e.verts[0].co - e.verts[1].co).z) > 0.01]
                return min(along, key=lambda e: ((e.verts[0].co + e.verts[1].co) / 2 - spot).length)
            for side in (1, -1):
                bmesh.ops.rotate_edges(bm, edges=[lengthwise(side)], use_ccw=side > 0)
        return edit

    def face_sheet(nose_from, nose_to):
        # Rings around a mouth, crossed by lines; the nose is a patch further out.
        k = 24
        bm = tube([[(r * math.cos(2 * math.pi * j / k), 0.0, r * math.sin(2 * math.pi * j / k)) for j in range(k)]
                   for r in (0.02 * 1.2 ** i for i in range(9))])
        o = mesh_obj("Fx", bm)
        region(o, "mouth", lambda c, n: c.length < 0.034)
        region(o, "nose", lambda c, n: 0.05 < c.length < 0.075
               and nose_from < math.degrees(math.atan2(c.z, c.x)) < nose_to)
        return o

    def ringless_eye():
        o = mesh_obj("Fx", torus())
        region(o, "eye_l", lambda c, n: 0.0 < c.x < 0.18 and c.y < -0.25 and c.z > 0.26)
        return o

    def stretched():
        z = [0.0, 0.05, 0.10, 0.45, 0.50]
        o = mesh_obj("Fx", limb([x - 0.25 for x in z], radius=0.06)[0])
        region(o, "cap_bot", range(12))
        region(o, "cap_top", range(36, 48))
        region(o, "long", range(24, 36))
        return o

    def nudged():
        bm = torus()
        max(bm.verts, key=lambda v: v.co.x).co.x += 0.001
        return mesh_obj("Fx", bm)

    def triangles(bm):
        bmesh.ops.triangulate(bm, faces=bm.faces)
        return bm

    def block_in_block():
        o = mesh_obj("Fx", merged(cube(0), cube(0, 0.10)))
        region(o, "inner", range(6, 12))
        return o

    def limb_part(z):
        # A part with an open end at `z`, child of a closed body whose top is at 0.2.
        body = mesh_obj("Body", triangles(cube(0)))
        ring = [(0.05, 0.05), (-0.05, 0.05), (-0.05, -0.05), (0.05, -0.05)]
        bm = tube([[(x, y, h) for x, y in ring] for h in (z, 0.6)])
        bm.verts.ensure_lookup_table()
        bm.faces.new([bm.verts[i] for i in range(4, 8)])
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
        o = mesh_obj("Fx", triangles(bm))
        o.parent = body
        bpy.context.view_layer.update()
        return o

    mouth = {"open_borders": {"mouth": 24, "mesh": 24}}
    fixtures = [
        # name, builder, profile, plan, the checks that must speak
        ("sound", lambda: mesh_obj("Fx", torus()), "bends", None, []),
        ("non_manifold", diaphragm, "bends", None, ["non_manifold"]),
        ("one_face_flipped", one_flipped, "bends", None, ["orientation"]),
        ("inside_out", inside_out, "bends", None, ["orientation"]),
        ("duplicates", doubled, "bends", None, ["duplicates"]),
        ("zero_area", flat_quad, "bends", None, ["zero_area"]),
        ("hole", hole, "bends", None, ["open_borders"]),
        ("planned_border", lambda: limb_obj(3), "bends", loose_density, []),
        ("border_of_another_count", lambda: limb_obj(3), "bends",
         {**loose_density, "open_borders": {"cap_bot": 10, "cap_top": 12}}, ["open_borders"]),
        ("planned_border_missing", lambda: mesh_obj("Fx", torus()), "bends", {"open_borders": {"wrist": 12}},
         ["open_borders"]),
        ("loose_piece", two_pieces, "bends", None, ["loose_pieces"]),
        ("named_loose_piece", two_pieces, "bends", {"loose_pieces": ["ring"]}, []),
        ("stray_vertex", stray_vertex, "bends", {"uneven": True}, ["loose_pieces"]),
        ("triangles", some_triangles, "bends", None, ["quads"]),
        ("too_many_poles", lambda: mesh_obj("Fx", cube(1)), "bends", None, ["poles_ratio"]),
        ("six_edges", star, "bends", None, ["poles_high_valence"]),
        ("pole_on_the_lips", lambda: corner_named("upper_lip"), "bends", None, ["poles_forbidden"]),
        ("pole_on_an_eyelid", lambda: corner_named("eyelid_upper"), "bends", None, ["poles_forbidden"]),
        ("pole_on_a_clip", lambda: corner_named("belt_clip"), "bends", None, []),
        ("pole_on_a_bend", lambda: limb_obj(5, turned_edges(0.0375), paint=False), "bends", loose_density,
         ["poles_forbidden"]),
        ("pole_away_from_it", lambda: limb_obj(3, turned_edges(0.32), paint=False), "bends", loose_density, []),
        ("one_loop", lambda: limb_obj(1), "bends", loose_density, ["joint_loops"]),
        ("eye_without_ring", ringless_eye, "bends", None, ["face_loops"]),
        ("mouth_and_nose", lambda: face_sheet(30, 60), "bends", mouth, []),
        ("no_line_to_the_nose", lambda: face_sheet(80, 100), "bends", mouth, ["face_loops"]),
        ("density", stretched, "bends", caps, ["density"]),
        ("marked_density", stretched, "bends", {**caps, "density_borders": ["long"]}, []),
        ("uneven", nudged, "bends", None, ["symmetry"]),
        ("marked_uneven", nudged, "bends", {"uneven": True}, []),
        ("rigid_sound", lambda: mesh_obj("Fx", triangles(cube(0))), "rigid", None, []),
        ("rigid_buried", block_in_block, "rigid", {"loose_pieces": ["inner"]}, ["buried_faces"]),
        ("rigid_end_in_parent", lambda: limb_part(0.1), "rigid", None, []),
        ("rigid_end_seen", lambda: limb_part(0.3), "rigid", None, ["open_borders"]),
        ("prop_of_anything", lambda: mesh_obj("Fx", triangles(cube(1))), "prop", None, []),
        ("prop_hole", hole, "prop", None, ["open_borders"]),
        ("prop_loose", two_pieces, "prop", None, ["loose_pieces"]),
        ("prop_doubled", doubled, "prop", None, ["duplicates"]),
    ]
    wrong, heard, said = {}, set(), {}
    for name, build, profile, plan, want in fixtures:
        o = build()
        before = scene_hash()
        res = ns["topo_check"](o, profile, plan)
        json.dumps(res, allow_nan=False)
        got = sorted({e["check"] for e in res["errors"]})
        said[name] = [e["message"] for e in res["errors"]]
        heard |= set(want)
        if got != sorted(want) or res["ok"] != (not want) or scene_hash() != before:
            wrong[name] = {"wanted": want, "said": said[name], "changed_scene": scene_hash() != before}
        clear_scene()
    every = {"non_manifold", "orientation", "duplicates", "zero_area", "open_borders", "loose_pieces", "quads",
             "poles_ratio", "poles_high_valence", "poles_forbidden", "joint_loops", "face_loops", "density",
             "symmetry", "buried_faces"}
    message = said["one_loop"] == ["elbow_l: 1 closed loop, needs 3"]
    report.gate("topo_one_defect_each", not wrong and heard == every and message,
                wrong or {"fixtures": len(fixtures), "never_heard": sorted(every - heard), "message": said["one_loop"]})

    # ---- loops at a joint ----------------------------------------------------
    counts, bad = {}, {}
    shapes = {"straight": {}, "bent 35": {"bend_deg": 35}, "bent 90": {"bend_deg": 90}, "tapered": {"taper": 0.06},
              "tapered, bent 60": {"taper": 0.06, "bend_deg": 60}}
    for shape, kw in shapes.items():
        for n in NEAR_JOINT:
            for paint in (True, False):
                for alone in (False, True):  # with and without the upper bone's joint
                    o = limb_obj(n, paint=paint, **kw)
                    if alone:
                        o["trino_joints"] = json.dumps({"elbow_l": json.loads(o["trino_joints"])["elbow_l"]})
                    got = ns["topo_check"](o, "bends", loose_density)["numbers"]["joint_loops"]["elbow_l"]
                    counts.setdefault(shape, set()).add(got)
                    if got != n:
                        bad[f"{shape}, {n} loops, painted={paint}, alone={alone}"] = got
                    clear_scene()
    report.gate("loops_at_a_joint", not bad, bad or {k: sorted(v) for k, v in counts.items()})

    spacing = {}
    folds = {"even": {}, "inner": {"pinch": 0.6}, "bent": {"bend_deg": 60},
             "bent, outer": {"bend_deg": 20, "pinch": 2.5}}
    for name, kw in folds.items():
        res = ns["topo_check"](limb_obj(3, **kw), "bends", loose_density)
        spacing[name] = [w["message"].split(";")[0] for w in res["warnings"]]
        clear_scene()
    report.checks("loops_closer_on_the_inner_side", {
        "even": (spacing["even"], ["elbow_l: 3 loops are evenly spaced"], None),
        "inner": (spacing["inner"], [], None),
        "bent": (spacing["bent"], [], None),
        "bent, outer": (spacing["bent, outer"], ["elbow_l: 3 loops are closer on the outer bend side"], None),
    })

    # ---- regions stay in Blender ------------------------------------------------
    o = mesh_obj("Reg", cube(1))
    P = ns["Painter"]("Reg")
    P.fill((180, 140, 100))
    P.commit()
    files = [os.path.join(out_dir, f"reg_{k}.glb") for k in ("plain", "tagged")]
    ns["export_glb"](["Reg"], files[0], animations=False)
    region(o, "elbow_l", lambda c, n: c.z > 0.0)
    region(o, "forearm", lambda c, n: c.z <= 0.0)
    region(o, "elbow_l", [0])
    o["trino_joints"] = json.dumps({"elbow_l": {"head": [0, 0, 0], "tail": [0, 0, 0.2], "kind": "bend"}})
    ns["export_glb"](["Reg"], files[1], animations=False)
    data = [open(p, "rb").read() for p in files]
    rep = ns["inspect"](files[1])
    counted = ns["regions"]("Reg")
    report.gate("regions_never_reach_the_bake",
                data[0] == data[1] and rep.get("ok") and rep.get("triangles") == 48 and sum(counted.values()) == 24
                and all(len(ns["region_faces"]("Reg", k)) == v for k, v in counted.items()),
                {"same_glb": data[0] == data[1], "regions": counted, "inspect": rep.get("ok"),
                 "error": rep.get("error")})


smoke_main(main)
