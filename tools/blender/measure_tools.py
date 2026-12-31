# Read-only geometric measurement helpers for Trino assets in Blender.
#
# Load once per session (functions live in bpy.app.driver_namespace):
#   import bpy; exec(open(r"<repo>/tools/blender/measure_tools.py", encoding="utf-8").read(),
#                    bpy.app.driver_namespace)
#
# Every helper reads evaluated meshes into temporary numpy / BVH structures and
# NEVER modifies the scene or leaves any datablocks behind. Every answer is a
# compact JSON-serialisable dict in centimetres, in the model's own axes
# (object space of the root, Z up, front = -Y), with a stated `precision_cm`.
#
#   parts(objs=None)                  -> bounding boxes, centers, tris, loose islands
#   section(obj, axis_or_dir, at, near=None) -> exact plane/mesh cut (loops, width, depth, area, perimeter)
#   sections(obj, bone_or_ab, n=5)    -> n perpendicular sections along a segment or bone
#   distance(obj, point)              -> signed distance (negative inside), nearest point + face
#   field(obj, plane, cells=20, ...)  -> signed distance grid (refuses > 40x40)
#   gap(a, b, solid=None)             -> smallest gap (>0) or deepest overlap (<0) and where
#   symmetry(obj, axis='X')           -> worst difference between sides and where
#   ground(obj, tol=0.2)              -> lowest points and contact area
#   thickness(obj, below=1.0)         -> inward-ray wall thickness clusters below limit
#   text(result)                      -> compact human/agent-readable summary (a few lines)
#
# An object with no parent answers in world space (what the export writes); a child in
# its root's axes. Two objects of different roots meet in world space.
import bpy, json, math
import numpy as np
from mathutils import Matrix, Vector
from mathutils.geometry import closest_point_on_tri, intersect_ray_tri
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

M_TO_CM = 100.0
PRECISION_CM = 0.01
_AXES = {"X": np.array([1.0, 0.0, 0.0]), "Y": np.array([0.0, 1.0, 0.0]), "Z": np.array([0.0, 0.0, 1.0])}


def _r(x, nd=3):
    return round(float(x), nd)


def _v3(v, nd=3):
    return [_r(v[0], nd), _r(v[1], nd), _r(v[2], nd)]


def _get_obj(obj):
    if isinstance(obj, str):
        o = bpy.data.objects.get(obj)
        if o is None:
            raise KeyError(f"object not found: {obj}")
        return o
    return obj


def _root_of(obj):
    r = obj
    while r.parent is not None:
        r = r.parent
    return r


def _rigid_inv(obj):
    loc, rot, _ = obj.matrix_world.decompose()
    frame = Matrix.Translation(loc) @ rot.to_matrix().to_4x4()
    return frame.inverted()


def _model_frame_inv(objs):
    """Return transform from world space into the shared root's unscaled object
    space (Z up, front = -Y). Unparented standalone objects use world space."""
    if not objs:
        return Matrix.Identity(4)
    has_parent = any(o.parent is not None for o in objs)
    if has_parent:
        roots = {_root_of(o) for o in objs}
        if len(roots) == 1:
            return _rigid_inv(next(iter(roots)))
    return Matrix.Identity(4)


def _eval_mesh_cm(obj, frame_inv=None):
    """Evaluate `obj` into `(verts_cm, tris)` numpy arrays without mutating the scene."""
    obj = _get_obj(obj)
    if frame_inv is None:
        frame_inv = _model_frame_inv([obj])
    depsgraph = bpy.context.evaluated_depsgraph_get()
    eval_obj = obj.evaluated_get(depsgraph)
    me = eval_obj.to_mesh()
    try:
        nv = len(me.vertices)
        if nv == 0:
            return np.zeros((0, 3), dtype=np.float64), np.zeros((0, 3), dtype=np.int32)
        coords = np.empty(nv * 3, dtype=np.float64)
        me.vertices.foreach_get("co", coords)
        coords = coords.reshape(nv, 3)
        mat = np.array(frame_inv @ eval_obj.matrix_world, dtype=np.float64)
        verts = (coords @ mat[:3, :3].T + mat[:3, 3]) * M_TO_CM
        me.calc_loop_triangles()
        nt = len(me.loop_triangles)
        if nt == 0:
            tris = np.zeros((0, 3), dtype=np.int32)
        else:
            tris = np.empty(nt * 3, dtype=np.int32)
            me.loop_triangles.foreach_get("vertices", tris)
            tris = tris.reshape(nt, 3)
        return verts, tris
    finally:
        eval_obj.to_mesh_clear()


def _bvh_from_arrays(verts, tris):
    if len(tris) == 0:
        return BVHTree.FromPolygons([], [])
    return BVHTree.FromPolygons(verts.tolist(), tris.tolist())


def _is_closed_tris(verts, tris):
    """No open border. Corners meet by position: an imported .glb is split at its hard edges."""
    if len(tris) == 0:
        return False
    _, weld = np.unique(np.round(verts, 3), axis=0, return_inverse=True)
    tris = weld.reshape(-1)[tris]
    tris = tris[(tris[:, 0] != tris[:, 1]) & (tris[:, 1] != tris[:, 2]) & (tris[:, 2] != tris[:, 0])]
    e0 = tris[:, [0, 1]]
    e1 = tris[:, [1, 2]]
    e2 = tris[:, [2, 0]]
    edges = np.concatenate([e0, e1, e2], axis=0)
    edges = np.sort(edges, axis=1)
    _, counts = np.unique(edges, axis=0, return_counts=True)
    return bool(np.all(counts >= 2))


def _loose_islands_count(nv, tris):
    if len(tris) == 0:
        return 0
    parent = list(range(nv))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    used = set()
    for a, b, c in tris.tolist():
        used.add(a)
        used.add(b)
        used.add(c)
        ra, rb, rc = find(a), find(b), find(c)
        if ra != rb:
            parent[rb] = ra
        if ra != rc:
            parent[rc] = ra
    return len({find(v) for v in used})


def _ray_dirs_7():
    """Seven fixed irrational unit directions (Fibonacci sphere, offset from axes)."""
    dirs = []
    ga = math.pi * (3.0 - math.sqrt(5.0))
    for i in range(7):
        z = 1.0 - (2.0 * (i + 0.37)) / 7.0
        r = math.sqrt(max(0.0, 1.0 - z * z))
        theta = ga * (i + 0.53)
        dirs.append(Vector((r * math.cos(theta), r * math.sin(theta), z)).normalized())
    return dirs


_RAYS7 = _ray_dirs_7()


def _winding_inside(pts, verts, tris, bvh=None):
    """Robust inside/outside test. Exact solid-angle generalized winding number
    for meshes up to 12k tris, and 7-ray parity majority fallback above that."""
    pts = np.asarray(pts, dtype=np.float64).reshape(-1, 3)
    n = len(pts)
    if n == 0 or len(tris) == 0:
        return np.zeros(n, dtype=bool)
    # Fast AABB rejection: points outside the mesh's bounding box cannot be inside.
    lo = verts.min(axis=0) - 1e-4
    hi = verts.max(axis=0) + 1e-4
    cand_mask = np.all((pts >= lo) & (pts <= hi), axis=1)
    cand_idx = np.nonzero(cand_mask)[0]
    if len(cand_idx) == 0:
        return np.zeros(n, dtype=bool)
    sub_pts = pts[cand_idx]
    m = len(sub_pts)
    nt = len(tris)
    if nt <= 12000:
        a = verts[tris[:, 0]]
        b = verts[tris[:, 1]]
        c = verts[tris[:, 2]]
        sub_in = np.zeros(m, dtype=bool)
        chunk = max(1, 200000 // max(nt, 1))
        for start in range(0, m, chunk):
            p = sub_pts[start:start + chunk, None, :]  # (C, 1, 3)
            va = a[None, :, :] - p
            vb = b[None, :, :] - p
            vc = c[None, :, :] - p
            la = np.linalg.norm(va, axis=-1)
            lb = np.linalg.norm(vb, axis=-1)
            lc = np.linalg.norm(vc, axis=-1)
            cr = np.cross(vb, vc)
            num = np.einsum("ijk,ijk->ij", va, cr)
            dab = np.einsum("ijk,ijk->ij", va, vb)
            dbc = np.einsum("ijk,ijk->ij", vb, vc)
            dca = np.einsum("ijk,ijk->ij", vc, va)
            den = la * lb * lc + dab * lc + dbc * la + dca * lb
            omega = 2.0 * np.arctan2(num, den)
            w = omega.sum(axis=1) / (4.0 * math.pi)
            sub_in[start:start + chunk] = np.abs(w) > 0.5
        inside = np.zeros(n, dtype=bool)
        inside[cand_idx] = sub_in
        return inside
    if bvh is None:
        bvh = _bvh_from_arrays(verts, tris)
    out = np.zeros(n, dtype=bool)
    eps = 1e-4
    for i in cand_idx:
        pt = pts[i]
        votes = 0
        origin0 = Vector((float(pt[0]), float(pt[1]), float(pt[2])))
        for d in _RAYS7:
            origin = origin0
            hits = 0
            for _ in range(64):
                loc, _, _, _ = bvh.ray_cast(origin, d)
                if loc is None:
                    break
                hits += 1
                origin = loc + d * eps
            if hits % 2 == 1:
                votes += 1
        out[i] = votes >= 4
    return out


def _signed_distances(pts, verts, tris, bvh):
    pts = np.asarray(pts, dtype=np.float64).reshape(-1, 3)
    inside = _winding_inside(pts, verts, tris, bvh)
    out = np.empty(len(pts), dtype=np.float64)
    nearest = np.empty((len(pts), 3), dtype=np.float64)
    normals = np.empty((len(pts), 3), dtype=np.float64)
    faces = np.empty(len(pts), dtype=np.int32)
    for i, p in enumerate(pts):
        loc, nrm, idx, dist = bvh.find_nearest(Vector((float(p[0]), float(p[1]), float(p[2]))))
        if loc is None:
            out[i] = float("inf")
            nearest[i] = 0.0
            normals[i] = 0.0
            faces[i] = -1
        else:
            sd = 0.0 if dist < 1e-6 else (-dist if inside[i] else dist)
            out[i] = sd
            nearest[i] = (loc.x, loc.y, loc.z)
            normals[i] = (nrm.x, nrm.y, nrm.z)
            faces[i] = idx
    return out, inside, nearest, normals, faces


def _plane_basis(normal):
    n = np.asarray(normal, dtype=np.float64)
    ln = float(np.linalg.norm(n))
    if ln < 1e-12:
        raise ValueError("plane normal cannot be zero")
    n = n / ln
    # u runs along the floor and v upwards, so a front or side cut reads upright.
    if abs(n[2]) > 0.999:
        u, v = _AXES["X"].copy(), _AXES["Y"].copy()
    elif abs(n[0]) > 0.999:
        u, v = _AXES["Y"].copy(), _AXES["Z"].copy()
    elif abs(n[1]) > 0.999:
        u, v = _AXES["X"].copy(), _AXES["Z"].copy()
    else:
        u = np.cross(_AXES["Z"], n)
        u /= np.linalg.norm(u)
        v = np.cross(n, u)
    v /= np.linalg.norm(v)
    return u, v, n


def _resolve_axis_plane(axis_or_dir, at):
    if isinstance(axis_or_dir, str):
        key = axis_or_dir.upper()
        if key in _AXES:
            n = _AXES[key].copy()
        elif key in ("XY", "YX"):
            n = _AXES["Z"].copy()
        elif key in ("XZ", "ZX"):
            n = _AXES["Y"].copy()
        elif key in ("YZ", "ZY"):
            n = _AXES["X"].copy()
        else:
            raise ValueError(f"unknown axis/plane: {axis_or_dir}")
    else:
        n = np.asarray(axis_or_dir, dtype=np.float64)
        n = n / np.linalg.norm(n)
    if isinstance(at, (int, float, np.floating, np.integer)):
        origin = n * float(at)
    else:
        origin = np.asarray(at, dtype=np.float64).reshape(3)
    return origin, n


def _intersect_plane_tris(verts, tris, origin, normal, strict_pos=True):
    """Exact triangle-plane intersection using a half-open sign partition so
    planes passing directly through interior edge loops produce clean single segments."""
    if len(tris) == 0:
        return []
    d = (verts - origin) @ normal
    d0 = d[tris[:, 0]]
    d1 = d[tris[:, 1]]
    d2 = d[tris[:, 2]]
    if strict_pos:
        s0, s1, s2 = d0 >= 0.0, d1 >= 0.0, d2 >= 0.0
    else:
        s0, s1, s2 = d0 > 0.0, d1 > 0.0, d2 > 0.0
    cross = ~((s0 == s1) & (s1 == s2))
    idx = np.nonzero(cross)[0]
    segs = []
    for ti in idx:
        i0, i1, i2 = int(tris[ti, 0]), int(tris[ti, 1]), int(tris[ti, 2])
        vv = (verts[i0], verts[i1], verts[i2])
        dd = (float(d[i0]), float(d[i1]), float(d[i2]))
        ss = (bool(s0[ti]), bool(s1[ti]), bool(s2[ti]))
        pts = []
        for a, b in ((0, 1), (1, 2), (2, 0)):
            if ss[a] != ss[b]:
                # Always from the lower vertex: both triangles of an edge get the same bits.
                if (i0, i1, i2)[a] > (i0, i1, i2)[b]:
                    a, b = b, a
                denom = dd[b] - dd[a]
                t = 0.0 if abs(denom) < 1e-15 else -dd[a] / denom
                t = max(0.0, min(1.0, t))
                pts.append(vv[a] + t * (vv[b] - vv[a]))
        if len(pts) == 2:
            segs.append((pts[0], pts[1]))
    return segs


def _stitch_segments(segs, tol=1e-4):
    """Weld segment endpoints within `tol` cm and walk closed loops / open polylines."""
    if not segs:
        return []
    inv = 1.0 / tol
    key_to_id = {}
    coords = []

    def vid(p):
        k = (int(round(p[0] * inv)), int(round(p[1] * inv)), int(round(p[2] * inv)))
        i = key_to_id.get(k)
        if i is None:
            i = len(coords)
            key_to_id[k] = i
            coords.append(p)
        return i

    edges = []
    adj = {}
    seen_e = set()
    for p0, p1 in segs:
        a, b = vid(p0), vid(p1)
        if a == b:
            continue
        ek = (a, b) if a < b else (b, a)
        if ek in seen_e:
            continue
        seen_e.add(ek)
        eid = len(edges)
        edges.append((a, b))
        adj.setdefault(a, []).append((eid, b))
        adj.setdefault(b, []).append((eid, a))

    used = [False] * len(edges)
    chains = []
    # Open chains first (start from degree-1 vertices).
    for start_v, nbrs in list(adj.items()):
        if len(nbrs) != 1:
            continue
        eid, nxt = nbrs[0]
        if used[eid]:
            continue
        used[eid] = True
        seq = [start_v, nxt]
        cur = nxt
        while True:
            moved = False
            for ne, nv in adj.get(cur, ()):
                if not used[ne]:
                    used[ne] = True
                    seq.append(nv)
                    cur = nv
                    moved = True
                    break
            if not moved:
                break
        chains.append((False, [coords[i] for i in seq]))

    # Closed loops from remaining edges.
    for eid, (a, b) in enumerate(edges):
        if used[eid]:
            continue
        used[eid] = True
        seq = [a, b]
        cur = b
        closed = False
        while True:
            moved = False
            for ne, nv in adj.get(cur, ()):
                if not used[ne]:
                    used[ne] = True
                    if nv == seq[0]:
                        closed = True
                        moved = False
                        break
                    seq.append(nv)
                    cur = nv
                    moved = True
                    break
            if not moved:
                break
        if not closed and len(seq) >= 3:
            for ne, nv in adj.get(cur, ()):
                if nv == seq[0]:
                    closed = True
                    break
        chains.append((closed, [coords[i] for i in seq]))
    return chains


def parts(objs=None):
    """List mesh parts: name, size, center, bounds, triangles and loose islands (cm)."""
    if objs is None:
        picked = [o for o in bpy.context.scene.objects if o.type == 'MESH']
    elif isinstance(objs, (str, bpy.types.Object)):
        root = _get_obj(objs)
        picked = []

        def walk(o):
            if o.type == 'MESH':
                picked.append(o)
            for c in o.children:
                walk(c)

        walk(root)
    else:
        picked = [_get_obj(o) for o in objs]
        picked = [o for o in picked if o.type == 'MESH']

    frame_inv = _model_frame_inv(picked)
    items = []
    total_tris = 0
    for o in picked:
        verts, tris = _eval_mesh_cm(o, frame_inv)
        if len(verts):
            lo = verts.min(axis=0)
            hi = verts.max(axis=0)
            size = hi - lo
            center = 0.5 * (lo + hi)
        else:
            lo = hi = size = center = np.zeros(3)
        nt = int(len(tris))
        total_tris += nt
        items.append({
            "name": o.name,
            "size_cm": _v3(size),
            "center_cm": _v3(center),
            "min_cm": _v3(lo),
            "max_cm": _v3(hi),
            "triangles": nt,
            "vertices": int(len(verts)),
            "loose_islands": _loose_islands_count(len(verts), tris),
        })
    return {
        "kind": "parts",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "count": len(items),
        "total_triangles": total_tris,
        "parts": items,
    }


def _loop_rank(pu, pv, closed, p):
    """Sort key of a cut outline for the point `p` (in the plane): the outline that holds
    the point first, then the nearest one."""
    a = np.stack([pu, pv], axis=1)
    b = np.roll(a, -1, axis=0)
    if not closed:
        a, b = a[:-1], b[:-1]
    ab = b - a
    t = np.clip(np.einsum("ij,ij->i", p - a, ab) / np.maximum(np.einsum("ij,ij->i", ab, ab), 1e-18), 0.0, 1.0)
    dist = float(np.linalg.norm(a + t[:, None] * ab - p, axis=1).min())
    if not closed:
        return (1, dist)
    up = (a[:, 1] > p[1]) != (b[:, 1] > p[1])
    dy = np.where(up, b[:, 1] - a[:, 1], 1.0)
    right = up & (p[0] < a[:, 0] + (p[1] - a[:, 1]) * ab[:, 0] / dy)
    return (0 if int(right.sum()) % 2 else 1, dist)


def section(obj, axis_or_dir, at, near=None):
    """Exact plane/mesh intersection in cm: closed outlines, width, depth, area,
    perimeter. Returns every loop cut by the plane; `near` (3D point in cm) picks the one
    around the point, else the nearest."""
    o = _get_obj(obj)
    verts, tris = _eval_mesh_cm(o)
    origin, normal = _resolve_axis_plane(axis_or_dir, at)
    u, v, n = _plane_basis(normal)
    segs = _intersect_plane_tris(verts, tris, origin, n, strict_pos=True)
    if not segs and len(verts):
        d = (verts - origin) @ n
        if float(d.min()) >= -1e-6 and float(d.min()) <= 1e-6:
            segs = _intersect_plane_tris(verts, tris, origin, n, strict_pos=False)
    chains = _stitch_segments(segs)
    loops = []
    ranks = []
    if near is not None:
        rel_near = np.asarray(near, dtype=np.float64).reshape(3) - origin
        p_near = np.array([rel_near @ u, rel_near @ v])
    for closed, pts in chains:
        arr = np.asarray(pts, dtype=np.float64)
        rel = arr - origin
        pu = rel @ u
        pv = rel @ v
        width = float(pu.max() - pu.min())
        depth = float(pv.max() - pv.min())
        diffs = np.diff(arr, axis=0)
        perim = float(np.linalg.norm(diffs, axis=1).sum())
        if closed and len(arr) >= 3:
            perim += float(np.linalg.norm(arr[0] - arr[-1]))
            area = 0.5 * abs(float(np.dot(pu, np.roll(pv, -1)) - np.dot(pv, np.roll(pu, -1))))
        else:
            area = 0.0
        center = arr.mean(axis=0)
        if near is not None:
            ranks.append(_loop_rank(pu, pv, closed and len(arr) >= 3, p_near))
        loops.append({
            "closed": bool(closed),
            "width_cm": _r(width),
            "depth_cm": _r(depth),
            "area_cm2": _r(area),
            "perimeter_cm": _r(perim),
            "center_cm": _v3(center),
            "vertex_count": len(arr),
            "outline_cm": [_v3(p) for p in arr],
        })
    total_loops = len(loops)
    if ranks:
        loops = [loops[min(range(total_loops), key=lambda i: ranks[i])]]
    loops.sort(key=lambda lp: (-lp["area_cm2"], -lp["perimeter_cm"]))
    primary = loops[0] if loops else None
    return {
        "kind": "section",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "origin_cm": _v3(origin),
        "normal": _v3(n, 4),
        "u_axis": _v3(u, 4),
        "v_axis": _v3(v, 4),
        "loop_count": len(loops),
        "total_loops_cut": total_loops,
        "closed": primary["closed"] if primary else False,
        "width_cm": primary["width_cm"] if primary else 0.0,
        "depth_cm": primary["depth_cm"] if primary else 0.0,
        "area_cm2": primary["area_cm2"] if primary else 0.0,
        "perimeter_cm": primary["perimeter_cm"] if primary else 0.0,
        "center_cm": primary["center_cm"] if primary else _v3(origin),
        "loops": loops,
    }


def _resolve_bone_segment_cm(obj, bone_or_ab, frame_inv):
    if not isinstance(bone_or_ab, str):
        a, b = bone_or_ab
        return np.asarray(a, dtype=np.float64).reshape(3), np.asarray(b, dtype=np.float64).reshape(3)
    name = bone_or_ab
    # Check custom property `trino_joints` first (meters in object space).
    raw = obj.get("trino_joints")
    if raw:
        joints = json.loads(raw) if isinstance(raw, str) else dict(raw)
        if name in joints:
            j = joints[name]
            mat = frame_inv @ obj.matrix_world
            a = mat @ Vector(j["head"])
            b = mat @ Vector(j["tail"])
            return np.array([a.x, a.y, a.z]) * M_TO_CM, np.array([b.x, b.y, b.z]) * M_TO_CM
    # Check Armature modifier or parent Armature.
    arm = None
    for m in obj.modifiers:
        if m.type == 'ARMATURE' and m.object is not None:
            arm = m.object
            break
    if arm is None and obj.parent is not None and obj.parent.type == 'ARMATURE':
        arm = obj.parent
    if arm is not None:
        pb = arm.pose.bones.get(name) if arm.pose else None
        if pb is not None:
            mat = frame_inv @ arm.matrix_world
            a = mat @ pb.head
            b = mat @ pb.tail
            return np.array([a.x, a.y, a.z]) * M_TO_CM, np.array([b.x, b.y, b.z]) * M_TO_CM
        db = arm.data.bones.get(name)
        if db is not None:
            mat = frame_inv @ arm.matrix_world
            a = mat @ db.head_local
            b = mat @ db.tail_local
            return np.array([a.x, a.y, a.z]) * M_TO_CM, np.array([b.x, b.y, b.z]) * M_TO_CM
    raise KeyError(f"bone or joint not found on {obj.name}: {name}")


def sections(obj, bone_or_ab, n=5):
    """n perpendicular cross-sections evenly spaced along a bone or (a, b) segment (cm)."""
    if int(n) < 1:
        raise ValueError("n must be >= 1")
    o = _get_obj(obj)
    frame_inv = _model_frame_inv([o])
    a, b = _resolve_bone_segment_cm(o, bone_or_ab, frame_inv)
    diff = b - a
    length = float(np.linalg.norm(diff))
    if length < 1e-9:
        raise ValueError("section segment has zero length")
    axis = diff / length
    rows = []
    for i in range(int(n)):
        t = (i + 0.5) / float(n)
        pt = a + t * diff
        s = section(o, axis, pt, near=pt)
        rows.append({
            "t": _r(t, 4),
            "at_cm": _v3(pt),
            "closed": s["closed"],
            "width_cm": s["width_cm"],
            "depth_cm": s["depth_cm"],
            "area_cm2": s["area_cm2"],
            "perimeter_cm": s["perimeter_cm"],
            "center_cm": s["center_cm"],
        })
    return {
        "kind": "sections",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "start_cm": _v3(a),
        "end_cm": _v3(b),
        "axis": _v3(axis, 4),
        "length_cm": _r(length),
        "count": len(rows),
        "sections": rows,
    }


def distance(obj, point):
    """Signed distance from `point` (cm) to `obj` (negative inside), plus nearest
    surface point, normal and triangle index."""
    o = _get_obj(obj)
    verts, tris = _eval_mesh_cm(o)
    bvh = _bvh_from_arrays(verts, tris)
    p = np.asarray(point, dtype=np.float64).reshape(1, 3)
    sd, inside, nearest, normals, faces = _signed_distances(p, verts, tris, bvh)
    return {
        "kind": "distance",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "point_cm": _v3(p[0]),
        "signed_cm": _r(sd[0], 4),
        "inside": bool(inside[0]),
        "nearest_cm": _v3(nearest[0]),
        "normal": _v3(normals[0], 4),
        "face": int(faces[0]),
    }


def field(obj, plane, cells=20, at=None, bounds=None):
    """Signed distance field on a 2D slice plane (cm). Refuses grids larger than 40x40."""
    if isinstance(cells, (tuple, list)):
        nu, nv = int(cells[0]), int(cells[1])
    else:
        nu = nv = int(cells)
    if nu < 1 or nv < 1 or nu > 40 or nv > 40:
        raise ValueError(f"field cells must be within 1..40 per axis, got {nu}x{nv}")

    o = _get_obj(obj)
    verts, tris = _eval_mesh_cm(o)
    bvh = _bvh_from_arrays(verts, tris)
    center = 0.5 * (verts.min(axis=0) + verts.max(axis=0)) if len(verts) else np.zeros(3)

    if isinstance(plane, dict):
        origin, normal = _resolve_axis_plane(plane.get("axis", "Z"), plane.get("at", 0.0))
    elif isinstance(plane, (tuple, list)) and len(plane) == 2 and isinstance(plane[0], str):
        origin, normal = _resolve_axis_plane(plane[0], plane[1])
    elif isinstance(plane, (tuple, list)) and len(plane) == 2 and not isinstance(plane[0], (int, float)):
        origin = np.asarray(plane[0], dtype=np.float64).reshape(3)
        normal = np.asarray(plane[1], dtype=np.float64).reshape(3)
        normal = normal / np.linalg.norm(normal)
    else:
        if at is None:
            _, n_tmp = _resolve_axis_plane(plane, 0.0)
            at_val = float(np.dot(center, n_tmp))
        else:
            at_val = at
        origin, normal = _resolve_axis_plane(plane, at_val)

    u, v, n = _plane_basis(normal)
    # Keep origin projected onto the plane at the object's center along u/v when bounds omitted.
    if bounds is None:
        if len(verts):
            rel = verts - origin
            pu = rel @ u
            pv = rel @ v
            pad_u = max(2.0, 0.15 * float(pu.max() - pu.min()))
            pad_v = max(2.0, 0.15 * float(pv.max() - pv.min()))
            u0, u1 = float(pu.min()) - pad_u, float(pu.max()) + pad_u
            v0, v1 = float(pv.min()) - pad_v, float(pv.max()) + pad_v
        else:
            u0, u1, v0, v1 = -10.0, 10.0, -10.0, 10.0
    else:
        (u0, u1), (v0, v1) = bounds

    u_vals = np.linspace(u0, u1, nu)
    v_vals = np.linspace(v0, v1, nv)
    du = float(u_vals[1] - u_vals[0]) if nu > 1 else 0.0
    dv = float(v_vals[1] - v_vals[0]) if nv > 1 else 0.0

    uu, vv = np.meshgrid(u_vals, v_vals)  # shape (nv, nu)
    pts = origin[None, :] + uu.ravel()[:, None] * u[None, :] + vv.ravel()[:, None] * v[None, :]
    sd, _, _, _, _ = _signed_distances(pts, verts, tris, bvh)
    grid = sd.reshape(nv, nu)
    return {
        "kind": "field",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "origin_cm": _v3(origin),
        "u_axis": _v3(u, 4),
        "v_axis": _v3(v, 4),
        "normal": _v3(n, 4),
        "cells": [nu, nv],
        "step_cm": [_r(du), _r(dv)],
        "u_cm": [_r(x, 2) for x in u_vals],
        "v_cm": [_r(y, 2) for y in v_vals],
        "values_cm": [[_r(val, 2) for val in row] for row in grid],
    }


def _unique_edges(tris):
    e = np.concatenate([tris[:, [0, 1]], tris[:, [1, 2]], tris[:, [2, 0]]], axis=0)
    return np.unique(np.sort(e, axis=1), axis=0)


def _nearest(bvh, p):
    loc, _, idx, dist = bvh.find_nearest(Vector((float(p[0]), float(p[1]), float(p[2]))))
    return loc, idx, dist


def _segment_pairs(p0, p1, q0, q1):
    """Closest points of every segment p against every segment q, as arrays (n, m)."""
    u = (p1 - p0)[:, None, :]
    v = (q1 - q0)[None, :, :]
    w = p0[:, None, :] - q0[None, :, :]
    a = np.maximum((u * u).sum(-1), 1e-18)
    c = np.maximum((v * v).sum(-1), 1e-18)
    b, d, e = (u * v).sum(-1), (u * w).sum(-1), (v * w).sum(-1)
    den = a * c - b * b
    s = np.where(den > 1e-12, np.clip((b * e - c * d) / np.maximum(den, 1e-12), 0.0, 1.0), 0.0)
    t = np.clip((b * s + e) / c, 0.0, 1.0)
    s = np.clip((b * t - d) / a, 0.0, 1.0)
    pa = p0[:, None, :] + s[..., None] * u
    pb = q0[None, :, :] + t[..., None] * v
    return np.linalg.norm(pa - pb, axis=-1), pa, pb


def _smallest_gap(va, ta, bvha, vb, tb, bvhb):
    """Exact distance of two meshes that do not cross: it is always between a corner and a
    face, or between two edges. Returns (distance, point on a, point on b)."""
    best = (float("inf"), np.zeros(3), np.zeros(3))
    for i in np.unique(ta):
        loc, _, d = _nearest(bvhb, va[i])
        if d < best[0]:
            best = (d, va[i], loc)
    for i in np.unique(tb):
        loc, _, d = _nearest(bvha, vb[i])
        if d < best[0]:
            best = (d, loc, vb[i])

    def near_edges(verts, tris, other):
        # An edge is no nearer than its middle's distance less half its length.
        out = []
        for i, j in _unique_edges(tris):
            _, _, d = _nearest(other, 0.5 * (verts[i] + verts[j]))
            if d - 0.5 * float(np.linalg.norm(verts[i] - verts[j])) < best[0]:
                out.append((i, j))
        return np.asarray(out, dtype=np.int64).reshape(-1, 2)

    ea, eb = near_edges(va, ta, bvhb), near_edges(vb, tb, bvha)
    if len(ea) and len(eb):
        lo_b = np.minimum(vb[eb[:, 0]], vb[eb[:, 1]])
        hi_b = np.maximum(vb[eb[:, 0]], vb[eb[:, 1]])
        for st in range(0, len(ea), 64):
            p0, p1 = va[ea[st:st + 64, 0]], va[ea[st:st + 64, 1]]
            lo, hi = np.minimum(p0, p1).min(axis=0), np.maximum(p0, p1).max(axis=0)
            box = np.linalg.norm(np.maximum(np.maximum(lo_b - hi, lo - hi_b), 0.0), axis=1)
            near = eb[box < best[0]]
            if len(near) == 0:
                continue
            d, pa, pb = _segment_pairs(p0, p1, vb[near[:, 0]], vb[near[:, 1]])
            k = np.unravel_index(int(np.argmin(d)), d.shape)
            if d[k] < best[0]:
                best = (float(d[k]), pa[k], pb[k])
    return best


def _split4(tri):
    """Every triangle (n, 3, 3) as its four halves-sized ones."""
    a, b, c = tri[:, 0], tri[:, 1], tri[:, 2]
    ab, bc, ca = 0.5 * (a + b), 0.5 * (b + c), 0.5 * (c + a)
    return np.concatenate([np.stack(t, axis=1) for t in ((a, ab, ca), (ab, b, bc), (ca, bc, c), (ab, bc, ca))])


def _deepest(verts, tris, sv, st, sbvh, tol=0.5 * PRECISION_CM):
    """Deepest point of a surface inside a solid. A triangle is split while a deeper point
    could still hide in it. Returns (depth, point, nearest point of the solid, slack):
    nothing is deeper than depth + slack."""
    best = (0.0, None, None)
    lo, hi = sv.min(axis=0), sv.max(axis=0)
    tri = verts[tris]
    tri = tri[np.all((tri.max(axis=1) >= lo) & (tri.min(axis=1) <= hi), axis=1)]
    if len(tri) == 0:
        return 0.0, None, None, 0.0
    # The deepest corner: from the farthest from the surface on, the first one that is inside.
    found = [(d, p, loc) for p in np.unique(tri.reshape(-1, 3), axis=0) for loc, _, d in (_nearest(sbvh, p),)]
    found.sort(key=lambda c: -c[0])
    for st_i in range(0, len(found), 64):
        part = found[st_i:st_i + 64]
        hits = np.nonzero(_winding_inside(np.array([c[1] for c in part]), sv, st, sbvh))[0]
        if len(hits):
            best = part[hits[0]]
            break
    budget = int(min(20000, max(3000, 4e7 / len(st))))
    while len(tri):
        mid = tri.mean(axis=1)
        radius = np.linalg.norm(tri - mid[:, None, :], axis=2).max(axis=1)
        near = [_nearest(sbvh, p) for p in mid]
        bound = np.array([n[2] for n in near]) + radius
        # Asking which side a point is on is the slow part: only where it can matter.
        ask = np.nonzero(bound > best[0] + tol)[0]
        inside = _winding_inside(mid[ask], sv, st, sbvh)
        for i, is_in in zip(ask, inside):
            loc, face, d = near[i]
            if not is_in:
                bound[i] = radius[i] - d
                continue
            if d > best[0]:
                best = (d, mid[i], loc)
            # The distance to one triangle of the solid is convex, so over this piece it is
            # largest at a corner; the depth is never more than that.
            if bound[i] > best[0] + tol:
                f = [Vector(sv[k]) for k in st[face]]
                bound[i] = min(bound[i], max((Vector(c) - closest_point_on_tri(Vector(c), *f)).length for c in tri[i]))
        budget -= len(tri)
        keep = bound > best[0] + tol
        if 4 * int(keep.sum()) > budget:
            return (*best, float(bound.max()) - best[0])
        tri = _split4(tri[keep])
    return (*best, tol)


def _crossing_point(va, ta, vb, tb, pairs):
    """A point where an edge of one triangle goes through the other, or None (they only touch)."""
    for ia, ib in pairs:
        for v0, t0, i, v1, t1, j in ((va, ta, ia, vb, tb, ib), (vb, tb, ib, va, ta, ia)):
            face = [Vector(v1[k]) for k in t1[j]]
            n = (face[1] - face[0]).cross(face[2] - face[0])
            if n.length < 1e-12:
                continue
            n.normalize()
            for e0, e1 in ((0, 1), (1, 2), (2, 0)):
                p, q = Vector(v0[t0[i][e0]]), Vector(v0[t0[i][e1]])
                s0, s1 = n.dot(p - face[0]), n.dot(q - face[0])
                if min(s0, s1) < -1e-4 and max(s0, s1) > 1e-4:
                    hit = intersect_ray_tri(*face, q - p, p, True)
                    if hit is not None:
                        return np.array(hit, dtype=np.float64)
    return None


def gap(a, b, solid=None):
    """Smallest gap (positive) or deepest overlap (negative) between `a` and `b` in cm, and
    where. Depth needs a solid: by default each closed mesh is one, so a sleeve (an open
    shell) that dips into a closed arm is measured. For an arm that is open at the wrist
    say `solid=<its name>`; with no solid only a crossing is found, with gap_cm 0."""
    oa, ob = _get_obj(a), _get_obj(b)
    frame_inv = _model_frame_inv([oa, ob])
    va, ta = _eval_mesh_cm(oa, frame_inv)
    vb, tb = _eval_mesh_cm(ob, frame_inv)
    if len(ta) == 0 or len(tb) == 0:
        raise ValueError(f"gap needs faces on both: {oa.name}, {ob.name}")
    bvha, bvhb = _bvh_from_arrays(va, ta), _bvh_from_arrays(vb, tb)
    if solid is None:
        solids = [o.name for o, v, t in ((oa, va, ta), (ob, vb, tb)) if _is_closed_tris(v, t)]
    else:
        solids = [_get_obj(solid).name]
        if solids[0] not in (oa.name, ob.name):
            raise ValueError(f"solid must be {oa.name} or {ob.name}, got {solids[0]}")
    pairs = bvha.overlap(bvhb)

    depth, pa, pb, where, slack = 0.0, None, None, None, 0.0
    if oa.name in solids:
        d, p, q, sl = _deepest(vb, tb, va, ta, bvha)
        slack = max(slack, sl)
        if d > depth:
            depth, pa, pb, where = d, q, p, p
    if ob.name in solids:
        d, p, q, sl = _deepest(va, ta, vb, tb, bvhb)
        slack = max(slack, sl)
        if d > depth:
            depth, pa, pb, where = d, p, q, p
    out = {
        "kind": "gap",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "a": oa.name,
        "b": ob.name,
        "solid": solids,
        "crossing_tris": len(pairs),
    }
    if not solids:
        out["note"] = "neither mesh is closed: an overlap has no depth here; name the solid one with solid="
    if depth > 1e-3:
        out["precision_cm"] = _r(max(PRECISION_CM, slack))
        value, overlap = -depth, True
    else:
        hit = _crossing_point(va, ta, vb, tb, pairs) if pairs else None
        overlap = hit is not None
        if overlap:
            value, pa, pb, where = 0.0, hit, hit, hit
        else:
            value, pa, pb = _smallest_gap(va, ta, bvha, vb, tb, bvhb)
            where = 0.5 * (np.asarray(pa) + np.asarray(pb))
    out["gap_cm"] = _r(value, 4)
    out["overlap"] = overlap
    out["at_a_cm"], out["at_b_cm"], out["where_cm"] = _v3(pa), _v3(pb), _v3(where)
    return out


def symmetry(obj, axis="X"):
    """Worst surface and vertex asymmetry across `axis = 0` (cm) and where."""
    o = _get_obj(obj)
    ax = axis.upper()
    if ax not in ("X", "Y", "Z"):
        raise ValueError(f"symmetry axis must be X, Y or Z, got {axis}")
    ai = {"X": 0, "Y": 1, "Z": 2}[ax]
    verts, tris = _eval_mesh_cm(o)
    if len(verts) == 0:
        return {
            "kind": "symmetry",
            "units": "cm",
            "precision_cm": PRECISION_CM,
            "object": o.name,
            "axis": ax,
            "max_diff_cm": 0.0,
            "mean_diff_cm": 0.0,
            "max_vertex_diff_cm": 0.0,
            "where_cm": [0.0, 0.0, 0.0],
        }
    bvh = _bvh_from_arrays(verts, tris)
    kd = KDTree(len(verts))
    for i, v in enumerate(verts):
        kd.insert(Vector((float(v[0]), float(v[1]), float(v[2]))), i)
    kd.balance()

    max_surf = -1.0
    sum_surf = 0.0
    worst_p = verts[0]
    worst_mirror_hit = verts[0]
    max_vdiff = 0.0
    for v in verts:
        m = v.copy()
        m[ai] = -m[ai]
        mv = Vector((float(m[0]), float(m[1]), float(m[2])))
        loc, _, _, dist = bvh.find_nearest(mv)
        d = float(dist) if loc is not None else 0.0
        sum_surf += d
        if d > max_surf:
            max_surf = d
            worst_p = v
            worst_mirror_hit = np.array([loc.x, loc.y, loc.z]) if loc is not None else m
        _, _, vd = kd.find(mv)
        if vd > max_vdiff:
            max_vdiff = float(vd)

    return {
        "kind": "symmetry",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "axis": ax,
        "max_diff_cm": _r(max_surf, 4),
        "mean_diff_cm": _r(sum_surf / len(verts), 4),
        "max_vertex_diff_cm": _r(max_vdiff, 4),
        "where_cm": _v3(worst_p),
        "mirrored_nearest_cm": _v3(worst_mirror_hit),
    }


def ground(obj, tol=0.2):
    """Lowest points and contact area within `tol` cm of the lowest vertex."""
    o = _get_obj(obj)
    verts, tris = _eval_mesh_cm(o)
    if len(verts) == 0:
        return {
            "kind": "ground",
            "units": "cm",
            "precision_cm": PRECISION_CM,
            "object": o.name,
            "min_z_cm": 0.0,
            "tol_cm": float(tol),
            "touching_area_cm2": 0.0,
            "on_zero_plane": False,
            "lowest_count": 0,
            "lowest_points_cm": [],
            "footprint_cm": {"min_xy": [0.0, 0.0], "max_xy": [0.0, 0.0], "size_xy": [0.0, 0.0]},
        }
    min_z = float(verts[:, 2].min())
    thresh = min_z + float(tol)
    low_mask = verts[:, 2] <= thresh + 1e-9
    low_pts = verts[low_mask]

    area_down = 0.0
    area_flat = 0.0
    if len(tris):
        a = verts[tris[:, 0]]
        b = verts[tris[:, 1]]
        c = verts[tris[:, 2]]
        on_ground = (a[:, 2] <= thresh + 1e-9) & (b[:, 2] <= thresh + 1e-9) & (c[:, 2] <= thresh + 1e-9)
        if np.any(on_ground):
            cr = np.cross(b[on_ground] - a[on_ground], c[on_ground] - a[on_ground])
            mag = np.linalg.norm(cr, axis=1)
            good = mag > 1e-12
            if np.any(good):
                nz = cr[good, 2] / mag[good]
                areas = 0.5 * mag[good]
                area_down = float(areas[nz < -0.5].sum())
                area_flat = float(areas[np.abs(nz) > 0.5].sum())
    touch_area = area_down if area_down > 1e-9 else area_flat

    lo_xy = low_pts[:, :2].min(axis=0)
    hi_xy = low_pts[:, :2].max(axis=0)
    # Keep up to 16 representative lowest points (sorted by z, x, y).
    order = np.lexsort((low_pts[:, 1], low_pts[:, 0], low_pts[:, 2]))
    sample = [_v3(low_pts[i]) for i in order[:16]]
    return {
        "kind": "ground",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "min_z_cm": _r(min_z, 4),
        "tol_cm": float(tol),
        "touching_area_cm2": _r(touch_area),
        "on_zero_plane": bool(abs(min_z) <= float(tol) + 1e-6),
        "lowest_count": int(len(low_pts)),
        "lowest_points_cm": sample,
        "footprint_cm": {
            "min_xy": [_r(lo_xy[0]), _r(lo_xy[1])],
            "max_xy": [_r(hi_xy[0]), _r(hi_xy[1])],
            "size_xy": [_r(hi_xy[0] - lo_xy[0]), _r(hi_xy[1] - lo_xy[1])],
        },
    }


def _cluster(points, radius):
    """Groups of indices whose points are in the same or in neighbouring cells of `radius`."""
    cells = {}
    for i, p in enumerate(points):
        cells.setdefault(tuple(int(math.floor(c / radius)) for c in p), []).append(i)
    groups = []
    while cells:
        key, group = cells.popitem()
        stack = [key]
        while stack:
            x, y, z = stack.pop()
            for k in ((x + i, y + j, z + l) for i in (-1, 0, 1) for j in (-1, 0, 1) for l in (-1, 0, 1)):
                if k in cells:
                    group += cells.pop(k)
                    stack.append(k)
        groups.append(sorted(group))
    return groups


def thickness(obj, below=1.0):
    """Wall thickness by rays inward along the normals: the places thinner than `below` cm.
    Rays start about `spacing_cm` apart; a thin spot smaller than that can be missed."""
    o = _get_obj(obj)
    verts, tris = _eval_mesh_cm(o)
    min_t, spacing = float("inf"), 0.0
    thin = []  # (triangle, thickness, point)
    if len(tris):
        bvh = _bvh_from_arrays(verts, tris)
        size = float(np.linalg.norm(verts.max(axis=0) - verts.min(axis=0)))
        tri, src = verts[tris], np.arange(len(tris))
        while True:
            radius = np.linalg.norm(tri - tri.mean(axis=1)[:, None, :], axis=2).max(axis=1)
            big = radius > max(float(below), size / 40.0)
            if not big.any() or len(tri) + 3 * int(big.sum()) > 20000:
                break
            tri = np.concatenate([tri[~big], _split4(tri[big])])
            src = np.concatenate([src[~big], np.tile(src[big], 4)])
        spacing = 2.0 * float(radius.max())
        cr = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        mags = np.linalg.norm(cr, axis=1)
        eps = 1e-3
        for i, c in enumerate(tri.mean(axis=1)):
            if mags[i] < 1e-12:
                continue
            n = Vector(cr[i] / mags[i])
            start = Vector(c)
            origin = start - n * eps
            for _ in range(8):
                loc, hn, hi, _ = bvh.ray_cast(origin, -n, 2.0 * size + 1.0)
                if loc is None:
                    break
                if hi != src[i] and hn.dot(n) < -0.1:
                    t = (loc - start).length
                    min_t = min(min_t, t)
                    if t < float(below):
                        thin.append((int(src[i]), t, c))
                    break
                origin = loc - n * eps

    clusters = []
    for group in _cluster([t[2] for t in thin], max(1.5 * float(below), 1.5 * spacing, 1.0)):
        worst = min(group, key=lambda g: thin[g][1])
        clusters.append({
            "min_cm": _r(thin[worst][1], 4),
            "mean_cm": _r(sum(thin[g][1] for g in group) / len(group), 4),
            "position_cm": _v3(thin[worst][2]),
            "faces": len({thin[g][0] for g in group}),
        })
    clusters.sort(key=lambda cl: (cl["min_cm"], cl["position_cm"]))

    return {
        "kind": "thickness",
        "units": "cm",
        "precision_cm": PRECISION_CM,
        "object": o.name,
        "below_cm": float(below),
        "min_thickness_cm": _r(min_t, 4) if math.isfinite(min_t) else None,
        "spacing_cm": _r(spacing),
        "thin_face_count": len({t[0] for t in thin}),
        "clusters": clusters,
    }


def text(result):
    """Format any measurement result as a compact, a-few-lines answer."""
    kind = result.get("kind", "")
    if kind == "parts":
        lines = [f"parts ({result['count']}, {result['total_triangles']} tris, +/-{result['precision_cm']} cm):"]
        for p in result["parts"]:
            s = p["size_cm"]
            c = p["center_cm"]
            lines.append(
                f"  {p['name']}: {s[0]:.1f}x{s[1]:.1f}x{s[2]:.1f} cm "
                f"at ({c[0]:.1f},{c[1]:.1f},{c[2]:.1f}), {p['triangles']} tris, {p['loose_islands']} island(s)"
            )
        return "\n".join(lines)
    if kind == "section":
        lines = [
            f"section {result['object']}: {result['loop_count']} loop(s) "
            f"(+/-{result['precision_cm']} cm)"
        ]
        for i, lp in enumerate(result["loops"]):
            st = "closed" if lp["closed"] else "open"
            lines.append(
                f"  [{i}] {st} w={lp['width_cm']:.2f} cm d={lp['depth_cm']:.2f} cm "
                f"area={lp['area_cm2']:.2f} cm2 perim={lp['perimeter_cm']:.2f} cm "
                f"at {lp['center_cm']}"
            )
        return "\n".join(lines)
    if kind == "sections":
        lines = [f"sections {result['object']} ({result['count']} cuts, len={result['length_cm']:.2f} cm):"]
        for s in result["sections"]:
            lines.append(
                f"  t={s['t']:.2f} at {s['at_cm']}: w={s['width_cm']:.2f} d={s['depth_cm']:.2f} cm "
                f"area={s['area_cm2']:.2f} cm2"
            )
        return "\n".join(lines)
    if kind == "distance":
        side = "inside" if result["inside"] else "outside"
        return (
            f"distance {result['object']} from {result['point_cm']}: "
            f"{result['signed_cm']:+.2f} cm ({side}, nearest {result['nearest_cm']}, face {result['face']})"
        )
    if kind == "field":
        nu, nv = result["cells"]
        u0, u1 = result["u_cm"][0], result["u_cm"][-1]
        v0, v1 = result["v_cm"][0], result["v_cm"][-1]
        lines = [
            f"field {result['object']} ({nu}x{nv} cm, negative = inside, +/-{result['precision_cm']}) "
            f"on the plane through {result['origin_cm']}",
            f"  columns: {u0:.1f}..{u1:.1f} along {result['u_axis']}; "
            f"rows: top {v1:.1f} .. bottom {v0:.1f} along {result['v_axis']}",
        ]
        for row in reversed(result["values_cm"]):
            lines.append("  " + " ".join(f"{val:+5.1f}" for val in row))
        return "\n".join(lines)
    if kind == "gap":
        if result["overlap"]:
            depth = "CROSSING"
            if result["gap_cm"]:
                depth = f"OVERLAP {result['gap_cm']:+.2f} cm (+/-{result['precision_cm']})"
            return (
                f"gap {result['a']} vs {result['b']}: {depth}"
                f" at {result['where_cm']} ({result['crossing_tris']} crossing tris)"
                + (f"; {result['note']}" if "note" in result else "")
            )
        return (
            f"gap {result['a']} vs {result['b']}: {result['gap_cm']:.2f} cm "
            f"between {result['at_a_cm']} and {result['at_b_cm']}"
        )
    if kind == "symmetry":
        return (
            f"symmetry {result['object']} ({result['axis']}): max={result['max_diff_cm']:.3f} cm "
            f"(vert={result['max_vertex_diff_cm']:.3f} cm, mean={result['mean_diff_cm']:.3f} cm) "
            f"worst at {result['where_cm']}"
        )
    if kind == "ground":
        st = "on z=0" if result["on_zero_plane"] else f"min_z={result['min_z_cm']:.2f} cm"
        return (
            f"ground {result['object']}: {st}, touching={result['touching_area_cm2']:.2f} cm2 "
            f"({result['lowest_count']} verts within {result['tol_cm']:.2f} cm)"
        )
    if kind == "thickness":
        lines = [
            f"thickness {result['object']} (<{result['below_cm']:.2f} cm): "
            f"min={result['min_thickness_cm']} cm, {len(result['clusters'])} thin cluster(s)"
        ]
        for cl in result["clusters"][:6]:
            lines.append(
                f"  min={cl['min_cm']:.2f} cm (mean {cl['mean_cm']:.2f} cm, {cl['faces']} faces) "
                f"at {cl['position_cm']}"
            )
        return "\n".join(lines)
    return json.dumps(result)
