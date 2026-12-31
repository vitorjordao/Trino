# Retopology by wrapping Trino's base body (or any quad base mesh) onto a
# dense target shape (issue #402).
#
# Load after `body_tools.py` into the same namespace:
#   for f in ("body_tools.py", "wrap_tools.py"):
#       exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
#
#   r = ns["wrap"](base, target, landmarks)
#   r = ns["wrap"](base, target, (src_lm, dst_lm), out="wrapped_head")
#
# Pipeline:
#   1. Smooth 3D thin-plate spline (polyharmonic RBF, phi(r) = r + affine)
#      through `landmarks`, automatically mirrored across X = 0 when the base
#      is symmetric. `trino_joints` are warped alongside the vertices.
#   2. Normal-checked nearest-surface projection onto `target` (bidirectional
#      normal raycast + BVH nearest + local normal-filtered range fallback),
#      so thin parts (ears, lips, eyelids, fingers) never snap across walls.
#   3. Iterative surface-hugging tangential relaxation (rest-edge-weighted so
#      planned bend/face loop spacing stays intact while removing bunching),
#      open-border curve relaxation, anti-fold pass, and mirror enforcement.
#
# Regions (`region` face attribute and `trino_regions`), open borders, vertex
# connectivity and mirror symmetry of `base` are preserved.
import bmesh
import bpy
import json
import math
import time
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

_WT_DEFAULT_SKIP = ("eyeball_l", "eyeball_r", "mouth_bag")
_WT_BAD_CORNER = (30.0, 150.0)


def _wt_obj(ref):
    if isinstance(ref, str):
        o = bpy.data.objects.get(ref)
        if o is None:
            raise KeyError(f"object not found: {ref}")
        return o
    return ref


def _wt_copy_obj(src, name):
    old = bpy.data.objects.get(name)
    if old is not None:
        old_me = old.data
        bpy.data.objects.remove(old, do_unlink=True)
        if old_me and old_me.users == 0:
            bpy.data.meshes.remove(old_me)
    me = src.data.copy()
    me.name = name
    o = bpy.data.objects.new(name, me)
    o.matrix_world = src.matrix_world.copy()
    for k in src.keys():
        if k.startswith("trino_"):
            o[k] = src[k]
    bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    return o


def _wt_eval_target_bvh(target, to_local):
    """Evaluate `target` into `base`'s local space and return (BVHTree, verts, tris, normals)."""
    deps = bpy.context.evaluated_depsgraph_get()
    ev = target.evaluated_get(deps)
    me = ev.to_mesh()
    try:
        nv = len(me.vertices)
        co = np.empty(nv * 3, dtype=np.float64)
        me.vertices.foreach_get("co", co)
        co = co.reshape(nv, 3)
        mat = np.array(to_local @ ev.matrix_world, dtype=np.float64)
        verts = co @ mat[:3, :3].T + mat[:3, 3]
        me.calc_loop_triangles()
        nt = len(me.loop_triangles)
        tris = np.empty(nt * 3, dtype=np.int32)
        me.loop_triangles.foreach_get("vertices", tris)
        tris = tris.reshape(nt, 3)
        v0 = verts[tris[:, 0]]
        v1 = verts[tris[:, 1]]
        v2 = verts[tris[:, 2]]
        nrm = np.cross(v1 - v0, v2 - v0)
        lens = np.linalg.norm(nrm, axis=1, keepdims=True)
        nrm = np.divide(nrm, np.maximum(lens, 1e-12))
        bvh = BVHTree.FromPolygons(verts.tolist(), tris.tolist())
        return bvh, verts, tris, nrm
    finally:
        ev.to_mesh_clear()


def _wt_parse_landmarks(landmarks, base_obj):
    """Parse landmarks into (src_pts, dst_pts) float64 arrays of shape (K, 3)."""
    if landmarks is None:
        return np.zeros((0, 3), dtype=np.float64), np.zeros((0, 3), dtype=np.float64)

    def pt3(v):
        if isinstance(v, dict) and "point_m" in v:
            v = v["point_m"]
        arr = np.asarray(v, dtype=np.float64).reshape(3)
        return arr

    src_list, dst_list = [], []
    if isinstance(landmarks, tuple) and len(landmarks) == 2 and isinstance(landmarks[0], dict) and isinstance(landmarks[1], dict):
        src_d, dst_d = landmarks
        for k in sorted(src_d):
            if k in dst_d:
                src_list.append(pt3(src_d[k]))
                dst_list.append(pt3(dst_d[k]))
    elif isinstance(landmarks, dict):
        raw_joints = base_obj.get("trino_joints")
        joints = json.loads(raw_joints) if isinstance(raw_joints, str) else (dict(raw_joints) if raw_joints else {})
        for k in sorted(landmarks):
            val = landmarks[k]
            if isinstance(val, (tuple, list)) and len(val) == 2 and not isinstance(val[0], (int, float, np.floating, np.integer)):
                src_list.append(pt3(val[0]))
                dst_list.append(pt3(val[1]))
            elif k in joints:
                src_list.append(pt3(joints[k]["head"]))
                dst_list.append(pt3(val))
            else:
                raise ValueError(f"landmark {k!r}: provide (src, dst) pair or a joint name in base['trino_joints']")
    else:
        for pair in landmarks:
            a, b = pair
            src_list.append(pt3(a))
            dst_list.append(pt3(b))
    if not src_list:
        return np.zeros((0, 3), dtype=np.float64), np.zeros((0, 3), dtype=np.float64)
    return np.asarray(src_list, dtype=np.float64), np.asarray(dst_list, dtype=np.float64)


def _wt_mirror_landmarks(src, dst, tol=2e-3):
    """Add X-mirrored twin landmarks when missing so the RBF warp is X-symmetric."""
    if len(src) == 0:
        return src, dst
    out_s = list(src)
    out_d = list(dst)
    for s, d in zip(src, dst):
        if abs(s[0]) <= tol:
            continue
        ms = np.array([-s[0], s[1], s[2]], dtype=np.float64)
        md = np.array([-d[0], d[1], d[2]], dtype=np.float64)
        if not any(float(np.linalg.norm(ms - p)) < tol for p in out_s):
            out_s.append(ms)
            out_d.append(md)
    return np.asarray(out_s, dtype=np.float64), np.asarray(out_d, dtype=np.float64)


def _wt_fit_tps(src, dst, smooth=1e-4):
    """Fit a 3D thin-plate / biharmonic spline (phi(r) = r + affine polynomial).
    Returns a callable `warp(pts)` mapping (M, 3) -> (M, 3)."""
    n = len(src)
    if n == 0:
        return lambda pts: np.asarray(pts, dtype=np.float64).copy()
    if n == 1:
        delta = dst[0] - src[0]
        return lambda pts: np.asarray(pts, dtype=np.float64) + delta

    # Deduplicate near-coincident source landmarks deterministically.
    keep = []
    for i in range(n):
        if not any(float(np.linalg.norm(src[i] - src[j])) < 1e-6 for j in keep):
            keep.append(i)
    src = src[keep]
    dst = dst[keep]
    n = len(src)
    if n == 1:
        delta = dst[0] - src[0]
        return lambda pts: np.asarray(pts, dtype=np.float64) + delta

    diff = src[:, None, :] - src[None, :, :]
    K = np.linalg.norm(diff, axis=-1)
    scale = max(float(K.mean()), 1e-4)
    lam = float(smooth) * scale

    if n < 4:
        # Similarity (centroid + uniform scale) plus smooth RBF residual.
        cs, cd = src.mean(axis=0), dst.mean(axis=0)
        rs = float(np.linalg.norm(src - cs, axis=1).mean())
        rd = float(np.linalg.norm(dst - cd, axis=1).mean())
        s = rd / rs if rs > 1e-6 else 1.0
        res = dst - (cd + s * (src - cs))
        w = np.linalg.lstsq(K + np.eye(n) * max(lam, 1e-6), res, rcond=None)[0]

        def warp_small(pts):
            p = np.asarray(pts, dtype=np.float64)
            r = np.linalg.norm(p[:, None, :] - src[None, :, :], axis=-1)
            return cd + s * (p - cs) + r @ w

        return warp_small

    P = np.concatenate([np.ones((n, 1), dtype=np.float64), src], axis=1)
    A = np.zeros((n + 4, n + 4), dtype=np.float64)
    A[:n, :n] = K + np.eye(n) * lam
    A[:n, n:] = P
    A[n:, :n] = P.T
    rhs = np.zeros((n + 4, 3), dtype=np.float64)
    rhs[:n] = dst
    try:
        sol = np.linalg.solve(A, rhs)
    except np.linalg.LinAlgError:
        sol = np.linalg.lstsq(A, rhs, rcond=None)[0]
    W = sol[:n]
    C = sol[n:]  # (4, 3): row 0 translation, rows 1..4 linear

    def warp_tps(pts):
        p = np.asarray(pts, dtype=np.float64)
        out = np.empty_like(p)
        chunk = 1024
        for st in range(0, len(p), chunk):
            sub = p[st:st + chunk]
            r = np.linalg.norm(sub[:, None, :] - src[None, :, :], axis=-1)
            out[st:st + chunk] = r @ W + C[0] + sub @ C[1:]
        return out

    return warp_tps


def _wt_mirror_pairs(verts, tol=2e-4):
    """Find mirror twin across X = 0 for every vertex. Returns (is_sym, twins, center_mask)."""
    n = len(verts)
    if n == 0:
        return False, np.zeros(0, dtype=np.int32), np.zeros(0, dtype=bool)
    kd = KDTree(n)
    for i, p in enumerate(verts):
        kd.insert(Vector((float(p[0]), float(p[1]), float(p[2]))), i)
    kd.balance()
    twins = np.full(n, -1, dtype=np.int32)
    unmatched = 0
    for i, p in enumerate(verts):
        _, idx, d = kd.find(Vector((-float(p[0]), float(p[1]), float(p[2]))))
        if d <= tol:
            twins[i] = idx
        else:
            unmatched += 1
    center = (twins == np.arange(n)) & (np.abs(verts[:, 0]) <= tol)
    return unmatched == 0, twins, center


def _wt_enforce_mirror(pts, twins, center):
    """Project `pts` in place onto exact X = 0 mirror symmetry."""
    out = pts.copy()
    out[center, 0] = 0.0
    n = len(pts)
    for i in range(n):
        j = int(twins[i])
        if j <= i:
            continue
        pi, pj = pts[i], pts[j]
        if pi[0] >= pj[0]:
            x = 0.5 * (pi[0] - pj[0])
            y = 0.5 * (pi[1] + pj[1])
            z = 0.5 * (pi[2] + pj[2])
            out[i] = (x, y, z)
            out[j] = (-x, y, z)
        else:
            x = 0.5 * (pj[0] - pi[0])
            y = 0.5 * (pi[1] + pj[1])
            z = 0.5 * (pi[2] + pj[2])
            out[j] = (x, y, z)
            out[i] = (-x, y, z)
    return out


def _wt_mesh_topology(obj):
    """Read vertex positions, faces, neighbors, boundary sets, and region labels."""
    me = obj.data
    nv = len(me.vertices)
    verts = np.empty(nv * 3, dtype=np.float64)
    me.vertices.foreach_get("co", verts)
    verts = verts.reshape(nv, 3)

    faces = [tuple(p.vertices) for p in me.polygons]
    reg_names = json.loads(obj.get("trino_regions", '["none"]'))
    reg_ids = np.zeros(len(faces), dtype=np.int32)
    if "region" in me.attributes and len(faces):
        me.attributes["region"].data.foreach_get("value", reg_ids)
    face_regs = [reg_names[int(r)] if 0 <= int(r) < len(reg_names) else "none" for r in reg_ids]

    bm = bmesh.new()
    bm.from_mesh(me)
    bm.verts.ensure_lookup_table()
    bm.edges.ensure_lookup_table()
    bm.faces.ensure_lookup_table()

    nbrs = [[] for _ in range(nv)]
    b_nbrs = [[] for _ in range(nv)]
    is_boundary = np.zeros(nv, dtype=bool)
    open_edges = 0
    for e in bm.edges:
        a, b = e.verts[0].index, e.verts[1].index
        nbrs[a].append(b)
        nbrs[b].append(a)
        if e.is_boundary:
            open_edges += 1
            is_boundary[a] = True
            is_boundary[b] = True
            b_nbrs[a].append(b)
            b_nbrs[b].append(a)
    bm.free()

    v_regs = [set() for _ in range(nv)]
    for f, rname in zip(faces, face_regs):
        for vi in f:
            v_regs[vi].add(rname)

    return verts, faces, nbrs, b_nbrs, is_boundary, open_edges, reg_names, face_regs, v_regs


def _wt_vertex_normals(pts, faces, quad_arr=None):
    """Area-weighted smooth unit vertex normals."""
    n = np.zeros_like(pts)
    if quad_arr is not None and len(quad_arr) == len(faces):
        p0 = pts[quad_arr[:, 0]]
        p1 = pts[quad_arr[:, 1]]
        p2 = pts[quad_arr[:, 2]]
        p3 = pts[quad_arr[:, 3]]
        fn = np.cross(p2 - p0, p3 - p1)
        for col in range(4):
            np.add.at(n, quad_arr[:, col], fn)
    else:
        for f in faces:
            m = len(f)
            if m == 4:
                fn = np.cross(pts[f[2]] - pts[f[0]], pts[f[3]] - pts[f[1]])
            elif m == 3:
                fn = np.cross(pts[f[1]] - pts[f[0]], pts[f[2]] - pts[f[0]])
            else:
                c = pts[list(f)].mean(axis=0)
                fn = np.zeros(3)
                for k in range(m):
                    fn += np.cross(pts[f[k]] - c, pts[f[(k + 1) % m]] - c)
            for vi in f:
                n[vi] += fn
    lens = np.linalg.norm(n, axis=1, keepdims=True)
    return np.divide(n, np.maximum(lens, 1e-12))


def _wt_face_normals(pts, faces, quad_arr=None):
    """Unit face normals of `faces`."""
    if quad_arr is not None and len(quad_arr) == len(faces):
        fn = np.cross(pts[quad_arr[:, 2]] - pts[quad_arr[:, 0]], pts[quad_arr[:, 3]] - pts[quad_arr[:, 1]])
        lens = np.linalg.norm(fn, axis=1, keepdims=True)
        return np.divide(fn, np.maximum(lens, 1e-12))
    out = np.zeros((len(faces), 3), dtype=np.float64)
    for i, f in enumerate(faces):
        m = len(f)
        if m == 4:
            fn = np.cross(pts[f[2]] - pts[f[0]], pts[f[3]] - pts[f[1]])
        elif m == 3:
            fn = np.cross(pts[f[1]] - pts[f[0]], pts[f[2]] - pts[f[0]])
        else:
            c = pts[list(f)].mean(axis=0)
            fn = np.zeros(3)
            for k in range(m):
                fn += np.cross(pts[f[k]] - c, pts[f[(k + 1) % m]] - c)
        ln = float(np.linalg.norm(fn))
        if ln > 1e-12:
            out[i] = fn / ln
    return out


def _wt_project_one(p, nv, bvh, tri_normals, max_dist, range_radius, normal_dot):
    """Project one vertex `p` with vertex normal `nv` onto `bvh` checking normal agreement.
    Returns (ok, projected_point, target_normal)."""
    pv = Vector((float(p[0]), float(p[1]), float(p[2])))
    n_vec = Vector((float(nv[0]), float(nv[1]), float(nv[2])))
    if n_vec.length < 1e-8:
        loc, nrm, idx, _ = bvh.find_nearest(pv, max_dist)
        if loc is None:
            return False, p, nv
        return True, np.array([loc.x, loc.y, loc.z]), tri_normals[idx]
    n_vec.normalize()
    n_arr = np.array([n_vec.x, n_vec.y, n_vec.z], dtype=np.float64)

    # 1. Bidirectional raycast along vertex normal.
    ray_best = None
    for sign in (1.0, -1.0):
        d = n_vec * sign
        # Start slightly back so rays hit surfaces almost coincident with p.
        origin = pv - d * 1e-4
        loc, _, idx, dist = bvh.ray_cast(origin, d, max_dist + 1e-4)
        if loc is not None and idx is not None:
            tn = tri_normals[idx]
            if float(np.dot(tn, n_arr)) >= normal_dot:
                real_d = float((loc - pv).length)
                if real_d <= max_dist and (ray_best is None or real_d < ray_best[0]):
                    ray_best = (real_d, np.array([loc.x, loc.y, loc.z], dtype=np.float64), tn)

    # 2. Global nearest point (if normal agrees).
    near_best = None
    loc, _, idx, dist = bvh.find_nearest(pv, max_dist)
    if loc is not None and idx is not None:
        tn = tri_normals[idx]
        if float(np.dot(tn, n_arr)) >= normal_dot:
            near_best = (float(dist), np.array([loc.x, loc.y, loc.z], dtype=np.float64), tn)

    if ray_best is not None and near_best is not None:
        # Prefer normal-ray hit when nearly as close as nearest to preserve ridge alignment.
        if ray_best[0] <= near_best[0] * 1.35 + 1e-4:
            return True, ray_best[1], ray_best[2]
        return True, near_best[1], near_best[2]
    if near_best is not None:
        return True, near_best[1], near_best[2]
    if ray_best is not None:
        return True, ray_best[1], ray_best[2]

    # 3. Local range search for the nearest compatible-normal triangle.
    hits = bvh.find_nearest_range(pv, range_radius)
    best = None
    for h_loc, _, h_idx, h_dist in hits:
        tn = tri_normals[h_idx]
        if float(np.dot(tn, n_arr)) >= normal_dot:
            if best is None or h_dist < best[0]:
                best = (float(h_dist), np.array([h_loc.x, h_loc.y, h_loc.z], dtype=np.float64), tn)
    if best is not None:
        return True, best[1], best[2]
    return False, p, nv


def _wt_quad_metrics(pts, faces, project_face_mask, bvh, tri_normals):
    """Compute folded face count and worst quad angle metrics."""
    # Build face adjacency for normal-flip check.
    edge_faces = {}
    for fi, f in enumerate(faces):
        m = len(f)
        for k in range(m):
            a, b = f[k], f[(k + 1) % m]
            ek = (a, b) if a < b else (b, a)
            edge_faces.setdefault(ek, []).append(fi)
    fnrms = _wt_face_normals(pts, faces)

    lo, hi = _WT_BAD_CORNER
    folded = 0
    bad_quads = 0
    quad_count = 0
    worst = {"face": -1, "min_angle_deg": 90.0, "max_angle_deg": 90.0, "max_skew_deg": 0.0}

    for fi, f in enumerate(faces):
        m = len(f)
        is_folded = False
        if m == 4:
            quad_count += 1
            v = [pts[i] for i in f]
            fn = np.cross(v[2] - v[0], v[3] - v[1])
            fn_len = float(np.linalg.norm(fn))
            angles = []
            for k in range(4):
                a = v[(k + 1) % 4] - v[k]
                b = v[k - 1] - v[k]
                la, lb = float(np.linalg.norm(a)), float(np.linalg.norm(b))
                if la < 1e-10 or lb < 1e-10 or fn_len < 1e-12:
                    angles.append(0.0)
                    is_folded = True
                    continue
                cos_t = max(-1.0, min(1.0, float(np.dot(a, b)) / (la * lb)))
                deg = math.degrees(math.acos(cos_t))
                if float(np.dot(np.cross(a, b), fn)) < 0.0:
                    deg = 360.0 - deg
                angles.append(deg)
            amin, amax = min(angles), max(angles)
            if amax > 180.0 + 1e-3 or amin < 1e-3:
                is_folded = True
            if amin < lo or amax > hi:
                bad_quads += 1
            skew = max(abs(a - 90.0) for a in angles)
            if skew > worst["max_skew_deg"]:
                worst = {
                    "face": fi,
                    "min_angle_deg": round(amin, 2),
                    "max_angle_deg": round(amax, 2),
                    "max_skew_deg": round(skew, 2),
                }

        # Check local normal inversion against all adjacent faces on outer surface.
        if not is_folded and project_face_mask[fi]:
            adj_sum = np.zeros(3)
            adj_n = 0
            for k in range(m):
                a, b = f[k], f[(k + 1) % m]
                ek = (a, b) if a < b else (b, a)
                for other in edge_faces.get(ek, ()):
                    if other != fi and project_face_mask[other]:
                        adj_sum += fnrms[other]
                        adj_n += 1
            if adj_n > 0:
                alen = float(np.linalg.norm(adj_sum))
                if alen > 1e-6 and float(np.dot(fnrms[fi], adj_sum / alen)) < -0.35:
                    # Confirm against target normal as well so sharp valid ridges aren't false positives.
                    fc = pts[list(f)].mean(axis=0)
                    _, _, tidx, _ = bvh.find_nearest(Vector((float(fc[0]), float(fc[1]), float(fc[2]))))
                    if tidx is not None and float(np.dot(fnrms[fi], tri_normals[tidx])) < -0.15:
                        is_folded = True
        if is_folded:
            folded += 1

    worst["bad_share"] = round(bad_quads / quad_count, 4) if quad_count else 0.0
    return folded, worst


def _wt_propagate_cavity(pts, warped, cavity_mask, nbrs):
    """Smoothly shift interior cavity vertices (mouth_bag, rear eye-socket cap) by the
    harmonic interpolation of their boundary seam's displacement from `warped`."""
    cavity_ids = np.flatnonzero(cavity_mask)
    if len(cavity_ids) == 0:
        return pts
    delta = pts - warped
    # Keep fixed deltas on non-cavity vertices; solve harmonic Laplacian on cavity vertices.
    cav_delta = np.zeros_like(delta)
    cav_delta[~cavity_mask] = delta[~cavity_mask]
    # Initialize cavity vertices with mean of seam deltas for fast convergence.
    seam_deltas = []
    for vi in cavity_ids:
        for nb in nbrs[vi]:
            if not cavity_mask[nb]:
                seam_deltas.append(delta[nb])
    if seam_deltas:
        cav_delta[cavity_mask] = np.mean(seam_deltas, axis=0)
    for _ in range(30):
        nxt = cav_delta.copy()
        for vi in cavity_ids:
            ns = nbrs[vi]
            if ns:
                nxt[vi] = cav_delta[ns].mean(axis=0)
        cav_delta = nxt
    out = pts.copy()
    out[cavity_mask] = warped[cavity_mask] + cav_delta[cavity_mask]
    return out


def wrap(
    base,
    target,
    landmarks=None,
    *,
    out=None,
    smooth=1e-4,
    normal_dot=0.25,
    max_dist=None,
    relax_iters=10,
    relax_step=0.35,
    mirror=None,
    skip_project=_WT_DEFAULT_SKIP,
    freeze_borders=False,
):
    """Wrap `base`'s quad topology onto `target` via:
      1. 3D thin-plate spline (RBF) warp through `landmarks`,
      2. normal-checked nearest-surface projection onto `target`,
      3. surface-hugging tangential relaxation keeping loops even.

    Keeps `base`'s connectivity, `region` face attribute, `trino_regions`,
    open borders, and X = 0 mirror symmetry (auto-detected when `mirror=None`).
    Updates `trino_joints` through the same landmark warp.

    `landmarks` accepts:
      - list of `(src_pt, dst_pt)` pairs,
      - dict `{name: (src_pt, dst_pt)}`,
      - tuple `(src_dict, dst_dict)` of matching landmark tables,
      - dict `{joint_name: dst_pt}` matched against `base["trino_joints"]`.

    Returns a dict of measured numbers:
      `object`, `distance_mean_mm`, `distance_p95_mm`, `distance_worst_mm`,
      `folded_faces`, `worst_quad`, `symmetry_mm`, `open_edges`, `regions`,
      `landmarks`, `seconds`.
    """
    t0 = time.perf_counter()
    base_obj = _wt_obj(base)
    target_obj = _wt_obj(target)
    if base_obj.type != "MESH" or target_obj.type != "MESH":
        raise ValueError("wrap requires mesh objects for base and target")

    obj = _wt_copy_obj(base_obj, out) if out else base_obj
    if obj.data.users > 1:
        obj.data = obj.data.copy()

    verts0, faces, nbrs, b_nbrs, is_boundary, open_edges, reg_names, face_regs, v_regs = _wt_mesh_topology(obj)
    nv = len(verts0)
    if nv == 0:
        raise ValueError(f"{obj.name}: base mesh has no vertices")

    # Auto-detect base symmetry across X = 0.
    is_sym, twins, center = _wt_mirror_pairs(verts0)
    use_mirror = is_sym if mirror is None else bool(mirror)
    if use_mirror and not is_sym:
        # Allow mirroring when requested only if every vertex can be paired within 2 mm.
        is_sym2, twins, center = _wt_mirror_pairs(verts0, tol=2e-3)
        use_mirror = is_sym2

    # Build target BVH in `obj`'s local space.
    bpy.context.view_layer.update()
    to_local = obj.matrix_world.inverted()
    bvh, _, _, tri_normals = _wt_eval_target_bvh(target_obj, to_local)

    # Identify rigid eyeballs and interior cavities (mouth_bag + rear eye-socket cap).
    skip_set = set(skip_project or ())
    rigid_groups = {}
    cavity_mask = np.zeros(nv, dtype=bool)

    eye_centers = {}
    eye_radii = {}
    for ename in ("eyeball_l", "eyeball_r"):
        if ename in skip_set:
            eids = [i for i in range(nv) if v_regs[i] and v_regs[i].issubset({ename})]
            if eids:
                rigid_groups[ename] = np.asarray(eids, dtype=np.int32)
                c_e = verts0[rigid_groups[ename]].mean(axis=0)
                eye_centers[ename[-1]] = c_e
                eye_radii[ename[-1]] = float(np.linalg.norm(verts0[rigid_groups[ename]] - c_e, axis=1).mean())

    for i in range(nv):
        regs = v_regs[i]
        if not regs:
            continue
        if regs.issubset(skip_set) and not any(r in rigid_groups for r in regs):
            cavity_mask[i] = True
        # Inner lip seam touching mouth_bag: stays tucked inside when target has no carved mouth cavity.
        if "mouth_bag" in skip_set and "mouth_bag" in regs and "lips" in regs:
            cavity_mask[i] = True
        # Rear eye-socket closure behind the eyelid rim: keep tucked behind the eyeball.
        for side in ("l", "r"):
            if side in eye_centers and regs.issubset({f"lid_{side}"}):
                if verts0[i, 1] > eye_centers[side][1] - 0.35 * eye_radii[side]:
                    cavity_mask[i] = True

    rigid_mask = np.zeros(nv, dtype=bool)
    for ids in rigid_groups.values():
        rigid_mask[ids] = True
    project_mask = ~(rigid_mask | cavity_mask)

    # ---- Step 1: Landmark thin-plate spline (RBF) warp ----------------------
    src_lm, dst_lm = _wt_parse_landmarks(landmarks, obj)
    if use_mirror and len(src_lm):
        src_lm, dst_lm = _wt_mirror_landmarks(src_lm, dst_lm)
    warp_fn = _wt_fit_tps(src_lm, dst_lm, smooth=smooth)

    warped = warp_fn(verts0)
    # Keep eyeballs spherical via center warp + local uniform Jacobian scale.
    for ename, ids in rigid_groups.items():
        c0 = verts0[ids].mean(axis=0)
        c1 = warp_fn(c0[None, :])[0]
        eps = 1e-3
        axes = np.eye(3) * eps
        jac = (warp_fn(c0[None, :] + axes) - warp_fn(c0[None, :] - axes)) / (2.0 * eps)
        det = abs(float(np.linalg.det(jac)))
        sc = det ** (1.0 / 3.0) if det > 1e-9 else 1.0
        warped[ids] = c1 + (verts0[ids] - c0) * sc

    if use_mirror:
        warped = _wt_enforce_mirror(warped, twins, center)

    # Update `trino_joints` through the same RBF warp.
    raw_joints = obj.get("trino_joints")
    if raw_joints and len(src_lm):
        joints = json.loads(raw_joints) if isinstance(raw_joints, str) else dict(raw_joints)
        jnames = list(joints.keys())
        jpts = []
        for jn in jnames:
            jpts.append(joints[jn]["head"])
            jpts.append(joints[jn]["tail"])
        if jpts:
            wpts = warp_fn(np.asarray(jpts, dtype=np.float64))
            for idx, jn in enumerate(jnames):
                joints[jn]["head"] = [round(float(c), 6) for c in wpts[2 * idx]]
                joints[jn]["tail"] = [round(float(c), 6) for c in wpts[2 * idx + 1]]
            obj["trino_joints"] = json.dumps(joints)

    # Compute local edge lengths and rest-proportional neighbor weights on the warped mesh.
    pts = warped.copy()
    bbox_diag = float(np.linalg.norm(pts.max(axis=0) - pts.min(axis=0)))
    proj_max = float(max_dist) if max_dist is not None else max(0.025, min(0.22, 0.14 * bbox_diag))

    local_edge = np.zeros(nv, dtype=np.float64)
    rest_weights = []
    for i in range(nv):
        ns = nbrs[i]
        if not ns:
            rest_weights.append(np.zeros(0, dtype=np.float64))
            local_edge[i] = 0.01
            continue
        lens = np.linalg.norm(warped[ns] - warped[i], axis=1)
        local_edge[i] = float(lens.mean())
        inv = 1.0 / np.maximum(lens, 1e-4)
        w_inv = inv / inv.sum()
        w_uni = np.full(len(ns), 1.0 / len(ns), dtype=np.float64)
        # Blend rest-proportional and uniform weights: evens out kinks while preserving bend/eye ring spacing.
        rest_weights.append(0.65 * w_inv + 0.35 * w_uni)

    proj_ids = np.flatnonzero(project_mask)
    quad_arr = np.asarray(faces, dtype=np.int32) if faces and all(len(f) == 4 for f in faces) else None
    target_nrms = _wt_vertex_normals(pts, faces, quad_arr)

    def project_all(cur_pts, alpha=1.0):
        vn = _wt_vertex_normals(cur_pts, faces, quad_arr)
        nxt = cur_pts.copy()
        tn_out = target_nrms.copy()
        for i in proj_ids:
            # Cap reach by local edge size so fine facial/ear/finger vertices never jump across the skull.
            v_max = min(proj_max, max(0.020, 6.0 * local_edge[i]))
            rr = min(v_max, max(0.012, 2.2 * local_edge[i]))
            ok, q, tn = _wt_project_one(cur_pts[i], vn[i], bvh, tri_normals, v_max, rr, normal_dot)
            if ok:
                nxt[i] = (1.0 - alpha) * cur_pts[i] + alpha * q
                tn_out[i] = tn
        return nxt, tn_out

    def relax_once(cur_pts, surf_nrms, step):
        nxt = cur_pts.copy()
        for i in proj_ids:
            if is_boundary[i]:
                if freeze_borders or len(b_nbrs[i]) != 2:
                    continue
                avg = 0.5 * (cur_pts[b_nbrs[i][0]] + cur_pts[b_nbrs[i][1]])
                d = avg - cur_pts[i]
                n = surf_nrms[i]
                dt = d - n * float(np.dot(d, n))
                nxt[i] = cur_pts[i] + step * 0.5 * dt
            else:
                ns = nbrs[i]
                if not ns:
                    continue
                avg = rest_weights[i] @ cur_pts[ns]
                d = avg - cur_pts[i]
                n = surf_nrms[i]
                dt = d - n * float(np.dot(d, n))
                nxt[i] = cur_pts[i] + step * dt
        return nxt

    # ---- Step 2: Progressive surface projection -----------------------------
    for alpha in (0.55, 0.85, 1.0):
        pts, target_nrms = project_all(pts, alpha=alpha)
        pts = relax_once(pts, target_nrms, step=relax_step * 0.5)
        if use_mirror:
            pts = _wt_enforce_mirror(pts, twins, center)

    # ---- Step 3: Surface-hugging tangential relax ---------------------------
    for _ in range(int(relax_iters)):
        pts = relax_once(pts, target_nrms, step=relax_step)
        pts, target_nrms = project_all(pts, alpha=1.0)
        if use_mirror:
            pts = _wt_enforce_mirror(pts, twins, center)

    # Untangle any remaining folded quad locally and snap back to surface.
    project_face_mask = np.array([all(project_mask[vi] for vi in f) for f in faces], dtype=bool)
    for _ in range(4):
        bad_verts = set()
        for fi, f in enumerate(faces):
            if len(f) != 4 or not project_face_mask[fi]:
                continue
            v = [pts[i] for i in f]
            fn = np.cross(v[2] - v[0], v[3] - v[1])
            fn_len = float(np.linalg.norm(fn))
            for k in range(4):
                a = v[(k + 1) % 4] - v[k]
                b = v[k - 1] - v[k]
                if fn_len < 1e-12 or float(np.dot(np.cross(a, b), fn)) <= 0.0:
                    bad_verts.update(f)
                    break
        if not bad_verts:
            break
        nxt = pts.copy()
        for vi in bad_verts:
            if not project_mask[vi] or (is_boundary[vi] and freeze_borders):
                continue
            ns = b_nbrs[vi] if (is_boundary[vi] and len(b_nbrs[vi]) == 2) else nbrs[vi]
            if ns:
                nxt[vi] = 0.5 * pts[vi] + 0.5 * pts[ns].mean(axis=0)
        pts = nxt
        pts, target_nrms = project_all(pts, alpha=1.0)
        if use_mirror:
            pts = _wt_enforce_mirror(pts, twins, center)

    # Propagate seam displacement cleanly into interior cavities (mouth_bag, rear lid).
    if np.any(cavity_mask):
        pts = _wt_propagate_cavity(pts, warped, cavity_mask, nbrs)
        if use_mirror:
            pts = _wt_enforce_mirror(pts, twins, center)

    # Final untangle pass over any folded non-rigid quad (including cavity seams).
    for _ in range(16):
        bad_corners = {}
        for fi, f in enumerate(faces):
            if len(f) != 4 or any(rigid_mask[vi] for vi in f):
                continue
            v = [pts[i] for i in f]
            fn = np.cross(v[2] - v[0], v[3] - v[1])
            fn_len = float(np.linalg.norm(fn))
            for k in range(4):
                a = v[(k + 1) % 4] - v[k]
                b = v[k - 1] - v[k]
                if fn_len < 1e-12 or float(np.dot(np.cross(a, b), fn)) <= 0.0:
                    # Pull the reflex corner toward the midpoint of its two quad neighbors.
                    bad_corners.setdefault(f[k], []).append(0.5 * (v[(k + 1) % 4] + v[k - 1]))
                    for vi in f:
                        bad_corners.setdefault(vi, [])
        if not bad_corners:
            break
        nxt = pts.copy()
        for vi, pulls in bad_corners.items():
            if rigid_mask[vi] or (is_boundary[vi] and freeze_borders):
                continue
            if pulls:
                target_p = np.mean(pulls, axis=0)
                nxt[vi] = 0.25 * pts[vi] + 0.75 * target_p
            else:
                ns = b_nbrs[vi] if (is_boundary[vi] and len(b_nbrs[vi]) == 2) else nbrs[vi]
                if ns:
                    nxt[vi] = 0.5 * pts[vi] + 0.5 * pts[ns].mean(axis=0)
        pts = nxt
        if use_mirror:
            pts = _wt_enforce_mirror(pts, twins, center)

    # Write final positions back to mesh; connectivity, regions, borders untouched.
    obj.data.vertices.foreach_set("co", pts.astype(np.float32).ravel())
    obj.data.update()
    bpy.context.view_layer.update()

    # ---- Measure distance, folded faces, worst quad, symmetry ---------------
    # Evaluate distance on every projectable outer vertex and face center.
    sample_pts = [pts[i] for i in proj_ids]
    for fi, f in enumerate(faces):
        if project_face_mask[fi]:
            sample_pts.append(pts[list(f)].mean(axis=0))
    dists_mm = np.empty(len(sample_pts), dtype=np.float64)
    for k, p in enumerate(sample_pts):
        _, _, _, d = bvh.find_nearest(Vector((float(p[0]), float(p[1]), float(p[2]))))
        dists_mm[k] = float(d) * 1000.0 if d is not None else float("inf")

    folded_faces, worst_quad = _wt_quad_metrics(pts, faces, project_face_mask, bvh, tri_normals)

    sym_mm = None
    if use_mirror:
        kd = KDTree(nv)
        for i, p in enumerate(pts):
            kd.insert(Vector((float(p[0]), float(p[1]), float(p[2]))), i)
        kd.balance()
        sym_mm = round(max(float(kd.find(Vector((-float(p[0]), float(p[1]), float(p[2]))))[2]) for p in pts) * 1000.0, 4)

    elapsed = time.perf_counter() - t0
    return {
        "object": obj.name,
        "distance_mean_mm": round(float(dists_mm.mean()), 3),
        "distance_p95_mm": round(float(np.percentile(dists_mm, 95)), 3),
        "distance_worst_mm": round(float(dists_mm.max()), 3),
        "folded_faces": int(folded_faces),
        "worst_quad": worst_quad,
        "mirror": bool(use_mirror),
        "symmetry_mm": sym_mm,
        "open_edges": int(open_edges),
        "regions": len([r for r in reg_names if r != "none"]),
        "landmarks": int(len(src_lm)),
        "seconds": round(elapsed, 3),
    }


def cap_part(obj, drop=("eyeball_l", "eyeball_r"), out=None):
    """Close open border loops (and optionally drop loose interior regions such as
    eyeballs) on a standalone wrapped part so `cargo xtask model inspect --topology
    --strict --profile bends` can validate it before joining onto a body.
    When `out` is given, caps a copy and leaves the open-bordered part untouched."""
    src = _wt_obj(obj)
    dst = _wt_copy_obj(src, out) if out else src
    if dst.data.users > 1:
        dst.data = dst.data.copy()

    drop_set = set(drop or ())
    if drop_set and "region" in dst.data.attributes:
        names = json.loads(dst.get("trino_regions", '["none"]'))
        drop_ids = {i for i, n in enumerate(names) if n in drop_set}
        if drop_ids:
            vals = [0] * len(dst.data.polygons)
            dst.data.attributes["region"].data.foreach_get("value", vals)
            bm = bmesh.new()
            bm.from_mesh(dst.data)
            bm.faces.ensure_lookup_table()
            kill = [bm.faces[i] for i, rid in enumerate(vals) if rid in drop_ids]
            if kill:
                bmesh.ops.delete(bm, geom=kill, context="FACES")
                loose = [v for v in bm.verts if not v.link_faces]
                if loose:
                    bmesh.ops.delete(bm, geom=loose, context="VERTS")
            bm.to_mesh(dst.data)
            bm.free()

    bm = bmesh.new()
    bm.from_mesh(dst.data)
    bm.edges.ensure_lookup_table()
    b_edges = [e for e in bm.edges if e.is_boundary]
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
        n = len(ring)
        for i in range(n):
            try:
                bm.faces.new((ring[i], ring[(i + 1) % n], cv))
            except ValueError:
                pass
    if b_edges:
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(dst.data)
    bm.free()
    dst.data.update()
    return dst

