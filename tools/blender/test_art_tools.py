# Automated tests for Trino's character art Blender tools (issues #394, #397, #398):
#   body_tools.py, hair_tools.py, cloth_tools.py, face_tools.py.
#
#   blender --background --factory-startup --python tools/blender/test_art_tools.py -- [case...]
#
# Cases: body, hair, cloth, face (default: all).
# Each case runs in a clean scene, prints `ART_TEST <case> ok|FAIL <why>`,
# and the script exits 1 on any failure.
import bmesh
import bpy
import copy
import json
import math
import os
import sys
import tempfile
import traceback
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def clear_scene():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for col in (
        bpy.data.meshes,
        bpy.data.materials,
        bpy.data.armatures,
        bpy.data.cameras,
        bpy.data.lights,
        bpy.data.actions,
    ):
        for item in list(col):
            if item.users == 0:
                col.remove(item)


def load_ns(*files):
    ns = {"__name__": "trino_tools", "REPO": REPO, "SCRATCH": tempfile.gettempdir()}
    for f in files:
        path = os.path.join(REPO, "tools", "blender", f)
        exec(open(path, encoding="utf-8").read(), ns)
    return ns


def unmatched_symmetry(pts, eps=2e-4):
    """Count vertices with no mirror twin across X = 0."""
    grid = {}
    for p in pts:
        grid.setdefault(tuple(round(c / eps) for c in p), 1)
    near = [(i, j, k) for i in (-1, 0, 1) for j in (-1, 0, 1) for k in (-1, 0, 1)]
    out = 0
    for x, y, z in pts:
        a = tuple(round(c / eps) for c in (-x, y, z))
        if not any((a[0] + i, a[1] + j, a[2] + k) in grid for i, j, k in near):
            out += 1
    return out


def open_border_loops(obj):
    """Lengths of each connected boundary edge loop on an object."""
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    adj = {}
    for e in bm.edges:
        if e.is_boundary:
            a, b = e.verts[0].index, e.verts[1].index
            adj.setdefault(a, []).append(b)
            adj.setdefault(b, []).append(a)
    bm.free()
    seen = set()
    loops = []
    for start in sorted(adj):
        if start in seen:
            continue
        comp = set()
        stack = [start]
        while stack:
            v = stack.pop()
            if v in comp:
                continue
            comp.add(v)
            stack.extend(adj[v])
        seen |= comp
        loops.append(len(comp))
    return sorted(loops)


def check_weights(obj, max_joints=4, tol=1e-3):
    """Verify every vertex has 1..=max_joints weights summing to 1."""
    bad_count = 0
    bad_sum = 0
    for v in obj.data.vertices:
        ws = [g.weight for g in v.groups if g.weight > 1e-6]
        if not (1 <= len(ws) <= max_joints):
            bad_count += 1
        if abs(sum(ws) - 1.0) > tol:
            bad_sum += 1
    return bad_count, bad_sum


def is_inside_mesh(tree, p):
    """Odd-even ray parity with 3 skewed rays (robust at creases and edges)."""
    ins = 0
    for d in (
        Vector((1.0, 0.137, 0.073)).normalized(),
        Vector((-0.231, 1.0, 0.193)).normalized(),
        Vector((0.113, -0.317, 1.0)).normalized(),
    ):
        o = Vector(p)
        hits = 0
        while True:
            h = tree.ray_cast(o, d)
            if h[0] is None:
                break
            hits += 1
            o = h[0] + d * 1e-4
        ins += hits % 2 == 1
    return ins >= 2


def mesh_bytes(obj):
    me = obj.data
    co = np.empty(len(me.vertices) * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    polys = [tuple(p.vertices) for p in me.polygons]
    reg = np.zeros(len(me.polygons), dtype=np.int32)
    if "region" in me.attributes:
        me.attributes["region"].data.foreach_get("value", reg)
    return co.tobytes(), polys, reg.tobytes(), obj.get("trino_regions", "")


# ---- case: body -------------------------------------------------------------
def case_body():
    ns = load_ns("body_tools.py", "trino_export.py")
    tris_range = {"full": (5000, 7000), "low": (900, 1300)}
    must_regions = {
        "full": (
            "pelvis", "waist", "chest", "shoulder", "crotch", "neck", "jaw", "face", "scalp",
            "socket_l", "lid_l", "eyeball_l", "lid_r", "eyeball_r", "lips", "mouth_ring", "mouth_bag",
            "ear_l", "ear_r", "upper_arm_l", "elbow_l", "forearm_l", "wrist_r",
            "palm_l", "web_l", "thumb_l", "index_l", "middle_l", "ring_l", "little_l",
            "thigh_l", "knee_r", "shin_l", "ankle_l", "heel_l", "foot_l", "ball_l", "toes_l",
        ),
        "low": (
            "pelvis", "chest", "shoulder", "crotch", "jaw", "face", "scalp",
            "upper_arm_l", "elbow_l", "forearm_l", "wrist_r", "palm_l", "fingers_l", "thumb_l",
            "thigh_l", "knee_r", "shin_l", "ankle_l", "heel_l", "foot_l", "ball_l", "toes_l",
        ),
    }

    summary = {}
    for tier in ("full", "low"):
        lo, hi = tris_range[tier]
        borders = ns["BORDERS"][tier]
        for build in ns["BUILDS"]:
            clear_scene()
            t = ns["proportions"](build)
            q, J = ns["body_quads"](t, tier)
            # Check border ring counts stored by body_quads and _torso match BORDERS contract.
            expect_rings = {
                "neck": borders["neck"],
                "wrist_l": borders["wrist"],
                "wrist_r": borders["wrist"],
                "ankle_l": borders["ankle"],
                "ankle_r": borders["ankle"],
            }
            for k, want_n in expect_rings.items():
                got_n = len(q.borders[k])
                assert got_n == want_n, f"{build}/{tier} border {k}: got {got_n}, want {want_n}"
            tq = ns["Quads"]()
            arms, legs, neck = ns["_torso"](tq, t, tier)
            for s in (1, -1):
                assert len(arms[s]) == borders["shoulder"], (
                    f"{build}/{tier} shoulder border {len(arms[s])} != {borders['shoulder']}"
                )
                assert len(legs[s]) == borders["hip"], (
                    f"{build}/{tier} hip border {len(legs[s])} != {borders['hip']}"
                )
            assert len(neck) == borders["neck"], (
                f"{build}/{tier} neck border {len(neck)} != {borders['neck']}"
            )
            o = q.object("body", J)
            qr = ns["quad_report"](o)
            assert qr["quads"] == qr["faces"] and qr["faces"] > 0, (
                f"{build}/{tier} not 100% quads: {qr['quads']}/{qr['faces']}"
            )
            assert qr["open_edges"] == 0, f"{build}/{tier} open_edges={qr['open_edges']}"
            assert qr["bad_edges"] == 0, f"{build}/{tier} bad_edges={qr['bad_edges']}"
            want_islands = 3 if tier == "full" else 1
            assert qr["islands"] == want_islands, f"{build}/{tier} islands={qr['islands']} != {want_islands}"
            vals = qr["valences"]
            assert min(vals) >= 3, f"{build}/{tier} valence < 3: {vals}"
            max_v = 6 if tier == "full" else 5
            assert max(vals) <= max_v, f"{build}/{tier} valence > {max_v}: {vals}"
            if tier == "full":
                assert vals.get(6, 0) <= 4, f"{build}/{tier} unexpected 6-poles: {vals}"
            val4_share = vals.get(4, 0) / qr["verts"]
            assert val4_share >= 0.90, f"{build}/{tier} valence-4 share {val4_share:.3f} < 0.90"
            assert lo <= qr["tris"] <= hi, f"{build}/{tier} tris={qr['tris']} outside {lo}..{hi}"
            pts = [tuple(v.co) for v in o.data.vertices]
            bad_sym = unmatched_symmetry(pts)
            assert bad_sym == 0, f"{build}/{tier} mirror mismatch: {bad_sym} vertices"
            names = json.loads(o["trino_regions"])
            reg_vals = np.zeros(len(o.data.polygons), dtype=np.int32)
            o.data.attributes["region"].data.foreach_get("value", reg_vals)
            present = {names[int(i)] for i in np.unique(reg_vals)}
            missing = [r for r in must_regions[tier] if r not in present]
            assert not missing, f"{build}/{tier} missing regions: {missing}"
            summary[f"{tier}_tris"] = qr["tris"]

        # Verify standalone parts have open borders matching BORDERS[tier].
        clear_scene()
        t = ns["proportions"]("adult")
        part_borders = {
            "hand": sorted([borders["wrist"]]),
            "leg": sorted([borders["hip"], borders["ankle"]]),
            "foot": sorted([borders["ankle"]]),
            "head": sorted([borders["neck"]]),
        }
        for pname, want in part_borders.items():
            po = ns["part"](pname, t, tier)
            got = open_border_loops(po)
            assert got == want, f"part {pname}/{tier} borders {got} != {want}"

    # N64 rigid parts across every build.
    for build in ns["BUILDS"]:
        clear_scene()
        parts = ns["body_parts"](ns["proportions"](build))
        assert len(parts) == 15, f"parts/{build}: expected 15 pieces, got {len(parts)}"
        assert all(o.get("trino_joint") for o in parts), f"parts/{build}: missing trino_joint"
        total_tris = sum(sum(len(p.vertices) - 2 for p in o.data.polygons) for o in parts)
        assert total_tris <= 350, f"parts/{build}: {total_tris} tris > 350"
        summary["parts_tris"] = total_tris

    # Determinism: same call twice gives identical mesh and .glb bytes.
    with tempfile.TemporaryDirectory(prefix="trino_art_body_") as td:
        clear_scene()
        o1 = ns["body"](ns["proportions"]("child"), tier="full")
        b1 = mesh_bytes(o1)
        p1 = os.path.join(td, "a.glb")
        ns["export_glb"]([o1.name], p1)
        glb1 = open(p1, "rb").read()

        clear_scene()
        o2 = ns["body"](ns["proportions"]("child"), tier="full")
        b2 = mesh_bytes(o2)
        p2 = os.path.join(td, "b.glb")
        ns["export_glb"]([o2.name], p2)
        glb2 = open(p2, "rb").read()

        assert b1 == b2, "body() mesh bytes differ between two runs"
        assert glb1 == glb2 and len(glb1) > 0, f"body() .glb bytes differ ({len(glb1)} vs {len(glb2)})"

    return (
        f"builds={len(ns['BUILDS'])} full={summary['full_tris']}t "
        f"low={summary['low_tris']}t parts={summary['parts_tris']}t deterministic_glb={len(glb1)}B"
    )


# ---- case: hair -------------------------------------------------------------
def case_hair():
    ns = load_ns("body_tools.py", "hair_tools.py")
    counts = {}
    for style in ns["STYLES"]:
        cases = (
            ("full", "full", "locks"),
            ("full", "full", "cards"),
            ("low", "low", "locks"),
            ("parts", "full", "locks"),
        )
        for tier, head_tier, kind in cases:
            clear_scene()
            t = ns["proportions"]("adult")
            b = ns["body"](t, head_tier)
            h = ns["hair"](b, t, style, tier=tier, seed=1, kind=kind)
            chk = ns["hair_check"](h, b, t)
            assert chk["ok"] and not chk["findings"], (
                f"hair {style}/{tier}/{kind} failed hair_check: {chk}"
            )
            counts[f"{style}_{tier}_{kind}"] = chk["numbers"]["triangles"]

    # Determinism: same seed gives identical vertices.
    clear_scene()
    t = ns["proportions"]("adult")
    b1 = ns["body"](t, "full")
    h1 = ns["hair"](b1, t, "short", tier="full", seed=7, kind="cards")
    bytes1 = mesh_bytes(h1)
    clear_scene()
    b2 = ns["body"](t, "full")
    h2 = ns["hair"](b2, t, "short", tier="full", seed=7, kind="cards")
    bytes2 = mesh_bytes(h2)
    assert bytes1 == bytes2, "hair() with same seed is not deterministic"

    # Planted hole: remove the upper back row of roots and the cap under it -> must be found.
    clear_scene()
    t = ns["proportions"]("adult")
    b = ns["body"](t, "full")
    holed_style = copy.deepcopy(ns["STYLES"]["short"])
    holed_style["back"]["roots"] = holed_style["back"]["roots"][:1]
    h = ns["hair"](b, t, holed_style, tier="full", seed=1, kind="locks")
    s = ns["_Skull"](b, t)
    names = json.loads(h["trino_regions"])
    bm = bmesh.new()
    bm.from_mesh(h.data)
    bm.faces.ensure_lookup_table()
    reg_attr = h.data.attributes["region"].data
    kill = []
    for i, f in enumerate(bm.faces):
        if names[reg_attr[i].value] != "scalp_cap":
            continue
        c = np.mean([tuple(v.co) for v in f.verts], axis=0)
        d = c - s.center
        az = abs(math.degrees(math.atan2(d[0], -d[1])))
        el = math.degrees(math.asin(d[2] / (np.linalg.norm(d) + 1e-9)))
        if az > 100 and el > 40:
            kill.append(f)
    assert kill, "test setup failed to find scalp_cap faces in back upper row"
    bmesh.ops.delete(bm, geom=kill, context="FACES")
    bm.to_mesh(h.data)
    bm.free()
    hole_chk = ns["hair_check"](h, b, t)
    assert not hole_chk["ok"] and hole_chk["numbers"]["skin_seen"] > 0, (
        f"hair_check missed planted hole: {hole_chk}"
    )

    # lock_joints + hair_weights: weights sum to 1 and <= 4 per vertex.
    clear_scene()
    t = ns["proportions"]("adult")
    b = ns["body"](t, "full")
    style_loose = copy.deepcopy(ns["STYLES"]["short"])
    style_loose["loose"] = [
        {"root": (8, 82), "through": [(0.10, 0.36, 0.45), (0.21, 0.47, 0.31), (0.26, 0.46, 0.13)], "width": 0.13},
        {"root": (-150, 30), "through": [(-0.27, -0.44, 0.02), (-0.30, -0.47, -0.16), (-0.25, -0.48, -0.33)], "width": 0.13},
    ]
    hl = ns["hair"](b, t, style_loose, tier="full", seed=1, kind="locks")
    J = ns["lock_joints"](hl, links=2)
    assert len(J) == 4, f"expected 4 lock joints, got {len(J)}"
    ns["hair_weights"](hl, J)
    bad_cnt, bad_sum = check_weights(hl, max_joints=4)
    assert bad_cnt == 0 and bad_sum == 0, (
        f"hair_weights invalid: bad_count={bad_cnt} bad_sum={bad_sum}"
    )
    lock_groups = [g.name for g in hl.vertex_groups if g.name.startswith("hair_lock_")]
    assert len(lock_groups) == 4, f"expected 4 hair_lock groups, got {lock_groups}"

    return (
        f"styles={len(ns['STYLES'])} hole_rays={hole_chk['numbers']['skin_seen']} "
        f"lock_joints={len(J)} short_full={counts['short_full_locks']}t/{counts['short_full_cards']}t"
    )


# ---- case: cloth ------------------------------------------------------------
def case_cloth():
    ns = load_ns("body_tools.py", "rig_tools.py", "humanoid_clips.py", "cloth_tools.py", "qa_render.py")
    clear_scene()
    t = ns["proportions"]("adult")
    b = ns["body"](t, "full")

    shirt = ns["garment"](b, ["chest", "waist", "shoulder", "upper_arm"], 0.006, name="shirt")
    ct = ns["coat"](b, t, length=0.55, collar=0.04, open_front=2, name="coat")
    sk = ns["skirt"](b, t, name="skirt")
    st_open = ns["strap"](
        [(math.sin(a) * 0.2, -math.cos(a) * 0.2, t["landmarks"]["waist"][2]) for a in np.linspace(-1.0, 1.0, 12)],
        b,
        closed=False,
        name="strap_open",
    )
    st_closed = ns["strap"](
        [(math.sin(a) * 0.2, -math.cos(a) * 0.2, t["landmarks"]["waist"][2]) for a in np.linspace(0.0, 2 * math.pi, 16, endpoint=False)],
        b,
        closed=True,
        name="strap_closed",
    )
    btn = ns["button"]([0.0, -0.15, 1.2], [0.0, -1.0, 0.0], name="button")
    tr = ns["trim"](ct, "front_l", name="trim")

    # 1. Open shells' normals look outward (compared with the body under them).
    bco, bfaces, breg, _ = ns["_read"](b)
    by_region = {}
    for fi, (f, r) in enumerate(zip(bfaces, breg)):
        by_region.setdefault(r, []).append(f)
    region_trees = {
        r: BVHTree.FromPolygons([Vector(c) for c in bco], fs)
        for r, fs in by_region.items()
    }
    full_btree = BVHTree.FromPolygons([Vector(c) for c in bco], bfaces)

    for obj in (shirt, ct, sk):
        # Every shared edge in the shell must have consistent face winding (no flipped faces).
        bm = bmesh.new()
        bm.from_mesh(obj.data)
        flipped_edges = 0
        for e in bm.edges:
            if len(e.link_faces) == 2:
                f0, f1 = e.link_faces
                v0, v1 = e.verts[0], e.verts[1]
                # Consistent orientation traverses a shared edge in opposite directions.
                def edge_dir(face):
                    vs = list(face.verts)
                    for k in range(len(vs)):
                        if vs[k] == v0 and vs[(k + 1) % len(vs)] == v1:
                            return 1
                        if vs[k] == v1 and vs[(k + 1) % len(vs)] == v0:
                            return -1
                    return 0
                if edge_dir(f0) == edge_dir(f1):
                    flipped_edges += 1
        bm.free()
        assert flipped_edges == 0, f"{obj.name} has {flipped_edges} inconsistently wound edges"

        co, faces, reg, _ = ns["_read"](obj)
        tail_pts = [co[i] for f, r in zip(faces, reg) if r.endswith("_tail") for i in f]
        tail_mid = np.mean(tail_pts, axis=0) if tail_pts else None
        bad_tail = 0
        tail_checked = 0
        dots_upper = []
        for p, r in zip(obj.data.polygons, reg):
            if r == "hem" or r.endswith(("_collar", "_collar_edge")):
                continue
            cent = co[list(p.vertices)].mean(0)
            n = np.array(p.normal)
            if r.endswith("_tail"):
                rad = cent[:2] - tail_mid[:2]
                tail_checked += 1
                if np.dot(n[:2], rad) <= 0:
                    bad_tail += 1
            elif r.endswith("_lining"):
                rad = cent[:2] - tail_mid[:2]
                tail_checked += 1
                if np.dot(n[:2], rad) >= 0:
                    bad_tail += 1
            else:
                tree = region_trees.get(r, full_btree)
                _, bn, _, _ = tree.find_nearest(Vector(cent))
                dots_upper.append(float(np.dot(n, np.array(bn))))
        assert bad_tail == 0, f"{obj.name} tail/lining normals: {bad_tail}/{tail_checked} inverted"
        # An inverted shell has dots_upper mean ~ -1; an outward shell has > 97% positive
        # (a tight armpit fold can sit closer to the opposite side of the same region).
        assert dots_upper, f"{obj.name} has no upper faces to check"
        pos_share = sum(d > 0 for d in dots_upper) / len(dots_upper)
        assert pos_share >= 0.97, (
            f"{obj.name} outward normals share {pos_share:.3f} < 0.97 (mean dot {np.mean(dots_upper):.2f})"
        )

    # Closed pieces (strap, button, trim): positive signed volume (outward normals).
    for obj in (st_open, st_closed, btn, tr):
        bm = bmesh.new()
        bm.from_mesh(obj.data)
        vol = bm.calc_volume(signed=True)
        bm.free()
        if obj is btn:
            # button is open at its base (no bottom cap): check top cap faces +normal (0, -1, 0).
            top_dots = [np.dot(np.array(p.normal), [0.0, -1.0, 0.0]) for p in obj.data.polygons if len(p.vertices) > 4]
            assert top_dots and all(d > 0.99 for d in top_dots), f"button cap normal inverted: {top_dots}"
        else:
            assert vol > 0, f"{obj.name} signed volume {vol:.6e} <= 0 (inverted)"

    # 2. Clearance at rest passes, and a planted dent makes it fail.
    for obj in (shirt, ct, sk):
        cl = ns["clearance"](obj, b)
        assert cl["inside"] == 0 and cl["cm"] > 0.0, f"{obj.name} rest clearance failed: {cl}"

    saved_co = shirt.data.vertices[0].co.copy()
    hit, bn, _, _ = full_btree.find_nearest(saved_co)
    shirt.data.vertices[0].co = hit - bn * 0.03
    shirt.data.update()
    dent_cl = ns["clearance"](shirt, b)
    shirt.data.vertices[0].co = saved_co
    shirt.data.update()
    assert dent_cl["inside"] > 0 and dent_cl["cm"] < 0.0, f"clearance missed planted dent: {dent_cl}"

    # 3. hide_under removes only faces that no ray from outside sees.
    b_copy = b.copy()
    b_copy.data = b.data.copy()
    bpy.context.scene.collection.objects.link(b_copy)
    before_co, before_faces, _, before_nrm = ns["_read"](b_copy)
    before_centers = {
        tuple(np.round(before_co[list(f)].mean(0), 5)): idx
        for idx, f in enumerate(before_faces)
    }
    removed = ns["hide_under"](b_copy, [shirt, ct])
    assert removed > 0, "hide_under removed 0 faces under shirt + coat"
    after_co, after_faces, _, _ = ns["_read"](b_copy)
    assert len(after_faces) == len(before_faces) - removed
    after_centers = {tuple(np.round(after_co[list(f)].mean(0), 5)) for f in after_faces}
    gone_indices = [idx for key, idx in before_centers.items() if key not in after_centers]
    assert len(gone_indices) == removed

    # Cast outward rays from every removed face: a face is visible from outside only if a ray
    # leaves it without hitting either a garment or another part of the body.
    g_trees = []
    for g_obj in (shirt, ct):
        gc, gf, _, _ = ns["_read"](g_obj)
        g_trees.append(BVHTree.FromPolygons([Vector(p) for p in gc], gf))
    exposed = 0
    for idx in gone_indices:
        f = before_faces[idx]
        pts = before_co[list(f)]
        c = pts.mean(0)
        n = before_nrm[list(f)].mean(0)
        n /= np.linalg.norm(n) + 1e-9
        u = pts[0] - c
        u /= np.linalg.norm(u) + 1e-9
        v = np.cross(n, u)
        dirs = [n] + [(n + 0.5 * (u * a + v * b_)) / math.sqrt(1.25) for a, b_ in ((1, 0), (-1, 0), (0, 1), (0, -1))]
        for d in dirs:
            origin = Vector(c + n * 1e-4)
            ray_d = Vector(d)
            blocked_by_garment = any(tr_g.ray_cast(origin, ray_d)[0] is not None for tr_g in g_trees)
            blocked_by_body = full_btree.ray_cast(origin, ray_d)[0] is not None
            if not blocked_by_garment and not blocked_by_body:
                exposed += 1
    assert exposed == 0, f"hide_under removed visible skin: {exposed} outward rays escaped unobstructed"

    # 3b. Pixel-by-pixel equality before and after hide_under across 10 views (#398):
    #     - default keep=1 in flat object-color Workbench (exact silhouette/visibility),
    #     - keep=2 in smooth-lit studio Workbench (preserves smooth boundary normals too),
    #     - negative check: deleting visible skin breaks pixel equality.
    hide_others = [o for o in bpy.data.objects if o not in (b, shirt, ct)]
    for o in hide_others:
        o.hide_render = True
    sc = bpy.context.scene
    sc.render.engine = "BLENDER_WORKBENCH"
    sc.display.shading.show_shadows = False
    sc.display.shading.show_cavity = False
    sc.display.render_aa = "OFF"
    b.color = (0.90, 0.55, 0.42, 1.0)
    shirt.color = (0.85, 0.82, 0.72, 1.0)
    ct.color = (0.20, 0.32, 0.40, 1.0)
    views = [(az, 8) for az in range(0, 360, 45)] + [(0, 35), (180, -15)]
    with tempfile.TemporaryDirectory(prefix="trino_hide_under_") as td:
        def render_views(tag, light_mode, color_type):
            sc.display.shading.light = light_mode
            sc.display.shading.color_type = color_type
            return [
                ns["shot"](os.path.join(td, f"{tag}_{vi}.png"), az, el, (0, 0, 1.1), 1.4, res=256).copy()
                for vi, (az, el) in enumerate(views)
            ]

        flat_before = render_views("fb", "FLAT", "OBJECT")
        studio_before = render_views("sb", "STUDIO", "OBJECT")

        # keep=1 (already run on b_copy): zero differing pixels in flat visibility across all 10 views.
        b.hide_render = True
        b_copy.hide_render = False
        b_copy.color = b.color
        flat_after = render_views("fa", "FLAT", "OBJECT")
        for vi, (a_img, b_img) in enumerate(zip(flat_before, flat_after)):
            diff_px = int(np.any(a_img != b_img, axis=-1).sum())
            assert diff_px == 0, f"hide_under(keep=1) changed {diff_px} pixels in flat view {views[vi]}"
        b_copy.hide_render = True

        # keep=2: zero differing pixels even with smooth-lit studio shading across all 10 views.
        b_copy2 = b.copy()
        b_copy2.data = b.data.copy()
        b_copy2.color = b.color
        b_copy2.hide_render = False
        bpy.context.scene.collection.objects.link(b_copy2)
        removed_k2 = ns["hide_under"](b_copy2, [shirt, ct], keep=2)
        assert removed_k2 > 0, "hide_under(keep=2) removed 0 faces"
        studio_after = render_views("sa", "STUDIO", "OBJECT")
        for vi, (a_img, b_img) in enumerate(zip(studio_before, studio_after)):
            diff_px = int(np.any(a_img != b_img, axis=-1).sum())
            assert diff_px == 0, f"hide_under(keep=2) changed {diff_px} pixels in studio view {views[vi]}"

        # Honest negative check: removing a visible face must break pixel equality.
        bm_bad = bmesh.new()
        bm_bad.from_mesh(b_copy2.data)
        bm_bad.faces.ensure_lookup_table()
        vis_faces = [
            f for f in bm_bad.faces
            if f.calc_center_median().z > 1.52 and f.calc_center_median().y < -0.04
        ]
        assert len(vis_faces) >= 6, "test setup found too few front-facing head faces"
        bmesh.ops.delete(bm_bad, geom=vis_faces[:12], context="FACES")
        bm_bad.to_mesh(b_copy2.data)
        bm_bad.free()
        bad_img = ns["shot"](os.path.join(td, "bad.png"), 0, 8, (0, 0, 1.1), 1.4, res=256)
        bad_px = int(np.any(studio_before[0] != bad_img, axis=-1).sum())
        assert bad_px > 50, f"pixel check missed planted visible deletion ({bad_px} px)"

        bpy.data.objects.remove(b_copy2, do_unlink=True)
        b.hide_render = False
        for o in hide_others:
            o.hide_render = False
    bpy.data.objects.remove(b_copy, do_unlink=True)

    # 4. Weights (wear, copy_weights, tail_weights, rigid, joined) <= 4 and sum to 1.
    arm = ns["humanoid"](b, "full", helpers=True, name="rig")
    J_coat = ns["tail_joints"](ct, chains=6, links=3)
    ns["add_joints"](arm, J_coat)
    ns["wear"](shirt, b)
    ns["wear"](ct, b, J_coat)
    ns["copy_weights"](tr, ct)
    ns["rigid"](btn, "chest")
    for obj in (shirt, ct, tr, btn):
        bc, bs = check_weights(obj, max_joints=4)
        assert bc == 0 and bs == 0, f"{obj.name} weights invalid: bad_count={bc} bad_sum={bs}"
    merged = ns["joined"]([b, shirt, ct, tr, btn], "dressed", 4)
    bc, bs = check_weights(merged, max_joints=4)
    assert bc == 0 and bs == 0, f"joined weights invalid: bad_count={bc} bad_sum={bs}"
    bpy.data.objects.remove(merged, do_unlink=True)

    # 5. tail_follow on `run`: <= 1.5 cm inside posed legs on any 3rd frame, and loop closed.
    ct.parent = arm
    ct.modifiers.new("Armature", "ARMATURE").object = arm
    acts = ns["build_clips"](arm, ("run",))
    swing = ns["tail_follow"](arm, acts["run"], J_coat, t)
    f0, f1 = (int(round(x)) for x in acts["run"].frame_range)
    co0, faces0, reg0, _ = ns["_read"](ct)
    tail_ids = sorted({i for f, r in zip(faces0, reg0) if r.endswith("_tail") for i in f})
    leg_stems = {"pelvis", "crotch", "thigh", "knee", "shin"}

    worst_leg_cm = 999.0
    worst_leg_frame = -1
    for fr in range(f0, f1 + 1, 3):
        bpy.context.scene.frame_set(fr)
        dg = bpy.context.evaluated_depsgraph_get()
        eb, ec = b.evaluated_get(dg), ct.evaluated_get(dg)
        co_b, faces_b, reg_b, _ = ns["_read"](eb)
        tree = BVHTree.FromPolygons([eb.matrix_world @ Vector(v) for v in co_b], faces_b)
        for i in tail_ids:
            p = ec.matrix_world @ ec.data.vertices[i].co
            _, _, idx, d = tree.find_nearest(p)
            if ns["_stem"](reg_b[idx]) not in leg_stems:
                continue
            ins = is_inside_mesh(tree, p)
            sd_cm = (-d if ins else d) * 100.0
            if sd_cm < worst_leg_cm:
                worst_leg_cm = sd_cm
                worst_leg_frame = fr

    # Verify loop closure: first key == last key for every tail joint.
    bpy.context.scene.frame_set(f0)
    first_q = {n: arm.pose.bones[n].rotation_quaternion.copy() for n in J_coat}
    bpy.context.scene.frame_set(f1)
    max_q_diff = 0.0
    for n in J_coat:
        q0 = first_q[n]
        q1 = arm.pose.bones[n].rotation_quaternion
        diff = min((q0 - q1).magnitude, (q0 + q1).magnitude)
        max_q_diff = max(max_q_diff, diff)
    assert max_q_diff < 1e-4, f"tail_follow run loop not closed: max quat diff {max_q_diff:.5f}"
    assert worst_leg_cm >= -1.5, (
        f"tail_follow run tail inside legs by {-worst_leg_cm:.2f} cm at frame {worst_leg_frame} (> 1.5 cm)"
    )

    return (
        f"dent_cm={dent_cl['cm']} hide_under={removed} "
        f"run_tail_leg_cm={worst_leg_cm:+.2f}@{worst_leg_frame} swing={swing} loop_diff={max_q_diff:.1e}"
    )


# ---- case: face -------------------------------------------------------------
def case_face():
    ns = load_ns("body_tools.py", "face_tools.py")
    lid_mm = {}
    for build in ("adult", "chibi", "child"):
        clear_scene()
        t = ns["proportions"](build)
        b = ns["body"](t, "full")
        chk = ns["lid_check"](b, t)
        assert chk["ok"] and not chk["findings"], f"lid_check failed on {build}: {chk}"
        lid_mm[build] = chk["numbers"]["nearest_mm"]

    # Planted lid weight error: zero out upper left lid weights -> lid fails to close and eye is seen.
    clear_scene()
    t = ns["proportions"]("adult")
    b = ns["body"](t, "full")
    orig_weights_at = ns["face_weights_at"]
    try:
        def broken_lid_weights(P, region, tbl):
            names, W = orig_weights_at(P, region, tbl)
            W = W.copy()
            W[:, names.index("face_lid_up_l")] = 0.0
            return names, W

        ns["face_weights_at"] = broken_lid_weights
        bad_chk = ns["lid_check"](b, t)
        assert not bad_chk["ok"] and bad_chk["numbers"]["rays_that_see_the_eye"] > 0, (
            f"lid_check missed planted lid weight error: {bad_chk}"
        )
    finally:
        ns["face_weights_at"] = orig_weights_at

    # Every pose of face_poses moves only its own region (and actually moves vertices).
    co, _, _, _ = ns["_read"](b)
    rv = ns["_face_regions"](b)
    lm = t["landmarks"]
    poses = ns["face_poses"](t)
    # Regions allowed to move per pose, plus strict exclusions (never eyeballs, ears, or unrelated zones).
    mouth_jaw = {"lips", "mouth_ring", "mouth_bag", "jaw", "face", "neck", "scalp"}
    allowed = {
        "blink_l": {"lid_l", "socket_l", "lash_l"},
        "blink_r": {"lid_r", "socket_r", "lash_r"},
        "brow_up": {"face"},
        "brow_down": {"face"},
        "a": mouth_jaw,
        "i": mouth_jaw,
        "u": mouth_jaw,
        "e": mouth_jaw,
        "o": mouth_jaw,
        "joy": mouth_jaw | {"lid_l", "lid_r", "socket_l", "socket_r"},
        "anger": mouth_jaw | {"lid_l", "lid_r", "socket_l", "socket_r"},
        "sorrow": mouth_jaw | {"lid_l", "lid_r", "socket_l", "socket_r"},
        "surprise": mouth_jaw | {"lid_l", "lid_r", "socket_l", "socket_r"},
    }
    assert set(poses.keys()) == set(allowed.keys()), (
        f"unexpected face_poses keys: {sorted(set(poses.keys()) ^ set(allowed.keys()))}"
    )
    for expr, ok_regs in allowed.items():
        M = ns["face_matrices"](t, {expr: 1.0})
        out = ns["_posed"](co, rv, t, M)
        disp = np.linalg.norm(out - co, axis=1)
        moved = np.nonzero(disp > 1e-4)[0]
        assert len(moved) > 0, f"pose {expr} moved 0 vertices"
        bad_regs = sorted({rv[i] for i in moved if rv[i] not in ok_regs})
        assert not bad_regs, f"pose {expr} moved unexpected regions: {bad_regs}"
        # Spatial bounds for single-zone poses: brows stay above eye level; vowels stay below eyes.
        if expr in ("brow_up", "brow_down"):
            lowest_z = float(co[moved, 2].min())
            assert lowest_z >= lm["eye_l"][2] - 0.015 * t["head_scale"], (
                f"pose {expr} moved vertices below eye level (z={lowest_z:.3f})"
            )
        if expr in ("a", "i", "u", "e", "o"):
            highest_z = float(co[moved, 2].max())
            assert highest_z <= lm["eye_l"][2] + 0.01 * t["head_scale"], (
                f"vowel {expr} moved vertices above eye level (z={highest_z:.3f})"
            )

    return (
        f"lid_mm={lid_mm} planted_rays={bad_chk['numbers']['rays_that_see_the_eye']} "
        f"poses={len(poses)}"
    )


CASES = {
    "body": case_body,
    "hair": case_hair,
    "cloth": case_cloth,
    "face": case_face,
}


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    wanted = [a for a in argv if not a.startswith("-")] or list(CASES)
    failed = False
    for name in wanted:
        if name not in CASES:
            print(f"ART_TEST {name} FAIL unknown case (known: {', '.join(CASES)})")
            failed = True
            continue
        try:
            clear_scene()
            detail = CASES[name]()
            print(f"ART_TEST {name} ok {detail}")
        except Exception as exc:
            failed = True
            tb = traceback.format_exc().strip().splitlines()[-1]
            print(f"ART_TEST {name} FAIL {exc or tb}")
            traceback.print_exc()
        sys.stdout.flush()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
