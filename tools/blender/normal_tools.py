# Edited shading normals and toon vertex attributes for Blender -> Trino
# (issue #400, ADR 0115).
#
# Load alongside the other art tools:
#   exec(open(r"<repo>/tools/blender/normal_tools.py", encoding="utf-8").read(), ns)
#
# `normals_from(obj, proxy, mask, fade)` copies smooth normals from a simple
# shape (a Blender mesh proxy or an analytical sphere/ellipsoid dict) onto a
# masked region of `obj`, fading across the boundary so stylized faces show one
# clean shadow line across the cheek instead of noisy bump shadows.
#
# `face_sphere(t)` builds the head-fitted sphere specification from a
# `body_tools.py` proportions table `t`.
#
# `paint_toon_attrs(obj, ramp_rule, line_rule)` writes glTF-exported `_RAMP`
# and `_LINE` float attributes (0.5 = neutral ramp bias, 0.0 = zero outline at
# eyes and mouth).
import bpy
import json
import math
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree


FACE_NORMAL_REGIONS = (
    "face",
    "jaw",
    "socket_l",
    "socket_r",
    "lid_l",
    "lid_r",
    "mouth_ring",
    "lips",
)

FACE_LINE_ZERO_REGIONS = (
    "eyeball_l",
    "eyeball_r",
    "iris_l",
    "iris_r",
    "pupil_l",
    "pupil_r",
    "eye_light_l",
    "eye_light_r",
    "lid_l",
    "lid_r",
    "socket_l",
    "socket_r",
    "lashes",
    "lashes_l",
    "lashes_r",
    "brows",
    "brow_l",
    "brow_r",
    "lips",
    "mouth_ring",
    "mouth_bag",
)


def _nt_regions(obj):
    me = obj.data
    n = len(me.polygons)
    names = json.loads(obj.get("trino_regions", '["none"]'))
    if "region" not in me.attributes or n == 0:
        return ["none"] * n
    idx = np.zeros(n, dtype=np.int32)
    me.attributes["region"].data.foreach_get("value", idx)
    return [names[i] if 0 <= i < len(names) else "none" for i in idx]


def _nt_unit(v):
    n = np.linalg.norm(v, axis=-1, keepdims=True)
    return np.where(n > 1e-8, v / np.maximum(n, 1e-8), np.array([0.0, -1.0, 0.0]))


def _nt_sample_proxy(proxy, points):
    """Return unit normals of `proxy` at `points` (N, 3) in object space."""
    if isinstance(proxy, dict):
        center = np.asarray(proxy["center"], dtype=np.float64)
        if "radii" in proxy:
            radii = np.asarray(proxy["radii"], dtype=np.float64)
        else:
            r = float(proxy.get("radius", 1.0))
            radii = np.array([r, r, r], dtype=np.float64)
        inv_r2 = 1.0 / np.maximum(radii * radii, 1e-10)
        return _nt_unit((points - center) * inv_r2)

    if isinstance(proxy, str):
        proxy = bpy.data.objects[proxy]

    deps = bpy.context.evaluated_depsgraph_get()
    eval_obj = proxy.evaluated_get(deps)
    pme = eval_obj.to_mesh()
    try:
        pme.polygons.foreach_set("use_smooth", [True] * len(pme.polygons))
        tree = BVHTree.FromObject(eval_obj, deps)
        mat = proxy.matrix_world
        inv = mat.inverted()
        nmat = mat.to_3x3().inverted().transposed()
        vcos = np.array([list(v.co) for v in pme.vertices], dtype=np.float64)
        vnrms = np.array([list(v.normal) for v in pme.vertices], dtype=np.float64)
        polys = [list(p.vertices) for p in pme.polygons]
        out = np.zeros((len(points), 3), dtype=np.float64)
        for i, pt in enumerate(points):
            local_pt = inv @ Vector((float(pt[0]), float(pt[1]), float(pt[2])))
            loc, fn, fi, _ = tree.find_nearest(local_pt)
            if fi is None or fi < 0 or fi >= len(polys):
                out[i] = [0.0, -1.0, 0.0]
                continue
            verts = polys[fi]
            # Inverse-distance smooth interpolation across polygon vertices
            # (exact on spheres/convex hulls without faceting).
            p_arr = np.array([loc.x, loc.y, loc.z], dtype=np.float64)
            d = np.linalg.norm(vcos[verts] - p_arr, axis=1)
            if d.min() < 1e-7:
                n_loc = vnrms[verts[int(np.argmin(d))]]
            else:
                w = 1.0 / d
                n_loc = (vnrms[verts] * w[:, None]).sum(axis=0)
            n_w = nmat @ Vector((float(n_loc[0]), float(n_loc[1]), float(n_loc[2])))
            if n_w.length > 1e-8:
                n_w.normalize()
                out[i] = [n_w.x, n_w.y, n_w.z]
            else:
                out[i] = [fn.x, fn.y, fn.z]
        return _nt_unit(out)
    finally:
        eval_obj.to_mesh_clear()


def _nt_connected_component(me, seed_verts):
    """All vertex indices reachable from `seed_verts` across polygon edges."""
    adj = [[] for _ in range(len(me.vertices))]
    for p in me.polygons:
        vs = p.vertices
        m = len(vs)
        for k in range(m):
            a, b = vs[k], vs[(k + 1) % m]
            adj[a].append(b)
            adj[b].append(a)
    seen = set(seed_verts)
    stack = list(seed_verts)
    while stack:
        cur = stack.pop()
        for nb in adj[cur]:
            if nb not in seen:
                seen.add(nb)
                stack.append(nb)
    return seen


def face_sphere(t):
    """Head-fitted sphere proxy dict for `normals_from`, from a `body_tools.py`
    proportions table `t`. Centered behind the skull middle at lower-face
    height so overhead and front lights illuminate the face cleanly while side
    lights sweep one continuous shadow line across the cheek."""
    lm = t["landmarks"]
    chin_z = lm["chin"][2]
    top_z = lm["skull_top"][2]
    H = top_z - chin_z
    cy = lm["skull_top"][1] + 0.06 * H
    cz = chin_z + 0.38 * H
    r = 0.50 * H
    return {"center": (0.0, cy, cz), "radii": (r * 1.15, r * 1.05, r * 1.35)}


def face_normal_mask(t):
    """Mask callable for `normals_from` covering the front-of-head skin
    (including cheek/temple sides of `scalp` in front of the ears) while
    leaving hair, eyes, brows, lashes and the back of the skull untouched."""
    lm = t["landmarks"]
    chin_z = lm["chin"][2]
    top_z = lm["skull_top"][2]
    H = top_z - chin_z
    side_y = lm["skull_top"][1] - 0.005 * t["head_scale"]
    hair_z = chin_z + 0.72 * H
    core = set(FACE_NORMAL_REGIONS)

    def mask(region, pos, normal):
        if region in core:
            return 1.0
        if region == "scalp" and pos[1] < side_y and pos[2] < hair_z:
            # Smoothly fade out near the ears / hairline.
            wy = max(0.0, min(1.0, (side_y - pos[1]) / (0.025 * t["head_scale"])))
            wz = max(0.0, min(1.0, (hair_z - pos[2]) / (0.030 * t["head_scale"])))
            return wy * wz
        return 0.0

    return mask


def normals_from(obj, proxy, mask=None, fade=0.025):
    """Transfer smooth normals from `proxy` onto `obj` inside `mask`, fading
    smoothly over `fade` meters along the same mesh island.

    `proxy`: a Blender mesh object (or its name) or an analytical sphere dict
    `{"center": (x, y, z), "radii": (rx, ry, rz)}` (or `"radius": r`).
    `mask`: `None` (whole mesh), a region name or iterable of region names, or
    a callable `mask(region, pos, normal) -> float` in `[0, 1]`.
    """
    if isinstance(obj, str):
        obj = bpy.data.objects[obj]
    me = obj.data
    n_verts = len(me.vertices)
    n_loops = len(me.loops)
    if n_loops == 0:
        return {"loops_edited": 0, "max_angle_deg": 0.0, "mean_angle_deg": 0.0}

    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    me.update()

    # Vertex coordinates in world space (for proxy sampling) and object space.
    vco = np.zeros(n_verts * 3, dtype=np.float64)
    me.vertices.foreach_get("co", vco)
    vco = vco.reshape(-1, 3)

    mat = np.array(obj.matrix_world, dtype=np.float64)
    vco_w = vco @ mat[:3, :3].T + mat[:3, 3]
    proxy_vn = _nt_sample_proxy(proxy, vco_w)
    # Transform proxy normals back to object space.
    inv_nmat = np.linalg.inv(mat[:3, :3]).T
    proxy_vn_obj = _nt_unit(proxy_vn @ inv_nmat.T)

    # Current smooth vertex normals as baseline.
    base_vn = np.zeros(n_verts * 3, dtype=np.float64)
    me.vertices.foreach_get("normal", base_vn)
    base_vn = _nt_unit(base_vn.reshape(-1, 3))

    regions = _nt_regions(obj)
    loop_weights = np.zeros(n_loops, dtype=np.float64)

    if mask is None:
        loop_weights[:] = 1.0
    elif callable(mask):
        for p, r in zip(me.polygons, regions):
            for li in p.loop_indices:
                vi = me.loops[li].vertex_index
                w = float(mask(r, vco[vi], base_vn[vi]))
                loop_weights[li] = max(0.0, min(1.0, w))
    else:
        wanted = {mask} if isinstance(mask, str) else set(mask)
        masked_verts = set()
        for p, r in zip(me.polygons, regions):
            if r in wanted:
                for li in p.loop_indices:
                    loop_weights[li] = 1.0
                    masked_verts.add(me.loops[li].vertex_index)
        if fade > 0.0 and masked_verts:
            island = _nt_connected_component(me, masked_verts)
            src = vco[sorted(masked_verts)]
            fade_w = {}
            for vi in island:
                if vi in masked_verts:
                    fade_w[vi] = 1.0
                else:
                    d = float(np.linalg.norm(src - vco[vi], axis=1).min())
                    if d < fade:
                        t = 1.0 - d / fade
                        # Smoothstep fade across the border.
                        fade_w[vi] = t * t * (3.0 - 2.0 * t)
            for p, r in zip(me.polygons, regions):
                if r in wanted:
                    continue
                for li in p.loop_indices:
                    w = fade_w.get(me.loops[li].vertex_index, 0.0)
                    if w > loop_weights[li]:
                        loop_weights[li] = w

    loop_normals = []
    angles = []
    for p in me.polygons:
        for li in p.loop_indices:
            vi = me.loops[li].vertex_index
            w = loop_weights[li]
            b = base_vn[vi]
            if w <= 1e-6:
                loop_normals.append((float(b[0]), float(b[1]), float(b[2])))
                continue
            t = proxy_vn_obj[vi]
            blended = b * (1.0 - w) + t * w
            ln = float(np.linalg.norm(blended))
            if ln > 1e-8:
                blended /= ln
            else:
                blended = t
            dot = float(np.clip(np.dot(b, blended), -1.0, 1.0))
            angles.append(math.degrees(math.acos(dot)))
            loop_normals.append((float(blended[0]), float(blended[1]), float(blended[2])))

    me.normals_split_custom_set(loop_normals)
    me.update()
    return {
        "loops_edited": len(angles),
        "max_angle_deg": round(max(angles) if angles else 0.0, 2),
        "mean_angle_deg": round(sum(angles) / len(angles) if angles else 0.0, 2),
    }


def paint_toon_attrs(obj, ramp_rule=None, line_rule=None):
    """Write glTF custom attributes `_RAMP` and `_LINE` (FLOAT on CORNER) onto
    `obj` by `(region, center, normal)` rules.

    Defaults: `_RAMP = 0.5` (neutral bias), `_LINE = 1.0` (full outline).
    """
    if isinstance(obj, str):
        obj = bpy.data.objects[obj]
    me = obj.data
    regions = _nt_regions(obj)
    n_verts = len(me.vertices)
    vco = np.zeros(n_verts * 3, dtype=np.float64)
    me.vertices.foreach_get("co", vco)
    vco = vco.reshape(-1, 3)

    if ramp_rule is not None:
        attr = me.attributes.get("_RAMP") or me.attributes.new("_RAMP", 'FLOAT', 'CORNER')
        vals = np.full(len(me.loops), 0.5, dtype=np.float32)
        for p, r in zip(me.polygons, regions):
            c = vco[list(p.vertices)].mean(axis=0)
            n = np.array(p.normal, dtype=np.float64)
            v = float(max(0.0, min(1.0, ramp_rule(r, c, n))))
            for li in p.loop_indices:
                vals[li] = v
        attr.data.foreach_set("value", vals)

    if line_rule is not None:
        attr = me.attributes.get("_LINE") or me.attributes.new("_LINE", 'FLOAT', 'CORNER')
        vals = np.full(len(me.loops), 1.0, dtype=np.float32)
        for p, r in zip(me.polygons, regions):
            c = vco[list(p.vertices)].mean(axis=0)
            n = np.array(p.normal, dtype=np.float64)
            v = float(max(0.0, min(1.0, line_rule(r, c, n))))
            for li in p.loop_indices:
                vals[li] = v
        attr.data.foreach_set("value", vals)
    return obj
