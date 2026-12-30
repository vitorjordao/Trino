# Pre-export topology checks and named face regions for Trino assets in Blender.
#
# Load once per session (functions live in bpy.app.driver_namespace):
#   import bpy; exec(open(r"<repo>/tools/blender/topo_check.py", encoding="utf-8").read(),
#                    bpy.app.driver_namespace)
#
#   set_region(obj, name, faces)     -> tag faces in FACE INT attribute `region` + `trino_regions`
#   region_faces(obj, name)          -> list of polygon indices in region `name`
#   regions(obj)                     -> dict {region_name: face_count}
#   topo_check(obj, profile='bends'|'rigid'|'prop', plan=None)
#       -> {ok, profile, object, errors, warnings, numbers}
#          Each finding: {check, region, position_cm, message}.
#
# Named regions use the FACE INT attribute `region` (no leading underscore, so
# glTF `export_attributes=True` never exports it and baked bytes never change)
# plus the JSON list `obj["trino_regions"]` (index = attribute value; 0 = "none").
# Joints are read from `obj["trino_joints"]`:
#   JSON {name: {"head": [x,y,z], "tail": [x,y,z], "kind": "bend"|"twist"|"none"}}.
import bpy, bmesh, json, math
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

M_TO_CM = 100.0


def _tc_obj(obj):
    if isinstance(obj, str):
        o = bpy.data.objects.get(obj)
        if o is None:
            raise KeyError(f"object not found: {obj}")
        return o
    return obj


def _tc_v3_cm(v):
    return [round(float(v[0]) * M_TO_CM, 2), round(float(v[1]) * M_TO_CM, 2), round(float(v[2]) * M_TO_CM, 2)]


def _tc_root_frame_inv(obj):
    if obj.parent is None:
        return Matrix.Identity(4)
    r = obj
    while r.parent is not None:
        r = r.parent
    loc, rot, _ = r.matrix_world.decompose()
    return (Matrix.Translation(loc) @ rot.to_matrix().to_4x4()).inverted()


def _tc_region_names(obj):
    raw = obj.get("trino_regions")
    if not raw:
        return ["none"]
    names = json.loads(raw) if isinstance(raw, str) else list(raw)
    if not names or names[0] != "none":
        names = ["none"] + [n for n in names if n != "none"]
    return names


def set_region(obj, name, faces):
    """Assign faces of `obj` to named region `name`.
    `faces` may be an iterable of polygon indices or a predicate `fn(center, normal) -> bool`."""
    o = _tc_obj(obj)
    me = o.data
    attr = me.attributes.get("region")
    if attr is not None and (attr.domain != 'FACE' or attr.data_type != 'INT'):
        me.attributes.remove(attr)
        attr = None
    if attr is None:
        attr = me.attributes.new("region", 'INT', 'FACE')
    names = _tc_region_names(o)
    if name is None or name == "none":
        rid = 0
        rname = "none"
    else:
        rname = str(name)
        if rname not in names:
            names.append(rname)
        rid = names.index(rname)
    o["trino_regions"] = json.dumps(names)

    n_polys = len(me.polygons)
    vals = [0] * n_polys
    if n_polys:
        attr.data.foreach_get("value", vals)
    if callable(faces):
        picked = [p.index for p in me.polygons if faces(p.center, p.normal)]
    else:
        picked = [int(i) for i in faces]
    for idx in picked:
        if 0 <= idx < n_polys:
            vals[idx] = rid
    if n_polys:
        attr.data.foreach_set("value", vals)
    me.update()
    return {"region": rname, "id": rid, "faces": len(picked)}


def region_faces(obj, name):
    """Return sorted polygon indices belonging to region `name`."""
    o = _tc_obj(obj)
    me = o.data
    attr = me.attributes.get("region")
    if attr is None or attr.domain != 'FACE' or attr.data_type != 'INT':
        return []
    names = _tc_region_names(o)
    if name not in names:
        return []
    rid = names.index(name)
    vals = [0] * len(me.polygons)
    if vals:
        attr.data.foreach_get("value", vals)
    return [i for i, v in enumerate(vals) if int(v) == rid]


def regions(obj):
    """Return `{region_name: face_count}` for every named region on `obj`."""
    o = _tc_obj(obj)
    me = o.data
    names = _tc_region_names(o)
    attr = me.attributes.get("region")
    if attr is None or attr.domain != 'FACE' or attr.data_type != 'INT' or len(me.polygons) == 0:
        return {n: 0 for n in names[1:]}
    vals = [0] * len(me.polygons)
    attr.data.foreach_get("value", vals)
    counts = {}
    for v in vals:
        iv = int(v)
        counts[iv] = counts.get(iv, 0) + 1
    return {n: counts.get(i, 0) for i, n in enumerate(names) if i > 0}


def _tc_read_joints(obj, plan):
    if plan and "joints" in plan and plan["joints"] is not None:
        return dict(plan["joints"])
    raw = obj.get("trino_joints")
    if not raw:
        return {}
    return json.loads(raw) if isinstance(raw, str) else dict(raw)


def _tc_winding_2d(pts_3d, origin, normal):
    """Integer winding number of a closed 3D loop projected onto the plane
    through `origin` with unit `normal`."""
    n = normal.normalized()
    ref = Vector((0.0, 0.0, 1.0)) if abs(n.z) < 0.9 else Vector((1.0, 0.0, 0.0))
    u = ref.cross(n).normalized()
    v = n.cross(u).normalized()
    ang = 0.0
    m = len(pts_3d)
    if m < 3:
        return 0
    xy = [((p - origin).dot(u), (p - origin).dot(v)) for p in pts_3d]
    for i in range(m):
        x0, y0 = xy[i]
        x1, y1 = xy[(i + 1) % m]
        if (x0 * x0 + y0 * y0) < 1e-12 or (x1 * x1 + y1 * y1) < 1e-12:
            return 0
        ang += math.atan2(x0 * y1 - y0 * x1, x0 * x1 + y0 * y1)
    return int(round(ang / (2.0 * math.pi)))


def _tc_newell_normal(pts):
    nx = ny = nz = 0.0
    m = len(pts)
    for i in range(m):
        a = pts[i]
        b = pts[(i + 1) % m]
        nx += (a.y - b.y) * (a.z + b.z)
        ny += (a.z - b.z) * (a.x + b.x)
        nz += (a.x - b.x) * (a.y + b.y)
    vec = Vector((nx, ny, nz))
    return vec.normalized() if vec.length > 1e-12 else Vector((0.0, 0.0, 1.0))


def _tc_step_loop_edge(edge, vert):
    """Step across a 4-valence interior vertex to the opposite edge of the loop."""
    if len(vert.link_edges) != 4:
        return None
    for le in vert.link_edges:
        if len(le.link_faces) != 2:
            return None
    shared = set(edge.link_faces)
    for cand in vert.link_edges:
        if cand is edge:
            continue
        if not (set(cand.link_faces) & shared):
            return cand
    return None


def _tc_extract_edge_loops(bm):
    """Walk all edge loops through 4-valence interior vertices.
    Returns `(closed_loops, open_loops)` where each loop is a dict with
    `verts`, `edges`, `centroid`, `normal`, `radius`."""
    visited = set()
    closed_loops = []
    open_loops = []

    for start_e in bm.edges:
        if start_e.index in visited or len(start_e.link_faces) != 2:
            continue
        # Walk forward from start_e.verts[1].
        fwd_edges = [start_e]
        fwd_verts = [start_e.verts[0], start_e.verts[1]]
        cur_e = start_e
        cur_v = start_e.verts[1]
        is_closed = False
        while True:
            nxt_e = _tc_step_loop_edge(cur_e, cur_v)
            if nxt_e is None:
                break
            if nxt_e is start_e:
                is_closed = True
                break
            nxt_v = nxt_e.other_vert(cur_v)
            if nxt_e.index in visited:
                break
            fwd_edges.append(nxt_e)
            fwd_verts.append(nxt_v)
            cur_e = nxt_e
            cur_v = nxt_v
            if len(fwd_edges) > len(bm.edges) + 2:
                break

        if is_closed:
            # Ordered loop vertices (drop duplicate closing vert if present).
            if fwd_verts[-1] is fwd_verts[0]:
                fwd_verts = fwd_verts[:-1]
            for e in fwd_edges:
                visited.add(e.index)
            pts = [v.co.copy() for v in fwd_verts]
            c = sum(pts, Vector((0.0, 0.0, 0.0))) / len(pts)
            n = _tc_newell_normal(pts)
            rad = sum((p - c).length for p in pts) / len(pts)
            closed_loops.append({
                "verts": fwd_verts,
                "edges": fwd_edges,
                "pts": pts,
                "centroid": c,
                "normal": n,
                "radius": rad,
            })
        else:
            # Also walk backward from start_e.verts[0] to get the full open chain.
            bwd_edges = []
            bwd_verts = []
            cur_e = start_e
            cur_v = start_e.verts[0]
            seen_local = {e.index for e in fwd_edges}
            while True:
                nxt_e = _tc_step_loop_edge(cur_e, cur_v)
                if nxt_e is None or nxt_e.index in seen_local or nxt_e.index in visited:
                    break
                nxt_v = nxt_e.other_vert(cur_v)
                seen_local.add(nxt_e.index)
                bwd_edges.append(nxt_e)
                bwd_verts.append(nxt_v)
                cur_e = nxt_e
                cur_v = nxt_v
            all_edges = list(reversed(bwd_edges)) + fwd_edges
            all_verts = list(reversed(bwd_verts)) + fwd_verts
            for e in all_edges:
                visited.add(e.index)
            open_loops.append({"verts": all_verts, "edges": all_edges})
    return closed_loops, open_loops


def _tc_winding_inside_pts(pts_np, verts_np, tris_np):
    if len(pts_np) == 0 or len(tris_np) == 0:
        return np.zeros(len(pts_np), dtype=bool)
    a = verts_np[tris_np[:, 0]]
    b = verts_np[tris_np[:, 1]]
    c = verts_np[tris_np[:, 2]]
    out = np.zeros(len(pts_np), dtype=bool)
    chunk = max(1, 150000 // max(len(tris_np), 1))
    for st in range(0, len(pts_np), chunk):
        p = pts_np[st:st + chunk, None, :]
        va = a[None, :, :] - p
        vb = b[None, :, :] - p
        vc = c[None, :, :] - p
        la = np.linalg.norm(va, axis=-1)
        lb = np.linalg.norm(vb, axis=-1)
        lc = np.linalg.norm(vc, axis=-1)
        num = np.einsum("ijk,ijk->ij", va, np.cross(vb, vc))
        den = (
            la * lb * lc
            + np.einsum("ijk,ijk->ij", va, vb) * lc
            + np.einsum("ijk,ijk->ij", vb, vc) * la
            + np.einsum("ijk,ijk->ij", vc, va) * lb
        )
        w = (2.0 * np.arctan2(num, den)).sum(axis=1) / (4.0 * math.pi)
        out[st:st + chunk] = np.abs(w) > 0.5
    return out


def _tc_island_tris(faces):
    """Triangulate a list of bmesh faces into `(verts_np, tris_np)` in meters."""
    vmap = {}
    vlist = []
    tris = []
    for f in faces:
        fvs = []
        for v in f.verts:
            idx = vmap.get(v.index)
            if idx is None:
                idx = len(vlist)
                vmap[v.index] = idx
                vlist.append((v.co.x, v.co.y, v.co.z))
            fvs.append(idx)
        for i in range(1, len(fvs) - 1):
            tris.append((fvs[0], fvs[i], fvs[i + 1]))
    if not tris:
        return np.zeros((0, 3), dtype=np.float64), np.zeros((0, 3), dtype=np.int32)
    return np.asarray(vlist, dtype=np.float64), np.asarray(tris, dtype=np.int32)


def _tc_is_closed_island(faces):
    fset = {f.index for f in faces}
    ecount = {}
    for f in faces:
        for e in f.edges:
            ecount[e.index] = ecount.get(e.index, 0) + 1
    return bool(fset) and all(c >= 2 for c in ecount.values())


def _tc_forbidden_pole_region(rname, bend_joints):
    if rname == "mesh" or rname == "none":
        return False
    low = rname.lower()
    if rname in bend_joints or low in bend_joints:
        return True
    if low == "bend" or low.startswith("bend_") or low.endswith("_bend"):
        return True
    return any(w.startswith(("eyelid", "lip")) for w in low.split("_"))


def topo_check(obj, profile="bends", plan=None):
    """Check mesh topology against profile `'bends'`, `'rigid'` or `'prop'`.
    Reads evaluated mesh without modifying the scene or datablocks.
    Returns `{ok, profile, object, errors, warnings, numbers}`."""
    if profile not in ("bends", "rigid", "prop"):
        raise ValueError(f"unknown topo_check profile: {profile}")
    plan = dict(plan) if plan else {}
    o = _tc_obj(obj)
    reg_names = _tc_region_names(o)
    raw_joints = _tc_read_joints(o, plan)
    frame_inv = _tc_root_frame_inv(o)

    depsgraph = bpy.context.evaluated_depsgraph_get()
    eo = o.evaluated_get(depsgraph)
    me = eo.to_mesh()
    bm = bmesh.new()
    try:
        bm.from_mesh(me)
        mat = frame_inv @ eo.matrix_world
        bmesh.ops.transform(bm, matrix=mat, verts=bm.verts)
        bm.verts.ensure_lookup_table()
        bm.edges.ensure_lookup_table()
        bm.faces.ensure_lookup_table()
        reg_layer = bm.faces.layers.int.get("region")
        db_layer = bm.edges.layers.int.get("density_border")

        def face_reg(f):
            if reg_layer is None:
                return "mesh"
            rid = int(f[reg_layer])
            if 0 < rid < len(reg_names):
                return reg_names[rid]
            return "mesh"

        def elem_reg(faces_iter):
            counts = {}
            for f in faces_iter:
                r = face_reg(f)
                if r != "mesh":
                    counts[r] = counts.get(r, 0) + 1
            if not counts:
                return "mesh"
            return max(counts.items(), key=lambda kv: kv[1])[0]

        errors = []
        warnings = []

        def add_err(check_id, region, pos_m, msg):
            errors.append({
                "check": check_id,
                "region": region,
                "position_cm": _tc_v3_cm(pos_m),
                "message": msg,
            })

        def add_warn(check_id, region, pos_m, msg):
            warnings.append({
                "check": check_id,
                "region": region,
                "position_cm": _tc_v3_cm(pos_m),
                "message": msg,
            })

        # --- Duplicates (bends, rigid, prop) ---
        dup_faces = set()
        seen_face_sig = {}
        dup_face_pos = None
        dup_face_reg = "mesh"
        for f in bm.faces:
            sig = tuple(sorted((
                int(round(v.co.x * 1e5)),
                int(round(v.co.y * 1e5)),
                int(round(v.co.z * 1e5)),
            ) for v in f.verts))
            if sig in seen_face_sig:
                dup_faces.add(f.index)
                if dup_face_pos is None:
                    dup_face_pos = f.calc_center_median()
                    dup_face_reg = face_reg(f)
            else:
                seen_face_sig[sig] = f.index

        dup_verts = 0
        dup_vert_pos = None
        dup_vert_reg = "mesh"
        if len(bm.verts) > 1:
            kd_v = KDTree(len(bm.verts))
            for v in bm.verts:
                kd_v.insert(v.co, v.index)
            kd_v.balance()
            seen_dv = set()
            for v in bm.verts:
                if v.index in seen_dv:
                    continue
                hits = kd_v.find_range(v.co, 1e-5)
                if len(hits) > 1:
                    for _, hi, _ in hits[1:]:
                        seen_dv.add(hi)
                    dup_verts += len(hits) - 1
                    if dup_vert_pos is None:
                        dup_vert_pos = v.co
                        dup_vert_reg = elem_reg(v.link_faces)
        if dup_faces or dup_verts:
            pos = dup_face_pos if dup_face_pos is not None else dup_vert_pos
            reg = dup_face_reg if dup_face_pos is not None else dup_vert_reg
            add_err(
                "duplicates",
                reg,
                pos,
                f"{reg}: {len(dup_faces)} duplicate face(s), {dup_verts} duplicate vertex(es)"
                + ("" if dup_faces else " (an imported .glb is split at its hard edges: merge by distance first)"),
            )

        # --- Connected face islands (used by loose_pieces, orientation, buried_faces) ---
        visited_f = set()
        islands = []
        for f in bm.faces:
            if f.index in visited_f:
                continue
            stack = [f]
            visited_f.add(f.index)
            comp = []
            while stack:
                cur = stack.pop()
                comp.append(cur)
                for v in cur.verts:
                    for nf in v.link_faces:
                        if nf.index not in visited_f:
                            visited_f.add(nf.index)
                            stack.append(nf)
            islands.append(comp)
        # Drop islands composed 100% of duplicate faces so Shift+D isn't double-reported.
        non_dup_islands = [isl for isl in islands if not all(f.index in dup_faces for f in isl)]
        non_dup_islands.sort(key=lambda isl: -len(isl))

        loose_verts = [v for v in bm.verts if not v.link_edges]
        if loose_verts:
            add_err("loose_pieces", "mesh", loose_verts[0].co, f"mesh: {len(loose_verts)} vertex(es) with no face")

        # --- Non-manifold edges (bends, rigid) ---
        nm_edges = [e for e in bm.edges if len(e.link_faces) > 2 or len(e.link_faces) == 0]
        if profile in ("bends", "rigid") and nm_edges:
            e0 = nm_edges[0]
            mid = 0.5 * (e0.verts[0].co + e0.verts[1].co)
            reg = elem_reg(e0.link_faces)
            add_err("non_manifold", reg, mid, f"{reg}: {len(nm_edges)} non-manifold edge(s)")

        # --- Inconsistent orientation (bends, rigid) ---
        bad_orient_edges = []
        inverted_islands = []
        if profile in ("bends", "rigid"):
            for e in bm.edges:
                if len(e.link_faces) == 2:
                    l0, l1 = e.link_loops[0], e.link_loops[1]
                    if l0.vert is l1.vert:
                        bad_orient_edges.append(e)
            if bad_orient_edges:
                e0 = bad_orient_edges[0]
                mid = 0.5 * (e0.verts[0].co + e0.verts[1].co)
                reg = elem_reg(e0.link_faces)
                add_err(
                    "orientation",
                    reg,
                    mid,
                    f"{reg}: {len(bad_orient_edges)} edge(s) with inconsistent face orientation",
                )
            else:
                for isl in non_dup_islands:
                    if _tc_is_closed_island(isl):
                        v_np, t_np = _tc_island_tris(isl)
                        if len(t_np):
                            a, b, c = v_np[t_np[:, 0]], v_np[t_np[:, 1]], v_np[t_np[:, 2]]
                            vol = float(np.einsum("ij,ij->i", a, np.cross(b, c)).sum()) / 6.0
                            if vol < -1e-9:
                                inverted_islands.append(isl)
                if inverted_islands:
                    isl = inverted_islands[0]
                    reg = elem_reg(isl)
                    pos = isl[0].calc_center_median()
                    add_err("orientation", reg, pos, f"{reg}: inverted shell normals (negative volume)")

        # --- Zero-area faces (bends, rigid) ---
        zero_area_faces = set()
        if profile in ("bends", "rigid"):
            # 1e-8 m^2 = 0.01 mm^2 (cleanly above float32 collinearity noise in Mesh).
            za_list = [f for f in bm.faces if f.calc_area() < 1e-8]
            zero_area_faces = {f.index for f in za_list}
            if za_list:
                f0 = za_list[0]
                reg = face_reg(f0)
                add_err("zero_area", reg, f0.calc_center_median(), f"{reg}: {len(za_list)} zero-area face(s)")

        # --- Open borders (bends, rigid, prop) ---
        parent_occ = None
        if profile == "rigid" and o.parent is not None and o.parent.type == 'MESH':
            peo = o.parent.evaluated_get(depsgraph)
            pme = peo.to_mesh()
            pbm = bmesh.new()
            try:
                pbm.from_mesh(pme)
                bmesh.ops.transform(pbm, matrix=frame_inv @ peo.matrix_world, verts=pbm.verts)
                if _tc_is_closed_island(list(pbm.faces)):
                    parent_occ = _tc_island_tris(list(pbm.faces))
            finally:
                pbm.free()
                peo.to_mesh_clear()

        boundary_edges = [e for e in bm.edges if len(e.link_faces) == 1]
        b_visited = set()
        b_loops = []
        for be in boundary_edges:
            if be.index in b_visited:
                continue
            comp_e = []
            stack = [be]
            b_visited.add(be.index)
            while stack:
                ce = stack.pop()
                comp_e.append(ce)
                for v in ce.verts:
                    for ne in v.link_edges:
                        if len(ne.link_faces) == 1 and ne.index not in b_visited:
                            b_visited.add(ne.index)
                            stack.append(ne)
            b_loops.append(comp_e)

        allowed_borders = {}
        for k, v in (plan.get("open_borders") or {}).items():
            allowed_borders[k] = list(v) if isinstance(v, (list, tuple)) else [int(v)]
        remaining_planned = {k: list(v) for k, v in allowed_borders.items()}

        open_border_summary = []
        for bl in b_loops:
            verts_bl = list({v for e in bl for v in e.verts})
            pts_bl = [v.co for v in verts_bl]
            pos = sum(pts_bl, Vector((0.0, 0.0, 0.0))) / len(pts_bl)
            reg = elem_reg([e.link_faces[0] for e in bl])
            cnt = len(bl)
            # In rigid profile, an open end hidden inside the parent mesh is allowed.
            if profile == "rigid" and parent_occ is not None:
                p_arr = np.asarray([(p.x, p.y, p.z) for p in pts_bl], dtype=np.float64)
                if bool(np.all(_tc_winding_inside_pts(p_arr, parent_occ[0], parent_occ[1]))):
                    open_border_summary.append({"region": reg, "edges": cnt, "hidden_in_parent": True})
                    continue
            open_border_summary.append({"region": reg, "edges": cnt})
            if reg in remaining_planned:
                if cnt in remaining_planned[reg]:
                    remaining_planned[reg].remove(cnt)
                elif remaining_planned[reg]:
                    exp = remaining_planned[reg].pop(0)
                    add_err(
                        "open_borders",
                        reg,
                        pos,
                        f"{reg}: open border has {cnt} edges, plan expects {exp}",
                    )
                else:
                    add_err("open_borders", reg, pos, f"{reg}: extra open border ({cnt} edges)")
            else:
                add_err("open_borders", reg, pos, f"{reg}: unexpected open border ({cnt} edges)")
        for reg, missing in remaining_planned.items():
            for exp in missing:
                add_err(
                    "open_borders",
                    reg,
                    Vector((0.0, 0.0, 0.0)),
                    f"{reg}: planned open border ({exp} edges) missing",
                )

        # --- Loose pieces (bends, rigid, prop) ---
        allowed_loose = set(plan.get("loose_pieces") or ())
        if len(non_dup_islands) > 1:
            for isl in non_dup_islands[1:]:
                reg = elem_reg(isl)
                if reg not in allowed_loose:
                    pos = isl[0].calc_center_median()
                    add_err("loose_pieces", reg, pos, f"{reg}: unexpected loose piece ({len(isl)} faces)")

        # --- Rigid-only: buried faces ---
        buried = set()
        if profile == "rigid":
            occluders = []
            for idx_i, isl in enumerate(non_dup_islands):
                if _tc_is_closed_island(isl):
                    v_np, t_np = _tc_island_tris(isl)
                    if len(t_np):
                        occluders.append((idx_i, v_np, t_np))
            if parent_occ is not None:
                occluders.append((-1, parent_occ[0], parent_occ[1]))
            first_buried = None
            for idx_i, isl in enumerate(non_dup_islands):
                for occ_id, v_np, t_np in occluders:
                    if occ_id == idx_i:
                        continue
                    # Quick AABB reject.
                    lo_o, hi_o = v_np.min(axis=0), v_np.max(axis=0)
                    cand_faces = []
                    probes = []
                    for f in isl:
                        c = f.calc_center_median()
                        if (lo_o[0] <= c.x <= hi_o[0] and lo_o[1] <= c.y <= hi_o[1]
                                and lo_o[2] <= c.z <= hi_o[2]):
                            cand_faces.append(f)
                            p = c + f.normal * 1e-4
                            probes.append((p.x, p.y, p.z))
                    if not cand_faces:
                        continue
                    in_probe = _tc_winding_inside_pts(np.asarray(probes, dtype=np.float64), v_np, t_np)
                    for fi_local in np.nonzero(in_probe)[0]:
                        f = cand_faces[int(fi_local)]
                        c = f.calc_center_median()
                        vpts = np.asarray([
                            tuple(v.co + (c - v.co) * 0.02) for v in f.verts
                        ], dtype=np.float64)
                        if bool(np.all(_tc_winding_inside_pts(vpts, v_np, t_np))):
                            buried.add(f.index)
                            if first_buried is None:
                                first_buried = f
            if buried:
                add_err(
                    "buried_faces",
                    face_reg(first_buried),
                    first_buried.calc_center_median(),
                    f"{face_reg(first_buried)}: {len(buried)} buried face(s) invisible from outside",
                )

        # --- Bends-only checks ---
        quad_pct = 100.0
        pole_pct = 0.0
        max_valence = 0
        joint_loop_counts = {}
        max_density_ratio = 1.0
        max_sym_mm = 0.0

        if profile == "bends":
            n_faces = len(bm.faces)
            n_quads = sum(1 for f in bm.faces if len(f.verts) == 4)
            quad_pct = (100.0 * n_quads / n_faces) if n_faces else 100.0
            quad_min = float(plan.get("quad_min_pct", 97.0))
            if quad_pct < quad_min - 1e-6:
                bad_f = next((f for f in bm.faces if len(f.verts) != 4), bm.faces[0])
                reg = face_reg(bad_f)
                add_err("quads", reg, bad_f.calc_center_median(),
                        f"{reg}: quads {quad_pct:.1f}%, needs >= {quad_min:.0f}%")

            # Poles
            bend_joints = {jn for jn, jd in raw_joints.items() if jd.get("kind") == "bend"}
            interior_verts = [
                v for v in bm.verts
                if len(v.link_edges) > 0 and not any(len(e.link_faces) == 1 for e in v.link_edges)
            ]
            poles = [v for v in interior_verts if len(v.link_edges) != 4]
            pole_pct = (100.0 * len(poles) / len(interior_verts)) if interior_verts else 0.0
            max_valence = max((len(v.link_edges) for v in interior_verts), default=0)
            pole_max = float(plan.get("pole_max_pct", 10.0))
            if pole_pct > pole_max + 1e-6:
                v0 = poles[0]
                reg = elem_reg(v0.link_faces)
                add_err("poles_ratio", reg, v0.co,
                        f"{reg}: interior poles {pole_pct:.1f}% ({len(poles)}/{len(interior_verts)}), max {pole_max:.0f}%")
            hi_poles = [v for v in poles if len(v.link_edges) >= 6]
            if hi_poles:
                worst = max(hi_poles, key=lambda v: len(v.link_edges))
                reg = elem_reg(worst.link_faces)
                add_err("poles_high_valence", reg, worst.co,
                        f"{reg}: {len(hi_poles)} pole(s) with >= 6 edges (worst {len(worst.link_edges)})")
            # Extract edge loops once for joint_loops and face_loops.
            closed_loops, open_loops = _tc_extract_edge_loops(bm)

            # Joint loops
            min_loops = int(plan.get("min_joint_loops", 3))
            xform_joints = {}
            for jn, jd in raw_joints.items():
                xform_joints[jn] = {
                    "head": mat @ Vector(jd["head"]),
                    "tail": mat @ Vector(jd["tail"]),
                    "kind": jd.get("kind", "none"),
                }
            pole_bend = {}
            for jn, jd in xform_joints.items():
                if jd["kind"] != "bend":
                    continue
                head, tail = jd["head"], jd["tail"]
                bvec = tail - head
                blen = bvec.length
                d = bvec.normalized() if blen > 1e-9 else Vector((0.0, 0.0, 1.0))
                # If a parent joint ends at `head`, use the bisector direction across the bend.
                d_mid = d
                has_parent = False
                inner = None  # the side the limb folds to, when the rest pose shows it
                for other_n, other_j in xform_joints.items():
                    if other_n != jn and (other_j["tail"] - head).length < 0.02:
                        has_parent = True
                        d_in = (other_j["tail"] - other_j["head"]).normalized()
                        bis = d + d_in
                        if bis.length > 0.1:
                            d_mid = bis.normalized()
                        if (d - d_in).length > 0.09:  # more than about 5 degrees
                            inner = (d - d_in).normalized()
                        break

                def around(axis):
                    """The closed loops that go around the limb once, seen along `axis`."""
                    found = []
                    for lp in closed_loops:
                        if abs(lp["normal"].dot(axis)) < 0.35:
                            continue
                        if abs(_tc_winding_2d(lp["pts"], head, axis)) == 1:
                            found.append(lp)
                        elif abs(_tc_winding_2d(lp["pts"], lp["centroid"], axis)) == 1:
                            # On a bent limb the loops further along are beside the joint.
                            rel = lp["centroid"] - head
                            reach = max(lp["radius"], 1e-4)
                            if (rel - axis * rel.dot(axis)).length <= 1.6 * reach and rel.length <= 2.5 * reach:
                                found.append(lp)
                    return found

                candidates = around(d_mid)
                if candidates and not has_parent:
                    # With one bone known, the loop nearest to the joint tells how the limb runs there.
                    d_mid = min(candidates, key=lambda lp: (lp["centroid"] - head).length)["normal"].copy()
                    if d_mid.dot(d) < 0.0:
                        d_mid.negate()
                    candidates = around(d_mid)

                has_reg = jn in reg_names and any(face_reg(f) == jn for f in bm.faces)
                r_local = 0.0
                if candidates:
                    candidates.sort(key=lambda lp: (lp["centroid"] - head).length)
                    r_local = sum(lp["radius"] for lp in candidates[:3]) / min(3, len(candidates))
                    band = min(1.8 * r_local, 0.4 * blen) if blen > 1e-6 else 1.8 * r_local
                    at_joint = []
                    for lp in candidates:
                        s_along = abs((lp["centroid"] - head).dot(d_mid))
                        dist_3d = (lp["centroid"] - head).length
                        in_reg = has_reg and any(
                            face_reg(f) == jn for e in lp["edges"] for f in e.link_faces
                        )
                        if in_reg or (s_along <= band and dist_3d <= band * 1.45):
                            at_joint.append(lp)
                else:
                    at_joint = []

                # With no region painted at the joint, the bend is one radius to each side of it.
                if r_local > 0.0 and not has_reg:
                    for v in poles:
                        rel = v.co - head
                        along = rel.dot(d_mid)
                        if abs(along) <= r_local and (rel - d_mid * along).length <= 1.6 * r_local:
                            pole_bend.setdefault(v.index, jn)

                cnt = len(at_joint)
                joint_loop_counts[jn] = cnt
                if cnt < min_loops:
                    unit = "loop" if cnt == 1 else "loops"
                    add_err("joint_loops", jn, head, f"{jn}: {cnt} closed {unit}, needs {min_loops}")
                else:
                    at_joint.sort(key=lambda lp: (lp["centroid"] - head).dot(d_mid))
                    first_pts, last_pts = at_joint[0]["pts"], at_joint[-1]["pts"]
                    spans = [min((p - q).length for q in last_pts) for p in first_pts]
                    tight = first_pts[spans.index(min(spans))] - at_joint[0]["centroid"]
                    if max(spans) > 1e-6 and (min(spans) / max(spans)) > 0.95:
                        add_warn(
                            "joint_loops_spacing",
                            jn,
                            head,
                            f"{jn}: {cnt} loops are evenly spaced; pull them closer on the inner bend side",
                        )
                    elif inner is not None and tight.dot(inner) < 0.0:
                        add_warn(
                            "joint_loops_spacing",
                            jn,
                            head,
                            f"{jn}: {cnt} loops are closer on the outer bend side; pull them closer on the inner one",
                        )

            forb_poles = []
            for v in poles:
                near = [r for r in sorted({face_reg(f) for f in v.link_faces})
                        if _tc_forbidden_pole_region(r, bend_joints)]
                if near or v.index in pole_bend:
                    forb_poles.append((v, near[0] if near else pole_bend[v.index]))
            if forb_poles:
                v0, r0 = forb_poles[0]
                add_err("poles_forbidden", r0, v0.co,
                        f"{r0}: {len(forb_poles)} pole(s) in bend/eyelid/lip region (valence {len(v0.link_edges)})")

            # Face loops (only when face regions are present)
            present_regs = {face_reg(f) for f in bm.faces} - {"mesh"}
            ring_targets = [r for r in ("eye_l", "eye_r", "eyelid_l", "eyelid_r", "mouth", "lips") if r in present_regs]
            for rname in ring_targets:
                rfaces = [f for f in bm.faces if face_reg(f) == rname]
                c_r = sum((f.calc_center_median() for f in rfaces), Vector((0.0, 0.0, 0.0))) / len(rfaces)
                n_r = sum((f.normal for f in rfaces), Vector((0.0, 0.0, 0.0)))
                n_r = n_r.normalized() if n_r.length > 1e-9 else Vector((0.0, -1.0, 0.0))
                rverts = {v.index for f in rfaces for v in f.verts}
                r_rad = max(((v.co - c_r).length for f in rfaces for v in f.verts), default=0.05)
                has_ring = False
                for lp in closed_loops:
                    if abs(lp["normal"].dot(n_r)) <= 0.5:
                        continue
                    in_reg = sum(1 for v in lp["verts"] if v.index in rverts)
                    if in_reg >= 0.75 * len(lp["verts"]) and lp["radius"] <= 2.0 * max(r_rad, 1e-4):
                        if abs(_tc_winding_2d(lp["pts"], c_r, n_r)) == 1:
                            has_ring = True
                            break
                if not has_ring:
                    kind_lbl = "mouth" if rname in ("mouth", "lips") else "eye"
                    add_err("face_loops", rname, c_r, f"{rname}: no closed loop ring around {kind_lbl}")

            mouth_reg = "mouth" if "mouth" in present_regs else ("lips" if "lips" in present_regs else None)
            nose_reg = next((r for r in ("nose", "nasolabial", "nasolabial_l", "nasolabial_r") if r in present_regs), None)
            if mouth_reg and nose_reg:
                m_verts = list({v for f in bm.faces if face_reg(f) == mouth_reg for v in f.verts})
                xs = [v.co.x for v in m_verts]
                x_span = max(xs) - min(xs)
                x_lo, x_hi = min(xs) + 0.25 * x_span, max(xs) - 0.25 * x_span
                corner_ids = {v.index for v in m_verts if v.co.x <= x_lo or v.co.x >= x_hi}
                nose_ids = {v.index for f in bm.faces if face_reg(f) == nose_reg for v in f.verts}
                has_naso = False
                for lp in closed_loops + open_loops:
                    lids = {v.index for v in lp["verts"]}
                    if (lids & nose_ids) and (lids & corner_ids):
                        has_naso = True
                        break
                if not has_naso:
                    c_m = sum((v.co for v in m_verts), Vector((0.0, 0.0, 0.0))) / len(m_verts)
                    add_err("face_loops", mouth_reg, c_m,
                            f"{mouth_reg}: no edge loop from {nose_reg} to mouth corner")

            # Density jumps (> 2x between neighbours outside marked borders)
            density_max = float(plan.get("density_max_ratio", 2.0))
            border_regs = set(plan.get("density_borders") or ())
            bad_density = []
            for e in bm.edges:
                if len(e.link_faces) != 2:
                    continue
                if db_layer is not None and int(e[db_layer]) != 0:
                    continue
                f0, f1 = e.link_faces[0], e.link_faces[1]
                if f0.index in zero_area_faces or f1.index in zero_area_faces:
                    continue
                r0, r1 = face_reg(f0), face_reg(f1)
                if r0 != r1 and (r0 in border_regs or r1 in border_regs):
                    continue
                a0, a1 = f0.calc_area(), f1.calc_area()
                ratio = max(a0, a1) / max(min(a0, a1), 1e-12)
                if ratio > max_density_ratio:
                    max_density_ratio = ratio
                if ratio > density_max + 1e-4:
                    bad_density.append((ratio, e, r0 if r0 != "mesh" else r1))
            if bad_density:
                bad_density.sort(key=lambda item: -item[0])
                worst_r, worst_e, worst_reg = bad_density[0]
                mid = 0.5 * (worst_e.verts[0].co + worst_e.verts[1].co)
                add_err(
                    "density",
                    worst_reg,
                    mid,
                    f"{worst_reg}: density jump {worst_r:.2f}x exceeds {density_max:.1f}x ({len(bad_density)} edge(s))",
                )

            # Symmetry (within 0.1 mm unless marked uneven)
            uneven = plan.get("uneven", False)
            if uneven is not True and len(bm.verts) > 0:
                exempt = set(uneven) if isinstance(uneven, (list, tuple, set)) else set()
                tol_m = float(plan.get("symmetry_tol_mm", 0.1)) * 1e-3
                kd = KDTree(len(bm.verts))
                for v in bm.verts:
                    kd.insert(v.co, v.index)
                kd.balance()
                worst_d = 0.0
                worst_v = None
                for v in bm.verts:
                    if exempt and v.link_faces and all(face_reg(f) in exempt for f in v.link_faces):
                        continue
                    _, _, d = kd.find(Vector((-v.co.x, v.co.y, v.co.z)))
                    if d > worst_d:
                        worst_d = float(d)
                        worst_v = v
                max_sym_mm = worst_d * 1000.0
                if worst_d > tol_m + 1e-7 and worst_v is not None:
                    reg = elem_reg(worst_v.link_faces)
                    add_err(
                        "symmetry",
                        reg,
                        worst_v.co,
                        f"{reg}: asymmetry {max_sym_mm:.2f} mm exceeds {tol_m * 1000.0:.2f} mm",
                    )

        return {
            "ok": len(errors) == 0,
            "profile": profile,
            "object": o.name,
            "errors": errors,
            "warnings": warnings,
            "numbers": {
                "vertices": len(bm.verts),
                "faces": len(bm.faces),
                "islands": len(non_dup_islands),
                "open_borders": open_border_summary,
                "non_manifold_edges": len(nm_edges),
                "duplicate_faces": len(dup_faces),
                "duplicate_vertices": dup_verts,
                "zero_area_faces": len(zero_area_faces),
                "buried_faces": len(buried),
                "quad_pct": round(quad_pct, 2),
                "pole_pct": round(pole_pct, 2),
                "max_valence": max_valence,
                "joint_loops": joint_loop_counts,
                "max_density_ratio": round(max_density_ratio, 3),
                "max_symmetry_mm": round(max_sym_mm, 3),
            },
        }
    finally:
        bm.free()
        eo.to_mesh_clear()
