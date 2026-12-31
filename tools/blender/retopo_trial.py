# Issue #402 trial: retopology by wrapping Trino's base body vs Blender's QuadriFlow.
#
# Builds three target shapes here (no downloads):
#   1. dense_head  — `full` head of a different build, neck capped, subdivided + sculpted displacement
#   2. dense_hand  — `full` hand of a different build, wrist capped, subdivided + sculpted displacement
#   3. voxel_body  — merged metaballs of a heroic/stocky build, voxel-remeshed + smoothed
#
# Runs wrap_tools.wrap and bpy.ops.object.quadriflow_remesh on all three, measures:
#   - #392 checks (topo_check in Blender + exported GLBs for `cargo xtask model inspect --topology`),
#   - #393 bend deformation (bend_tools.bend_quads + measure_tools.section at 120 deg elbow / 90 deg finger + rigged GLBs for `cargo xtask model bend`),
#   - two-way surface distance (mean, 95%, worst in mm), folded faces, worst quad, elapsed seconds,
#   - color edge-loop renders under docs/art/retopology/*.png.
#
# Usage:
#   blender -b --factory-startup --python-exit-code 1 -P tools/blender/retopo_trial.py -- <out_dir> [--only head,hand,body] [--no-render]
import bmesh
import bpy
import colorsys
import json
import math
import os
import struct
import sys
import time
import zlib
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def load_tools():
    ns = {"__name__": "trino_tools", "REPO": REPO}
    for f in ("body_tools.py", "wrap_tools.py", "topo_check.py", "measure_tools.py", "rig_tools.py", "bend_tools.py", "trino_export.py"):
        exec(open(os.path.join(REPO, "tools", "blender", f), encoding="utf-8").read(), ns)
    return ns


def clear_scene():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for col in (bpy.data.meshes, bpy.data.metaballs, bpy.data.materials, bpy.data.armatures, bpy.data.cameras, bpy.data.lights, bpy.data.actions):
        for item in list(col):
            if item.users == 0:
                col.remove(item)


def _cap_open_borders(obj, region_name=None):
    """Close open boundary loops with a quad/grid fill (or fan cap if odd) for manifold targets/exports."""
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bm.edges.ensure_lookup_table()
    b_edges = [e for e in bm.edges if e.is_boundary]
    if b_edges:
        # Try grid fill per loop via bmesh contextual/edgeloop_fill; fall back to triangle fan to centroid.
        visited = set()
        for be in b_edges:
            if be.index in visited:
                continue
            loop_e = []
            stack = [be]
            visited.add(be.index)
            while stack:
                ce = stack.pop()
                loop_e.append(ce)
                for v in ce.verts:
                    for ne in v.link_edges:
                        if ne.is_boundary and ne.index not in visited:
                            visited.add(ne.index)
                            stack.append(ne)
            # Walk ordered ring vertices.
            adj = {}
            for e in loop_e:
                a, b = e.verts[0], e.verts[1]
                adj.setdefault(a, []).append(b)
                adj.setdefault(b, []).append(a)
            start = min(adj, key=lambda v: v.index)
            ring = [start]
            prev, cur = None, start
            for _ in range(len(adj) - 1):
                nxts = [v for v in adj[cur] if v is not prev]
                if not nxts:
                    break
                prev, cur = cur, nxts[0]
                ring.append(cur)
            center = sum((v.co for v in ring), Vector()) / len(ring)
            cv = bm.verts.new(center)
            new_faces = []
            n = len(ring)
            for i in range(n):
                try:
                    new_faces.append(bm.faces.new((ring[i], ring[(i + 1) % n], cv)))
                except ValueError:
                    pass
            bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
            if region_name and "region" in bm.faces.layers.int:
                rl = bm.faces.layers.int["region"]
                names = json.loads(obj.get("trino_regions", '["none"]'))
                if region_name not in names:
                    names.append(region_name)
                    obj["trino_regions"] = json.dumps(names)
                rid = names.index(region_name)
                for f in new_faces:
                    f[rl] = rid
    bm.to_mesh(obj.data)
    bm.free()
    obj.data.update()


def _drop_regions(obj, drop_names):
    """Delete faces belonging to `drop_names` (e.g. loose interior eyeballs)."""
    names = json.loads(obj.get("trino_regions", '["none"]'))
    drop_ids = {i for i, n in enumerate(names) if n in drop_names}
    if not drop_ids or "region" not in obj.data.attributes:
        return
    vals = [0] * len(obj.data.polygons)
    obj.data.attributes["region"].data.foreach_get("value", vals)
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bm.faces.ensure_lookup_table()
    kill = [bm.faces[i] for i, rid in enumerate(vals) if rid in drop_ids]
    if kill:
        bmesh.ops.delete(bm, geom=kill, context="FACES")
        # Also remove any orphaned vertices.
        loose = [v for v in bm.verts if not v.link_faces]
        if loose:
            bmesh.ops.delete(bm, geom=loose, context="VERTS")
    bm.to_mesh(obj.data)
    bm.free()
    obj.data.update()


def _apply_subsurf(obj, levels=2):
    m = obj.modifiers.new("Sub", "SUBSURF")
    m.levels = levels
    m.render_levels = levels
    bpy.context.view_layer.update()
    deps = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(deps)
    me = bpy.data.meshes.new_from_object(ev)
    old = obj.data
    obj.modifiers.clear()
    obj.data = me
    if old.users == 0:
        bpy.data.meshes.remove(old)
    for p in obj.data.polygons:
        p.use_smooth = True
    obj.data.update()


# ---- Shape 1: Dense Head ---------------------------------------------------
def make_dense_head(ns):
    """Subdivided heroic-build head (closed at neck, no loose eyeballs) with smooth
    sculpted-like displacement: stronger brow, fuller cheeks, squarer jaw/chin,
    prominent nose bridge and fuller cranium — clearly distinct from the adult base."""
    t_tgt = ns["proportions"]("heroic", height=1.86, heads=6.8, wide=1.10, eye_radius=0.0170)
    tgt = ns["part"]("head", t_tgt, tier="full")
    tgt.name = "dense_head"
    _drop_regions(tgt, {"eyeball_l", "eyeball_r"})
    _cap_open_borders(tgt, region_name="neck_cap")
    _apply_subsurf(tgt, levels=2)

    # Smooth sculpted-like X-symmetric displacement in meters.
    lm = t_tgt["landmarks"]
    hs = t_tgt["head_scale"]
    nose = np.asarray(lm["nose_tip"], dtype=np.float64)
    brow = np.asarray(lm["brow"], dtype=np.float64)
    eye = np.asarray(lm["eye_l"], dtype=np.float64)
    chin = np.asarray(lm["chin"], dtype=np.float64)
    top = np.asarray(lm["skull_top"], dtype=np.float64)

    nv = len(tgt.data.vertices)
    co = np.empty(nv * 3, dtype=np.float64)
    tgt.data.vertices.foreach_get("co", co)
    co = co.reshape(nv, 3)

    ax = np.abs(co[:, 0])
    y = co[:, 1]
    z = co[:, 2]
    front_w = np.clip((-y) / (0.08 * hs), 0.0, 1.0)

    def gauss(val, center, rad):
        return np.exp(-((val - center) / rad) ** 2)

    # Brow ridge forward
    brow_b = gauss(ax, 0.032 * hs, 0.036 * hs) * gauss(z, brow[2] + 0.004 * hs, 0.014 * hs) * front_w
    co[:, 1] -= 0.0055 * hs * brow_b
    # Zygomatic cheekbones outward & slightly forward
    cheek_b = gauss(ax, 0.068 * hs, 0.025 * hs) * gauss(z, nose[2] + 0.010 * hs, 0.022 * hs) * front_w
    co[:, 0] += np.sign(co[:, 0]) * 0.0065 * hs * cheek_b
    co[:, 1] -= 0.0045 * hs * cheek_b
    # Stronger jaw angles + squarer chin
    jaw_b = gauss(ax, 0.062 * hs, 0.024 * hs) * gauss(z, chin[2] + 0.030 * hs, 0.024 * hs)
    co[:, 0] += np.sign(co[:, 0]) * 0.0070 * hs * jaw_b
    chin_b = gauss(ax, 0.0, 0.024 * hs) * gauss(z, chin[2] + 0.008 * hs, 0.018 * hs) * front_w
    co[:, 1] -= 0.0060 * hs * chin_b
    co[:, 2] -= 0.0040 * hs * chin_b
    # Stronger nose bridge & tip
    nose_b = gauss(ax, 0.0, 0.014 * hs) * gauss(z, nose[2] + 0.012 * hs, 0.022 * hs) * front_w
    co[:, 1] -= 0.0045 * hs * nose_b
    # Slightly higher fuller cranium
    top_b = gauss(z, top[2] - 0.025 * hs, 0.055 * hs)
    co[:, 2] += 0.0060 * hs * top_b

    tgt.data.vertices.foreach_set("co", co.astype(np.float32).ravel())
    tgt.data.update()

    # Update target head landmarks onto the displaced surface.
    bvh = BVHTree.FromPolygons([tuple(v.co) for v in tgt.data.vertices], [tuple(p.vertices) for p in tgt.data.polygons])
    head_keys = ("skull_top", "brow", "eye_l", "nose_tip", "mouth", "chin", "ear_l", "neck_top", "neck")
    tgt_lm = {}
    for k in head_keys:
        p = np.asarray(lm[k], dtype=np.float64).copy()
        if k == "chin":
            p[1] -= 0.0060 * hs
            p[2] -= 0.0040 * hs
        elif k == "nose_tip":
            p[1] -= 0.0040 * hs
        elif k == "brow":
            p[1] -= 0.0050 * hs
        elif k == "skull_top":
            p[2] += 0.0060 * hs
        if k not in ("neck", "neck_top"):
            loc, _, _, _ = bvh.find_nearest(Vector(p.tolist()))
            if loc is not None:
                p = np.array([loc.x, loc.y, loc.z], dtype=np.float64)
        tgt_lm[k] = p.tolist()
    return tgt, t_tgt, tgt_lm


# ---- Shape 2: Dense Hand ---------------------------------------------------
def _hand_landmarks(hand_obj, t, side="l"):
    """Extract 12 deterministic landmarks on a `body_tools` hand (wrist, palm, fingers, thumb)."""
    s = 1 if side == "l" else -1
    wr, along, wide, back = ns_global["_hand_frame"](t, s)
    h = t["hand"]
    ln, W, T = h["length"], h["width"], h["thick"]
    me = hand_obj.data
    names = json.loads(hand_obj.get("trino_regions", '["none"]'))
    reg_vals = np.zeros(len(me.polygons), dtype=np.int32)
    if "region" in me.attributes:
        me.attributes["region"].data.foreach_get("value", reg_vals)
    co = np.empty(len(me.vertices) * 3, dtype=np.float64)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)

    def reg_verts(rname):
        if rname not in names:
            return np.zeros((0, 3))
        rid = names.index(rname)
        vids = sorted({vi for poly, r in zip(me.polygons, reg_vals) if r == rid for vi in poly.vertices})
        return co[vids] if vids else np.zeros((0, 3))

    out = {
        "wrist": wr.tolist(),
        "palm_back": (wr + along * ln * 0.28 + back * T * 1.1).tolist(),
        "palm_front": (wr + along * ln * 0.28 - back * T * 1.1).tolist(),
    }
    for fname in ("thumb", "index", "middle", "ring", "little"):
        pts = reg_verts(f"{fname}_{side}")
        if len(pts):
            proj = (pts - wr) @ along
            lo_p = pts[proj <= np.percentile(proj, 15)].mean(axis=0)
            hi_p = pts[proj >= np.percentile(proj, 92)].mean(axis=0)
            out[f"{fname}_base"] = lo_p.tolist()
            out[f"{fname}_tip"] = hi_p.tolist()
    return out


def make_dense_hand(ns):
    """Subdivided heroic-build left hand (capped at wrist) with sculpted-like knuckle
    ridges, fuller thenar palm pad, and thicker finger pads."""
    t_tgt = ns["proportions"]("heroic", height=1.92, hand=1.18, limb=1.15)
    tgt = ns["part"]("hand", t_tgt, tier="full", side="l")
    tgt.name = "dense_hand"
    tgt_lm = _hand_landmarks(tgt, t_tgt, side="l")
    _cap_open_borders(tgt, region_name="wrist_cap")
    _apply_subsurf(tgt, levels=2)

    wr, along, wide, back = ns["_hand_frame"](t_tgt, 1)
    h = t_tgt["hand"]
    ln, W, T = h["length"], h["width"], h["thick"]

    nv = len(tgt.data.vertices)
    co = np.empty(nv * 3, dtype=np.float64)
    tgt.data.vertices.foreach_get("co", co)
    co = co.reshape(nv, 3)

    rel = co - wr
    u = rel @ along  # 0..ln along hand
    v = rel @ wide   # -W..+W across hand (thumb at -wide)
    w = rel @ back   # -T..+T thickness (back at +back)

    # Knuckle ridge across MCP joints (u ~ 0.50*ln, back side)
    knuckle = np.exp(-((u - 0.50 * ln) / (0.07 * ln)) ** 2) * np.clip(w / (0.6 * T), 0.0, 1.0)
    co += (0.0032 * knuckle)[:, None] * back[None, :]
    # Thenar (thumb-base) fleshy pad on palm side
    thenar = np.exp(-((u - 0.24 * ln) / (0.14 * ln)) ** 2 - ((v + 0.55 * W) / (0.55 * W)) ** 2) * np.clip(-w / (0.5 * T), 0.0, 1.0)
    co -= (0.0045 * thenar)[:, None] * back[None, :]
    # Slight palm arch and thicker fingertips
    tip_bulge = np.exp(-((u - 0.90 * ln) / (0.12 * ln)) ** 2)
    co += (0.0018 * tip_bulge)[:, None] * (np.sign(w)[:, None] * back[None, :])

    tgt.data.vertices.foreach_set("co", co.astype(np.float32).ravel())
    tgt.data.update()
    return tgt, t_tgt, tgt_lm


# ---- Shape 3: Generated-style Body (merged volumes + voxel remesh) ---------
def make_voxel_body(ns):
    """A watertight humanoid body built from overlapping primitive ellipsoids and
    capsules merged via Blender's Voxel Remesh + Smooth (standing in for a
    generated/sculpted mesh: one solid shell, zero planned edge loops or regions)."""
    t_tgt = ns["proportions"]("heroic", height=1.86, heads=7.2, wide=1.10, shoulder=1.10, limb=1.10, hand=1.08)
    lm = t_tgt["landmarks"]
    bs, hs = t_tgt["body_scale"], t_tgt["head_scale"]

    bm = bmesh.new()

    def add_ellipsoid(center, rx, ry, rz, segs=14, rings=10):
        mat = Matrix.Translation(Vector(center)) @ Matrix.Diagonal((rx, ry, rz, 1.0))
        bmesh.ops.create_uvsphere(bm, u_segments=segs, v_segments=rings, radius=1.0, matrix=mat)

    def add_capsule(a, b, r0, r1, steps=5, segs=12):
        a = np.asarray(a, dtype=np.float64)
        b = np.asarray(b, dtype=np.float64)
        d = b - a
        ln = float(np.linalg.norm(d))
        if ln < 1e-6:
            add_ellipsoid(a, r0, r0, r0, segs=segs, rings=8)
            return
        u = d / ln
        ref = np.array([0.0, 1.0, 0.0]) if abs(u[1]) < 0.9 else np.array([1.0, 0.0, 0.0])
        e1 = np.cross(ref, u)
        e1 /= np.linalg.norm(e1)
        e2 = np.cross(u, e1)
        ring_verts = []
        for i in range(steps + 1):
            f = i / steps
            c = a * (1.0 - f) + b * f
            r = r0 * (1.0 - f) + r1 * f
            rv = []
            for k in range(segs):
                ang = 2.0 * math.pi * k / segs
                p = c + r * (math.cos(ang) * e1 + math.sin(ang) * e2)
                rv.append(bm.verts.new(Vector(p.tolist())))
            ring_verts.append(rv)
        for i in range(steps):
            rA, rB = ring_verts[i], ring_verts[i + 1]
            for k in range(segs):
                j = (k + 1) % segs
                bm.faces.new((rA[k], rA[j], rB[j], rB[k]))
        # Hemispherical caps via overlapping spheres at both ends.
        add_ellipsoid(a, r0, r0, r0, segs=segs, rings=8)
        add_ellipsoid(b, r1, r1, r1, segs=segs, rings=8)

    # Torso: smooth lofted hull through torso sections (no horizontal ellipsoid ribs).
    torso_rows = t_tgt["torso"]
    t_segs = 28
    t_rings = []
    for z, rx, ry, cy, e in torso_rows:
        rv = []
        for k in range(t_segs):
            a = 2.0 * math.pi * k / t_segs
            x = rx * 1.02 * math.copysign(abs(math.sin(a)) ** (2.0 / e), math.sin(a))
            y = cy - ry * 1.02 * math.copysign(abs(math.cos(a)) ** (2.0 / e), math.cos(a))
            rv.append(bm.verts.new(Vector((x, y, z))))
        t_rings.append(rv)
    for i in range(len(t_rings) - 1):
        rA, rB = t_rings[i], t_rings[i + 1]
        for k in range(t_segs):
            j = (k + 1) % t_segs
            bm.faces.new((rA[k], rA[j], rB[j], rB[k]))
    bm.faces.new(list(reversed(t_rings[0])))
    bm.faces.new(t_rings[-1])
    # Subtle sculpted chest & upper-back fullness.
    chest_z = lm["chest"][2]
    for s in (1, -1):
        add_ellipsoid((s * 0.068 * bs, -0.045 * bs, chest_z + 0.025 * bs), 0.075 * bs, 0.068 * bs, 0.065 * bs, segs=14, rings=10)
        add_ellipsoid((s * 0.065 * bs, 0.048 * bs, chest_z + 0.045 * bs), 0.078 * bs, 0.068 * bs, 0.080 * bs, segs=14, rings=10)
    # Pelvis / crotch bridge.
    add_ellipsoid((0.0, 0.008 * bs, lm["crotch"][2] + 0.050 * bs), 0.155 * bs, 0.108 * bs, 0.082 * bs, segs=16, rings=10)

    # Neck and head.
    nk = np.asarray(lm["neck"], dtype=np.float64)
    nt = np.asarray(lm["neck_top"], dtype=np.float64)
    add_capsule(nk - np.array([0.0, 0.0, 0.03 * bs]), nt + np.array([0.0, 0.0, 0.03 * hs]), 0.058 * hs, 0.055 * hs, steps=3, segs=14)
    chin_z = lm["chin"][2]
    H = lm["skull_top"][2] - chin_z
    for f, rx, ry, cy in t_tgt["head"]:
        add_ellipsoid((0.0, cy, chin_z + H * max(0.02, min(0.96, f))), rx * 1.02, ry * 1.02, 0.040 * hs, segs=18, rings=10)
    # Sculpted facial landmarks on the voxel head: brow, nose, chin, ears.
    add_ellipsoid((0.0, lm["nose_tip"][1] + 0.014 * hs, lm["nose_tip"][2] + 0.006 * hs), 0.016 * hs, 0.024 * hs, 0.022 * hs, segs=12, rings=8)
    add_ellipsoid((0.0, lm["brow"][1] + 0.016 * hs, lm["brow"][2]), 0.052 * hs, 0.022 * hs, 0.016 * hs, segs=14, rings=8)
    add_ellipsoid((0.0, lm["chin"][1] + 0.016 * hs, lm["chin"][2] + 0.014 * hs), 0.030 * hs, 0.026 * hs, 0.022 * hs, segs=12, rings=8)
    for s in (1, -1):
        add_ellipsoid((s * lm["ear_l"][0], lm["ear_l"][1], lm["ear_l"][2]), 0.015 * hs, 0.018 * hs, 0.028 * hs, segs=10, rings=8)

    # Limbs (symmetric across X = 0), deeply overlapping trunk at shoulders & hips.
    for s in (1, -1):
        S = lambda k: np.array([lm[k][0] * s, lm[k][1], lm[k][2]], dtype=np.float64)
        sh, el, wr = S("shoulder_l"), S("elbow_l"), S("wrist_l")
        hp, kn, an, hl, bl, to = S("hip_l"), S("knee_l"), S("ankle_l"), S("heel_l"), S("ball_l"), S("toe_l")

        # Shoulder bridge + deltoid + upper arm + forearm.
        sh_in = np.array([sh[0] * 0.60, sh[1], sh[2] - 0.015 * bs])
        add_capsule(sh_in, sh, 0.068 * bs, 0.060 * bs, steps=3, segs=14)
        add_ellipsoid(sh + np.array([0.008 * s, 0.0, 0.005]) * bs, 0.058 * bs, 0.060 * bs, 0.056 * bs, segs=14, rings=10)
        add_capsule(sh, el, 0.054 * bs, 0.042 * bs, steps=6, segs=14)
        add_capsule(el, wr, 0.041 * bs, 0.026 * bs, steps=6, segs=14)

        # Palm + 5 distinct finger capsules.
        _, along, wide, back = ns["_hand_frame"](t_tgt, s)
        h = t_tgt["hand"]
        ln, W, T, R = h["length"], h["width"], h["thick"], h["finger"]
        for f in (0.14, 0.30, 0.46):
            c = wr + along * (ln * f)
            for dx in (-0.62, 0.0, 0.62):
                add_ellipsoid(c + wide * (dx * W), 0.024 * bs, 0.024 * bs, 0.020 * bs, segs=10, rings=8)
        for fname, xoff, flen, fr in ns["FINGERS"]:
            base_f = wr + along * (ln * 0.50) + wide * (xoff * W)
            d = ns["_unit"](along + wide * (0.12 * xoff))
            add_capsule(base_f, base_f + d * (ln * 0.47 * flen), R * fr * 1.12, R * fr * 0.85, steps=4, segs=10)
        thumb_b = wr + along * (ln * 0.22) - wide * (W * 0.72) - back * (T * 0.15)
        thumb_d = ns["_unit"](along * 0.78 - wide * 0.62 - back * 0.25)
        add_capsule(thumb_b, thumb_b + thumb_d * (ln * 0.39), R * 1.38, R * 1.00, steps=4, segs=10)

        # Hip bridge + thigh + calf + foot.
        hp_in = np.array([hp[0] * 0.65, hp[1], hp[2] + 0.04 * bs])
        add_capsule(hp_in, hp, 0.090 * bs, 0.086 * bs, steps=2, segs=14)
        add_capsule(hp, kn, 0.085 * bs, 0.058 * bs, steps=6, segs=14)
        add_capsule(kn, an, 0.057 * bs, 0.038 * bs, steps=6, segs=14)
        hl_c = hl + np.array([0.0, -0.01 * bs, 0.032 * bs])
        bl_c = bl + np.array([0.0, 0.0, 0.024 * bs])
        to_c = to + np.array([0.0, 0.01 * bs, 0.018 * bs])
        add_capsule(an, hl_c, 0.039 * bs, 0.038 * bs, steps=3, segs=12)
        add_capsule(hl_c, bl_c, 0.039 * bs, 0.045 * bs, steps=4, segs=12)
        add_capsule(bl_c, to_c, 0.043 * bs, 0.028 * bs, steps=3, segs=12)

    me = bpy.data.meshes.new("voxel_body_raw")
    bm.to_mesh(me)
    bm.free()
    tgt = bpy.data.objects.new("voxel_body", me)
    bpy.context.scene.collection.objects.link(tgt)

    rm = tgt.modifiers.new("Remesh", "REMESH")
    rm.mode = "VOXEL"
    rm.voxel_size = 0.0085
    rm.use_smooth_shade = True
    sm = tgt.modifiers.new("Smooth", "SMOOTH")
    sm.factor = 0.5
    sm.iterations = 4
    bpy.context.view_layer.update()
    deps = bpy.context.evaluated_depsgraph_get()
    ev = tgt.evaluated_get(deps)
    me2 = bpy.data.meshes.new_from_object(ev)
    old = tgt.data
    tgt.modifiers.clear()
    tgt.data = me2
    if old.users == 0:
        bpy.data.meshes.remove(old)

    # Keep only the single largest connected component, clamp sole to z >= 0, recalc normals.
    bm2 = bmesh.new()
    bm2.from_mesh(tgt.data)
    bm2.verts.ensure_lookup_table()
    # Find largest island.
    seen, islands = set(), []
    for v in bm2.verts:
        if v.index in seen:
            continue
        comp, stack = [], [v]
        seen.add(v.index)
        while stack:
            cur = stack.pop()
            comp.append(cur)
            for e in cur.link_edges:
                o = e.other_vert(cur)
                if o.index not in seen:
                    seen.add(o.index)
                    stack.append(o)
        islands.append(comp)
    if len(islands) > 1:
        islands.sort(key=len, reverse=True)
        drop = [v for comp in islands[1:] for v in comp]
        bmesh.ops.delete(bm2, geom=drop, context="VERTS")
    for v in bm2.verts:
        if v.co.z < 0.0:
            v.co.z = 0.0
    bmesh.ops.recalc_face_normals(bm2, faces=bm2.faces)
    bm2.to_mesh(tgt.data)
    bm2.free()
    for p in tgt.data.polygons:
        p.use_smooth = True
    tgt.data.update()
    return tgt, t_tgt, t_tgt["landmarks"]


# ---- QuadriFlow runner -----------------------------------------------------
def run_quadriflow(target_obj, target_faces, out_name, symmetric=True):
    """Duplicate `target_obj` and run Blender's QuadriFlow remesher."""
    t0 = time.perf_counter()
    me = target_obj.data.copy()
    me.name = out_name
    obj = bpy.data.objects.new(out_name, me)
    obj.matrix_world = target_obj.matrix_world.copy()
    bpy.context.scene.collection.objects.link(obj)
    for o in list(bpy.context.selected_objects):
        o.select_set(False)
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    bpy.context.view_layer.update()
    with bpy.context.temp_override(object=obj, active_object=obj, selected_objects=[obj], selected_editable_objects=[obj]):
        bpy.ops.object.quadriflow_remesh(
            use_mesh_symmetry=bool(symmetric),
            use_preserve_sharp=False,
            use_preserve_boundary=False,
            preserve_attributes=False,
            smooth_normals=True,
            mode="FACES",
            target_faces=int(target_faces),
            seed=0,
        )
    elapsed = time.perf_counter() - t0
    obj.data.update()
    return obj, round(elapsed, 3)


# ---- Fair metrics (distance, quad quality, bend) ---------------------------
def two_way_distance_mm(obj_a, obj_b, skip_regions=(), skip_b_regions=()):
    """Two-way surface distance (mean, p95, worst in mm) between `obj_a` and `obj_b`."""
    def sample_obj(o, skip):
        me = o.data
        co = np.empty(len(me.vertices) * 3, dtype=np.float64)
        me.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3)
        mat = np.array(o.matrix_world, dtype=np.float64)
        co = co @ mat[:3, :3].T + mat[:3, 3]
        names = json.loads(o.get("trino_regions", '["none"]'))
        reg = np.zeros(len(me.polygons), dtype=np.int32)
        if "region" in me.attributes and len(me.polygons):
            me.attributes["region"].data.foreach_get("value", reg)
        skip_ids = {i for i, n in enumerate(names) if n in skip}
        kept_polys = [tuple(p.vertices) for p, r in zip(me.polygons, reg) if int(r) not in skip_ids]
        vids = sorted({vi for f in kept_polys for vi in f})
        pts = [co[i] for i in vids] + [co[list(f)].mean(axis=0) for f in kept_polys]
        bvh = BVHTree.FromPolygons(co.tolist(), kept_polys)
        return np.asarray(pts, dtype=np.float64), bvh

    pa, bvha = sample_obj(obj_a, set(skip_regions))
    pb, bvhb = sample_obj(obj_b, set(skip_b_regions))
    da = np.array([bvhb.find_nearest(Vector(p.tolist()))[3] for p in pa], dtype=np.float64) * 1000.0
    db = np.array([bvha.find_nearest(Vector(p.tolist()))[3] for p in pb], dtype=np.float64) * 1000.0
    both = np.concatenate([da, db])
    return {
        "a_to_b_mean_mm": round(float(da.mean()), 3),
        "a_to_b_p95_mm": round(float(np.percentile(da, 95)), 3),
        "a_to_b_worst_mm": round(float(da.max()), 3),
        "two_way_mean_mm": round(float(both.mean()), 3),
        "two_way_p95_mm": round(float(np.percentile(both, 95)), 3),
        "two_way_worst_mm": round(float(both.max()), 3),
    }


def bind_quadriflow_to_arm(qf_obj, arm, ref_skinned=None):
    """Bind a QuadriFlow mesh to `arm` (transferring smooth bone weights from `ref_skinned`
    by nearest surface point, so both meshes share the same skinning gradient and the bend
    test isolates topology rather than auto-weight failure)."""
    qf_obj.parent = arm
    qf_obj.matrix_parent_inverse = arm.matrix_world.inverted()
    for m in list(qf_obj.modifiers):
        if m.type == "ARMATURE":
            qf_obj.modifiers.remove(m)
    mod = qf_obj.modifiers.new("Armature", "ARMATURE")
    mod.object = arm

    qf_obj.vertex_groups.clear()
    for b in arm.data.bones:
        qf_obj.vertex_groups.new(name=b.name)

    if ref_skinned is not None:
        # Transfer weights via nearest vertex on ref_skinned (KDTree).
        from mathutils.kdtree import KDTree
        rme = ref_skinned.data
        kd = KDTree(len(rme.vertices))
        for i, v in enumerate(rme.vertices):
            kd.insert(ref_skinned.matrix_world @ v.co, i)
        kd.balance()
        r_names = [g.name for g in ref_skinned.vertex_groups]
        for v in qf_obj.data.vertices:
            wp = qf_obj.matrix_world @ v.co
            _, idx, _ = kd.find(wp)
            rv = rme.vertices[idx]
            ws = sorted(((r_names[g.group], g.weight) for g in rv.groups if g.weight > 1e-6), key=lambda x: -x[1])[:4]
            s = sum(w for _, w in ws)
            if s > 1e-6:
                for bn, w in ws:
                    if bn in qf_obj.vertex_groups:
                        qf_obj.vertex_groups[bn].add([v.index], w / s, "REPLACE")
    qf_obj.data.update()


def measure_elbow_bend(ns, obj, arm, t_ref):
    """Measure elbow thinning at 120 deg bend using bend_tools.bend_quads and
    measure_tools.section before vs at 120 deg."""
    pose = {"leftLowerArm": ("X", 120)}
    bq = ns["bend_quads"](obj, arm, pose)

    # Measure elbow cross-section area at rest vs 120 deg bend.
    pb = arm.pose.bones["leftLowerArm"]
    was = pb.matrix_basis.copy()
    arm.data.pose_position = "POSE"
    pb.matrix_basis = Matrix.Identity(4)
    bpy.context.view_layer.update()
    el_cm = [c * 100.0 for c in (arm.matrix_world @ pb.head)]
    sh_pb = arm.pose.bones["leftUpperArm"]
    sh_cm = [c * 100.0 for c in (arm.matrix_world @ sh_pb.head)]
    wr_cm = [c * 100.0 for c in (arm.matrix_world @ pb.tail)]
    u0 = np.asarray(el_cm) - np.asarray(sh_cm)
    v0 = np.asarray(wr_cm) - np.asarray(el_cm)
    bis0 = u0 / np.linalg.norm(u0) + v0 / np.linalg.norm(v0)
    sec0 = ns["section"](obj, bis0, el_cm, near=el_cm)

    pb.matrix_basis = ns["_bend_turn"](("X", 120)).to_matrix().to_4x4()
    bpy.context.view_layer.update()
    el1_cm = [c * 100.0 for c in (arm.matrix_world @ pb.head)]
    wr1_cm = [c * 100.0 for c in (arm.matrix_world @ pb.tail)]
    u1 = np.asarray(el1_cm) - np.asarray(sh_cm)
    v1 = np.asarray(wr1_cm) - np.asarray(el1_cm)
    bis1 = u1 / np.linalg.norm(u1) + v1 / np.linalg.norm(v1)
    sec1 = ns["section"](obj, bis1, el1_cm, near=el1_cm)

    pb.matrix_basis = was
    bpy.context.view_layer.update()

    area_ratio = (sec1["area_cm2"] / sec0["area_cm2"]) if sec0["area_cm2"] > 1e-6 else 0.0
    return {
        "bend_quads": bq,
        "rest_area_cm2": sec0["area_cm2"],
        "bent_area_cm2": sec1["area_cm2"],
        "area_ratio": round(area_ratio, 3),
        "thinning_pct": round((1.0 - area_ratio) * 100.0, 1),
    }


# ---- Color edge-loop picture rendering (topology_sheets style) --------------
def _write_png(path, rgb):
    px = (np.round(np.clip(rgb, 0, 1) * 31) * (255 / 31)).astype(np.uint8)
    raw = b"".join(b"\x00" + row.tobytes() for row in px)

    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body) & 0xFFFFFFFF)

    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", px.shape[1], px.shape[0], 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def _stem(name):
    s, _, tail = name.rpartition("_")
    return s if s and tail in ("l", "r") else name


def _render_panel(obj, target_pt, yaw, pitch, scale, mode="regions", w=460, h=460, label=""):
    """Render one workbench panel of `obj` with color-coded faces + crisp dark wireframe."""
    sc = bpy.context.scene
    sc.render.engine = "BLENDER_WORKBENCH"
    sh = sc.display.shading
    sh.light, sh.color_type, sh.show_cavity = "STUDIO", "OBJECT", False
    sc.display.render_aa = "8"
    sc.render.resolution_x, sc.render.resolution_y = w, h
    sc.render.film_transparent = False
    sc.view_settings.view_transform = "Standard"
    if sc.world is None:
        sc.world = bpy.data.worlds.new("w")
    sc.world.color = (0.94, 0.94, 0.93)

    # Hide all existing objects temporarily.
    was_hide = {o: o.hide_render for o in bpy.data.objects}
    for o in bpy.data.objects:
        o.hide_render = True

    created = []
    deps = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(deps)
    me_eval = ev.to_mesh()
    verts = [tuple((ev.matrix_world @ v.co)) for v in me_eval.vertices]
    polys = [tuple(p.vertices) for p in me_eval.polygons]
    names = json.loads(obj.get("trino_regions", '["none"]'))
    reg_vals = np.zeros(len(polys), dtype=np.int32)
    if "region" in me_eval.attributes and len(polys):
        me_eval.attributes["region"].data.foreach_get("value", reg_vals)
    ev.to_mesh_clear()

    if mode == "target":
        m = bpy.data.meshes.new("_rp_tgt")
        m.from_pydata(verts, [], polys)
        for p in m.polygons:
            p.use_smooth = True
        o = bpy.data.objects.new("_rp_tgt", m)
        o.color = (0.76, 0.78, 0.81, 1.0)
        sc.collection.objects.link(o)
        created.append(o)
    elif mode == "regions":
        by_stem = {}
        for f, r in zip(polys, reg_vals):
            st = _stem(names[int(r)] if 0 <= int(r) < len(names) else "none")
            by_stem.setdefault(st, []).append(f)
        plain = {"face", "scalp", "jaw", "chest", "waist", "neck", "none"}
        for k, st in enumerate(sorted(by_stem)):
            col = (0.82, 0.81, 0.79, 1.0) if st in plain else (*colorsys.hsv_to_rgb((k * 0.381966 + 0.05) % 1.0, 0.50, 0.90), 1.0)
            m = bpy.data.meshes.new(f"_rp_{st}")
            m.from_pydata(verts, [], by_stem[st])
            o = bpy.data.objects.new(f"_rp_{st}", m)
            o.color = col
            sc.collection.objects.link(o)
            created.append(o)
    elif mode == "quadriflow":
        # Color faces by pole/triangle distortion: regular 4-valence quads in cool blue-gray,
        # faces touching poles (valence != 4) in warm coral/amber so irregular flow stands out!
        val = {}
        for f in polys:
            m_len = len(f)
            for k in range(m_len):
                a, b = f[k], f[(k + 1) % m_len]
                val.setdefault(a, set()).add(b)
                val.setdefault(b, set()).add(a)
        reg_f, pole_f, tri_f = [], [], []
        for f in polys:
            if len(f) != 4:
                tri_f.append(f)
            elif any(len(val.get(vi, ())) != 4 for vi in f):
                pole_f.append(f)
            else:
                reg_f.append(f)
        for tag, flist, col in (
            ("reg", reg_f, (0.77, 0.82, 0.88, 1.0)),
            ("pole", pole_f, (0.94, 0.62, 0.44, 1.0)),
            ("tri", tri_f, (0.88, 0.30, 0.30, 1.0)),
        ):
            if not flist:
                continue
            m = bpy.data.meshes.new(f"_rp_{tag}")
            m.from_pydata(verts, [], flist)
            o = bpy.data.objects.new(f"_rp_{tag}", m)
            o.color = col
            sc.collection.objects.link(o)
            created.append(o)

    if mode != "target":
        wm = bpy.data.meshes.new("_rp_wire")
        wm.from_pydata(verts, [], polys)
        wo = bpy.data.objects.new("_rp_wire", wm)
        wo.color = (0.06, 0.06, 0.08, 1.0)
        mod = wo.modifiers.new("w", "WIREFRAME")
        mod.thickness = scale * 0.0042
        mod.use_even_offset = False
        sc.collection.objects.link(wo)
        created.append(wo)

    cam_data = bpy.data.cameras.new("_rp_cam")
    cam_data.type = "ORTHO"
    cam_data.clip_start = 0.001
    cam_data.ortho_scale = scale
    cam = bpy.data.objects.new("_rp_cam", cam_data)
    sc.collection.objects.link(cam)
    sc.camera = cam

    y, p = math.radians(yaw), math.radians(pitch)
    d = Vector((math.sin(y) * math.cos(p), -math.cos(y) * math.cos(p), math.sin(p)))
    cam.location = Vector(target_pt) + d * 2.0
    cam.rotation_euler = (-d).to_track_quat("-Z", "Y").to_euler()
    bpy.context.view_layer.update()

    if label:
        at = cam.matrix_world
        s = scale * 0.044
        back = bpy.data.meshes.new("_rp_bg")
        bw, bh = scale * 0.96, s * 1.55
        back.from_pydata([(0, 0, 0), (bw, 0, 0), (bw, bh, 0), (0, bh, 0)], [], [(0, 1, 2, 3)])
        po = bpy.data.objects.new("_rp_bg", back)
        po.matrix_world = at @ Matrix.Translation((-scale * 0.48, scale * 0.48 - bh, -0.45))
        po.color = (1.0, 1.0, 1.0, 1.0)
        sc.collection.objects.link(po)
        created.append(po)
        fc = bpy.data.curves.new("_rp_txt", "FONT")
        fc.body = label
        fc.size = s
        to = bpy.data.objects.new("_rp_txt", fc)
        to.matrix_world = at @ Matrix.Translation((-scale * 0.46, scale * 0.48 - bh + s * 0.30, -0.44))
        to.color = (0.06, 0.06, 0.08, 1.0)
        sc.collection.objects.link(to)
        created.append(to)

    tmp = os.path.join(bpy.app.tempdir or "/tmp", "_retopo_panel.png")
    sc.render.filepath = tmp
    bpy.ops.render.render(write_still=True)
    im = bpy.data.images.load(tmp)
    arr = np.array(im.pixels[:], np.float32).reshape(h, w, 4)[::-1, :, :3].copy()
    bpy.data.images.remove(im)

    for o in created:
        data = o.data
        bpy.data.objects.remove(o, do_unlink=True)
        if data and data.users == 0:
            if isinstance(data, bpy.types.Mesh):
                bpy.data.meshes.remove(data)
            elif isinstance(data, bpy.types.Curve):
                bpy.data.curves.remove(data)
    bpy.data.objects.remove(cam, do_unlink=True)
    bpy.data.cameras.remove(cam_data)
    for o, hflag in was_hide.items():
        if o.name in bpy.data.objects:
            o.hide_render = hflag
    return arr


def _strip_glb_export(ns, obj, path, close_cap=False, drop_regs=()):
    """Export a copy of `obj` to `path` cleanly (optionally capping open borders / dropping loose eyeballs)."""
    me = obj.data.copy()
    cp = bpy.data.objects.new("_exp_tmp", me)
    cp.matrix_world = obj.matrix_world.copy()
    for k in obj.keys():
        if k.startswith("trino_"):
            cp[k] = obj[k]
    bpy.context.scene.collection.objects.link(cp)
    if drop_regs:
        _drop_regions(cp, set(drop_regs))
    if close_cap:
        _cap_open_borders(cp)
    ns["export_glb"]([cp.name], path, animations=False)
    bpy.data.objects.remove(cp, do_unlink=True)
    if me.users == 0:
        bpy.data.meshes.remove(me)


def main():
    global ns_global
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = argv[0] if argv else os.path.join(REPO, "target", "retopo_trial")
    only = None
    do_render = "--no-render" not in argv
    for i, a in enumerate(argv):
        if a == "--only" and i + 1 < len(argv):
            only = set(argv[i + 1].split(","))
    os.makedirs(out_dir, exist_ok=True)
    pic_dir = os.path.join(REPO, "docs", "art", "retopology")
    os.makedirs(pic_dir, exist_ok=True)

    ns = load_tools()
    ns_global = ns
    results = {"blender": bpy.app.version_string, "shapes": {}}

    # ---- 1. Dense Head ------------------------------------------------------
    if only is None or "head" in only:
        clear_scene()
        t_base = ns["proportions"]("adult")
        base_head = ns["part"]("head", t_base, tier="full")
        base_head.name = "base_head"
        tgt_head, t_tgt, tgt_lm = make_dense_head(ns)

        w_rep = ns["wrap"](base_head, tgt_head, (t_base["landmarks"], tgt_lm), out="wrap_head")
        wrap_obj = bpy.data.objects["wrap_head"]
        w_dist = two_way_distance_mm(wrap_obj, tgt_head, skip_regions=("eyeball_l", "eyeball_r", "mouth_bag"), skip_b_regions=("neck_cap",))
        w_tc = ns["topo_check"](wrap_obj, profile="bends", plan={"joints": {}, "loose_pieces": ["eyeball_l", "eyeball_r"], "open_borders": {"neck": 24}})

        qf_obj, qf_sec = run_quadriflow(tgt_head, target_faces=720, out_name="qf_head", symmetric=True)
        qf_dist = two_way_distance_mm(qf_obj, tgt_head, skip_b_regions=("neck_cap",))
        qf_tc = ns["topo_check"](qf_obj, profile="bends", plan={"joints": {}})

        # Export GLBs for #392 `cargo xtask model inspect --topology --profile bends --json`
        _strip_glb_export(ns, wrap_obj, os.path.join(out_dir, "head_wrap.glb"), close_cap=True, drop_regs=("eyeball_l", "eyeball_r"))
        _strip_glb_export(ns, qf_obj, os.path.join(out_dir, "head_qf.glb"))

        results["shapes"]["head"] = {
            "target_tris": sum(len(p.vertices) - 2 for p in tgt_head.data.polygons),
            "wrap": {
                "wrap_report": w_rep,
                "distance": w_dist,
                "tris": sum(len(p.vertices) - 2 for p in wrap_obj.data.polygons),
                "topo_numbers": w_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in w_tc["errors"] if e["check"] != "density"],
            },
            "quadriflow": {
                "seconds": qf_sec,
                "distance": qf_dist,
                "tris": sum(len(p.vertices) - 2 for p in qf_obj.data.polygons),
                "topo_numbers": qf_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in qf_tc["errors"] if e["check"] != "density"],
            },
        }
        if do_render:
            hc = np.array([0.0, -0.01, 0.5 * (t_tgt["landmarks"]["chin"][2] + t_tgt["landmarks"]["skull_top"][2])])
            p_t = _render_panel(tgt_head, hc, 28, 6, 0.34, mode="target", label="Dense head (target)")
            p_w = _render_panel(wrap_obj, hc, 28, 6, 0.34, mode="regions", label="Wrap (regions + loops)")
            p_q = _render_panel(qf_obj, hc, 28, 6, 0.34, mode="quadriflow", label="QuadriFlow (poles orange)")
            p_w2 = _render_panel(wrap_obj, hc, 0, 2, 0.25, mode="regions", label="Wrap front close-up")
            p_q2 = _render_panel(qf_obj, hc, 0, 2, 0.25, mode="quadriflow", label="QuadriFlow front close-up")
            p_t2 = _render_panel(tgt_head, hc, 0, 2, 0.25, mode="target", label="Target front close-up")
            grid = np.concatenate([np.concatenate([p_t, p_w, p_q], axis=1), np.concatenate([p_t2, p_w2, p_q2], axis=1)], axis=0)
            _write_png(os.path.join(pic_dir, "head_edges.png"), grid)

    # ---- 2. Dense Hand ------------------------------------------------------
    if only is None or "hand" in only:
        clear_scene()
        t_base = ns["proportions"]("adult")
        base_hand = ns["part"]("hand", t_base, tier="full", side="l")
        base_hand.name = "base_hand"
        src_lm = _hand_landmarks(base_hand, t_base, side="l")
        tgt_hand, t_tgt, tgt_lm = make_dense_hand(ns)

        w_rep = ns["wrap"](base_hand, tgt_hand, (src_lm, tgt_lm), out="wrap_hand", mirror=False)
        wrap_obj = bpy.data.objects["wrap_hand"]
        w_dist = two_way_distance_mm(wrap_obj, tgt_hand, skip_b_regions=("wrist_cap",))
        hand_joints = {k: v for k, v in json.loads(wrap_obj["trino_joints"]).items()
                       if k.startswith("left") and any(f in k for f in ("Thumb", "Index", "Middle", "Ring", "Little"))}
        w_tc = ns["topo_check"](wrap_obj, profile="bends", plan={"joints": hand_joints, "open_borders": {"palm_l": 12}, "uneven": True})

        qf_obj, qf_sec = run_quadriflow(tgt_hand, target_faces=700, out_name="qf_hand", symmetric=False)
        qf_dist = two_way_distance_mm(qf_obj, tgt_hand, skip_b_regions=("wrist_cap",))
        qf_tc = ns["topo_check"](qf_obj, profile="bends", plan={"joints": hand_joints, "uneven": True})

        _strip_glb_export(ns, wrap_obj, os.path.join(out_dir, "hand_wrap.glb"), close_cap=True)
        _strip_glb_export(ns, qf_obj, os.path.join(out_dir, "hand_qf.glb"))

        # Finger bend comparison (index intermediate 90 deg) via humanoid hand rig.
        arm_w = ns["humanoid"](wrap_obj, tier="full", name="hand_rig_w")
        bq_w = ns["bend_quads"](wrap_obj, arm_w, {"leftIndexIntermediate": ("X", 90)})
        bind_quadriflow_to_arm(qf_obj, arm_w, ref_skinned=wrap_obj)
        bq_q = ns["bend_quads"](qf_obj, arm_w, {"leftIndexIntermediate": ("X", 90)})

        results["shapes"]["hand"] = {
            "target_tris": sum(len(p.vertices) - 2 for p in tgt_hand.data.polygons),
            "wrap": {
                "wrap_report": w_rep,
                "distance": w_dist,
                "tris": sum(len(p.vertices) - 2 for p in wrap_obj.data.polygons),
                "topo_numbers": w_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in w_tc["errors"] if e["check"] != "density"],
                "finger_bend_90": bq_w,
            },
            "quadriflow": {
                "seconds": qf_sec,
                "distance": qf_dist,
                "tris": sum(len(p.vertices) - 2 for p in qf_obj.data.polygons),
                "topo_numbers": qf_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in qf_tc["errors"] if e["check"] != "density"],
                "finger_bend_90": bq_q,
            },
        }
        if do_render:
            # Clear pose/armature modifier for clean rest render.
            hc = np.mean([np.array(v.co) for v in tgt_hand.data.vertices], axis=0)
            p_t = _render_panel(tgt_hand, hc, 42, 42, 0.31, mode="target", label="Dense hand (target)")
            p_w = _render_panel(wrap_obj, hc, 42, 42, 0.31, mode="regions", label="Wrap (back)")
            p_q = _render_panel(qf_obj, hc, 42, 42, 0.31, mode="quadriflow", label="QuadriFlow (back)")
            p_t2 = _render_panel(tgt_hand, hc, -138, -42, 0.31, mode="target", label="Target (palm)")
            p_w2 = _render_panel(wrap_obj, hc, -138, -42, 0.31, mode="regions", label="Wrap (palm)")
            p_q2 = _render_panel(qf_obj, hc, -138, -42, 0.31, mode="quadriflow", label="QuadriFlow (palm)")
            grid = np.concatenate([np.concatenate([p_t, p_w, p_q], axis=1), np.concatenate([p_t2, p_w2, p_q2], axis=1)], axis=0)
            _write_png(os.path.join(pic_dir, "hand_edges.png"), grid)

    # ---- 3. Voxel/Metaball Body ---------------------------------------------
    if only is None or "body" in only:
        clear_scene()
        t_base = ns["proportions"]("adult")
        base_body = ns["body"](t_base, tier="full", name="base_body")
        tgt_body, t_tgt, tgt_lm = make_voxel_body(ns)

        w_rep = ns["wrap"](base_body, tgt_body, (t_base["landmarks"], tgt_lm), out="wrap_body")
        wrap_obj = bpy.data.objects["wrap_body"]
        w_dist = two_way_distance_mm(wrap_obj, tgt_body, skip_regions=("eyeball_l", "eyeball_r", "mouth_bag"))
        w_tc = ns["topo_check"](wrap_obj, profile="bends", plan={"loose_pieces": ["eyeball_l", "eyeball_r"], "min_joint_loops": 2})

        qf_obj, qf_sec = run_quadriflow(tgt_body, target_faces=2900, out_name="qf_body", symmetric=True)
        qf_dist = two_way_distance_mm(qf_obj, tgt_body)
        qf_tc = ns["topo_check"](qf_obj, profile="bends", plan={"joints": json.loads(wrap_obj["trino_joints"]), "min_joint_loops": 2})

        # Rig both bodies on the same humanoid armature for #393 elbow bend test (120 deg).
        arm_w = ns["humanoid"](wrap_obj, tier="full", name="body_rig_w")
        elbow_w = measure_elbow_bend(ns, wrap_obj, arm_w, t_tgt)

        # Export rigged wrap body GLB for `cargo xtask model bend` & `model inspect --topology`.
        ns["export_glb"]([arm_w.name], os.path.join(out_dir, "body_wrap_rigged.glb"), animations=False)
        _strip_glb_export(ns, wrap_obj, os.path.join(out_dir, "body_wrap_skin.glb"), drop_regs=("eyeball_l", "eyeball_r"))

        # Duplicate armature for QuadriFlow body and transfer smooth weights.
        arm_q = ns["humanoid"](json.loads(wrap_obj["trino_joints"]), tier="full", name="body_rig_q")
        bind_quadriflow_to_arm(qf_obj, arm_q, ref_skinned=wrap_obj)
        elbow_q = measure_elbow_bend(ns, qf_obj, arm_q, t_tgt)
        ns["export_glb"]([arm_q.name], os.path.join(out_dir, "body_qf_rigged.glb"), animations=False)
        _strip_glb_export(ns, qf_obj, os.path.join(out_dir, "body_qf_skin.glb"))

        results["shapes"]["body"] = {
            "target_tris": sum(len(p.vertices) - 2 for p in tgt_body.data.polygons),
            "wrap": {
                "wrap_report": w_rep,
                "distance": w_dist,
                "tris": sum(len(p.vertices) - 2 for p in wrap_obj.data.polygons),
                "topo_numbers": w_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in w_tc["errors"] if e["check"] != "density"],
                "elbow_bend_120": elbow_w,
            },
            "quadriflow": {
                "seconds": qf_sec,
                "distance": qf_dist,
                "tris": sum(len(p.vertices) - 2 for p in qf_obj.data.polygons),
                "topo_numbers": qf_tc["numbers"],
                "topo_errors": [(e["check"], e["region"], e["message"]) for e in qf_tc["errors"] if e["check"] != "density"],
                "elbow_bend_120": elbow_q,
            },
        }
        if do_render:
            bc = np.array([0.0, 0.0, 0.99])
            p_t = _render_panel(tgt_body, bc, 18, 4, 2.28, mode="target", label="Voxel-remesh body (target)")
            p_w = _render_panel(wrap_obj, bc, 18, 4, 2.28, mode="regions", label="Wrap (regions + loops)")
            p_q = _render_panel(qf_obj, bc, 18, 4, 2.28, mode="quadriflow", label="QuadriFlow (poles orange)")
            sh_c = np.array([0.22, 0.0, 1.32])
            p_t2 = _render_panel(tgt_body, sh_c, 18, 5, 0.56, mode="target", label="Target shoulder/elbow")
            p_w2 = _render_panel(wrap_obj, sh_c, 18, 5, 0.56, mode="regions", label="Wrap shoulder/elbow")
            p_q2 = _render_panel(qf_obj, sh_c, 18, 5, 0.56, mode="quadriflow", label="QuadriFlow shoulder/elbow")
            grid = np.concatenate([np.concatenate([p_t, p_w, p_q], axis=1), np.concatenate([p_t2, p_w2, p_q2], axis=1)], axis=0)
            _write_png(os.path.join(pic_dir, "body_edges.png"), grid)

            # Render 120 deg bent elbow side-by-side!
            arm_w.pose.bones["leftLowerArm"].matrix_basis = ns["_bend_turn"](("X", 120)).to_matrix().to_4x4()
            arm_q.pose.bones["leftLowerArm"].matrix_basis = ns["_bend_turn"](("X", 120)).to_matrix().to_4x4()
            bpy.context.view_layer.update()
            el_c = np.array(arm_w.matrix_world @ arm_w.pose.bones["leftLowerArm"].head)
            bw_f = _render_panel(wrap_obj, el_c, 15, 8, 0.36, mode="regions", label="Wrap elbow 120 deg (front)")
            bq_f = _render_panel(qf_obj, el_c, 15, 8, 0.36, mode="quadriflow", label="QuadriFlow 120 deg (front)")
            bw_s = _render_panel(wrap_obj, el_c, 95, 6, 0.36, mode="regions", label="Wrap elbow 120 deg (side)")
            bq_s = _render_panel(qf_obj, el_c, 95, 6, 0.36, mode="quadriflow", label="QuadriFlow 120 deg (side)")
            bend_grid = np.concatenate([np.concatenate([bw_f, bq_f], axis=1), np.concatenate([bw_s, bq_s], axis=1)], axis=0)
            _write_png(os.path.join(pic_dir, "elbow_bend.png"), bend_grid)

    out_json = os.path.join(out_dir, "retopo_trial.json")
    with open(out_json, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(results, indent=2) + "\n")
    print("RETOPO_TRIAL_JSON " + out_json)


main()
