# Building helpers (issue #371, ADR 0127): the moves that turn boxes into houses.
#
# Load (once per session), with the tools it uses:
#   ns = bpy.app.driver_namespace
#   for f in ("qa_render.py", "ref_tools.py", "trino_export.py", "arch_tools.py"):
#       exec(open(os.path.join(REPO, "tools", "blender", f), encoding="utf-8").read(), ns)
#
# Order of use: model -> foundation -> loops -> age -> stitch_corner / density -> soft_edges
# -> masks -> export (and `variant` for the consoles). `roof_edges` works on the roof
# before or after soft_edges, and so does `stitch_corner`. A helper that changes topology
# drops the mesh's masks (run `masks` last) and refuses a chamfered mesh where the order
# matters. Vertex groups are kept; a mesh with shape keys is refused. The masks are the
# point-for-point ones of the surface palette (issue #367): `_ENTRY`, `_DIRT`, `_OCCL`, `_WET`.
#
#   foundation("Wall", depth=4.0)              # lower border straight down, UVs continue
#   loops("Beam", max_len=0.5)                 # only the loops bending or painting needs
#   age("Beam", amount=0.04, seed=3)           # low-frequency bend, strongest at the foot
#   soft_edges("Step", width=0.02)             # one-segment chamfer + area-weighted normals
#   roof_edges("Roof", "Tile", rows=2, seed=1) # modeled tiles at eaves, verge and ridge
#   stitch_corner("Walls", span_m=2.0)         # walls around corners share one UV run
#   density("Walls", px_per_m=512)             # read (and set) the texel density
#   masks("Walls", entries=["plaster", "brick"])  # entry, dirt, occlusion, free (wet)
#   bake_maps("High", "Low", size=256, out="assets/shared/sprites/door")  # _n, _orm, _h
#   elevations("front.png", height_m=6.0, side="side.png")  # drawings at true scale + a 1.8 m figure
#   variant("Wall", tier="n64")                # no underground, chamfers or roof edges
#
# Every helper takes `dry_run=True` and answers a report (a dict) without changing anything;
# all are deterministic: the same input and seed give the same mesh.
#
# Names in the mesh (only the `_` ones are exported):
#   arch_under    face bool: below ground (no texel density, no console variant)
#   arch_chamfer  face bool: a soft_edges strip
#   arch_src, arch_off   point: where a chamfer vertex came from (for `variant`)
#   arch_flat     face bool: was flat-shaded before soft_edges (for `variant`)
#   _ENTRY, _DIRT, _OCCL, _WET   corner float: palette entry (an integer 0..15), dirt,
#                 occlusion (1 = open) and the free channel (wet, moss), each 0..1
# Space: Blender's (Z up, front -Y), meters, ground at z = 0, object rotation and scale applied.
import bmesh, bpy, math, os, struct, zlib
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

ARCH_UNDER = "arch_under"
ARCH_CHAMFER = "arch_chamfer"
ARCH_FLAT = "arch_flat"
ARCH_VARIANT = "arch_variant"
ARCH_SRC = "arch_src"
ARCH_OFF = "arch_off"
ARCH_ROOF_EDGE = "arch_roof_edge"
ARCH_MASKS = ("_ENTRY", "_DIRT", "_OCCL", "_WET")  # the names the engine's bake reads (TMDL `SURF`)


# ---- shared ------------------------------------------------------------------
def _arch_obj(obj):
    o = bpy.data.objects[obj] if isinstance(obj, str) else obj
    if o.type != 'MESH' or not o.data.polygons:
        raise ValueError(f"{o.name}: not a mesh with faces")
    if bpy.context.mode != 'OBJECT':
        raise ValueError("arch_tools work in Object mode")
    return o


def _arch_applied(o):
    """Helpers work in the object's own space: its rotation and scale must be applied."""
    m = o.matrix_basis.to_3x3()
    if any(abs(m[i][j] - (i == j)) > 1e-6 for i in range(3) for j in range(3)):
        raise ValueError(f"{o.name}: apply its rotation and scale first (Ctrl+A)")


def _arch_no_shape_keys(o):
    if o.data.shape_keys is not None:
        raise ValueError(f"{o.name}: it has shape keys, which rebuilding the mesh would lose or override; "
                         "apply or remove them first")


def _arch_single(o):
    if o.data.users > 1:
        o.data = o.data.copy()


def _arch_bm(o):
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.verts.ensure_lookup_table()
    bm.edges.ensure_lookup_table()
    bm.faces.ensure_lookup_table()
    return bm


def _arch_face_flag(bm, name):
    return bm.faces.layers.bool.get(name)


def _arch_new_face_flag(bm, name):
    return bm.faces.layers.bool.get(name) or bm.faces.layers.bool.new(name)


def _arch_attr_bools(me, name):
    n = len(me.polygons)
    out = np.zeros(n, bool)
    a = me.attributes.get(name)
    if a is not None and a.domain == 'FACE':
        a.data.foreach_get("value", out)
    return out


def _arch_remove_masks(me):
    found = False
    for name in ARCH_MASKS:
        a = me.attributes.get(name)
        if a is not None:
            me.attributes.remove(a)
            found = True
    return found


def _arch_drop_surf(me, report):
    if _arch_remove_masks(me):
        report.setdefault("did", []).append("dropped the masks: run masks() after topology changes")


def _arch_no_chamfer(o, what):
    if o.data.attributes.get(ARCH_SRC) is not None:
        raise ValueError(f"{o.name}: {what} before soft_edges (it moves vertices soft_edges remembers)")


def _arch_finish(o, bm, report, dry_run):
    """Write `bm` back into `o` with its elements in a fixed order."""
    report["vertices_after"], report["faces_after"] = len(bm.verts), len(bm.faces)
    report["triangles_after"] = sum(len(f.verts) - 2 for f in bm.faces)
    if dry_run:
        bm.free()
        return report
    _arch_single(o)
    bm.to_mesh(o.data)
    bm.free()
    _arch_drop_surf(o.data, report)
    _arch_canon(o)
    return report


def _arch_canon(o):
    """The same mesh with its vertices, faces and loops in an order that depends only on the
    geometry: Blender's own order after bevel or bisect may differ between two runs, and
    then so would the exported bytes. So may the last bit of the UVs and colors the bevel
    mixes, so those are put on a grid of 1/65536."""
    me = o.data
    nv = len(me.vertices)
    co = np.empty(nv * 3, np.float32)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    key = np.round(co.astype(np.float64), 5) + 0.0
    order = np.lexsort((key[:, 2], key[:, 1], key[:, 0]))
    new_of = np.empty(nv, np.int64)
    new_of[order] = np.arange(nv)
    faces = []
    for p in me.polygons:
        loops = list(p.loop_indices)
        ids = [int(new_of[me.loops[i].vertex_index]) for i in loops]
        k = ids.index(min(ids))
        faces.append((tuple(ids[k:] + ids[:k]), loops[k:] + loops[:k], p.index))
    faces.sort(key=lambda f: f[0])
    loop_order = [i for f in faces for i in f[1]]
    face_order = [f[2] for f in faces]

    normals = None
    if me.has_custom_normals:
        normals = [tuple(me.corner_normals[i].vector) for i in loop_order]
    kinds = {'FLOAT': ("value", np.float32, 1), 'INT': ("value", np.int32, 1), 'INT8': ("value", np.int32, 1),
             'BOOLEAN': ("value", bool, 1), 'FLOAT_VECTOR': ("vector", np.float32, 3),
             'FLOAT2': ("vector", np.float32, 2), 'FLOAT_COLOR': ("color", np.float32, 4),
             'BYTE_COLOR': ("color", np.float32, 4), 'QUATERNION': ("value", np.float32, 4)}
    edge_verts = [tuple(sorted((int(new_of[e.vertices[0]]), int(new_of[e.vertices[1]])))) for e in me.edges]
    saved = []
    for a in me.attributes:
        if a.name.startswith(".") or a.name in ("position", "custom_normal") or a.data_type not in kinds:
            continue
        field, dtype, ch = kinds[a.data_type]
        data = np.empty(len(a.data) * ch, dtype)
        a.data.foreach_get(field, data)
        if a.data_type in ('FLOAT2', 'FLOAT_COLOR'):
            data = (np.round(data.astype(np.float64) * 65536.0) / 65536.0 + 0.0).astype(np.float32)
        saved.append((a.name, a.data_type, a.domain, field, data.reshape(len(a.data), ch)))
    weights = [[(g.group, g.weight) for g in v.groups] for v in me.vertices]
    uv_active = me.uv_layers.active.name if me.uv_layers.active else None
    color_active = me.color_attributes.active_color.name if me.color_attributes.active_color else None
    materials = list(me.materials)
    groups = [(g.name, g.lock_weight) for g in o.vertex_groups]
    group_active = o.vertex_groups.active_index

    new = bpy.data.meshes.new(me.name)
    # Smooth unless `sharp_face` (restored below) says otherwise; the default is all flat.
    new.from_pydata(co[order].tolist(), [], [f[0] for f in faces], shade_flat=False)
    for m in materials:
        new.materials.append(m)
    new.update()
    new_edge = {tuple(sorted(e.vertices)): e.index for e in new.edges}
    for name, dtype, domain, field, data in saved:
        if domain == 'POINT':
            values = data[order]
        elif domain == 'CORNER':
            values = data[loop_order]
        elif domain == 'FACE':
            values = data[face_order]
        elif domain == 'EDGE':
            values = np.zeros((len(new.edges), data.shape[1]), data.dtype)
            for old, ends in enumerate(edge_verts):
                if ends in new_edge:
                    values[new_edge[ends]] = data[old]
        else:
            continue
        a = new.attributes.get(name) or new.attributes.new(name, dtype, domain)
        a.data.foreach_set(field, values.ravel())
    if uv_active and uv_active in new.uv_layers:
        new.uv_layers.active = new.uv_layers[uv_active]
    if color_active and color_active in new.color_attributes:
        new.color_attributes.active_color = new.color_attributes[color_active]
        new.color_attributes.render_color_index = new.color_attributes.active_color_index
    name = me.name
    o.data = new
    bpy.data.meshes.remove(me)
    new.name = name
    if groups:
        for name_, locked in groups:
            g = o.vertex_groups.get(name_) or o.vertex_groups.new(name=name_)
            g.lock_weight = False
        for i, old in enumerate(order):
            for group, weight in weights[old]:
                o.vertex_groups[group].add([i], weight, 'REPLACE')
        for name_, locked in groups:
            o.vertex_groups[name_].lock_weight = locked
        o.vertex_groups.active_index = group_active
    if normals is not None:
        new.normals_split_custom_set(normals)
    new.update()


def _arch_smoothstep(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3.0 - 2.0 * x)


def _arch_hash(ix, iy, iz, seed):
    """A 32-bit hash of lattice points, as a float in [0, 1)."""
    m = np.uint64(0xFFFFFFFF)
    h = (ix.astype(np.uint64) * np.uint64(0x8DA6B343) + iy.astype(np.uint64) * np.uint64(0xD8163841)
         + iz.astype(np.uint64) * np.uint64(0xCB1AB31F) + np.uint64((seed * 0x9E3779B1 + 1) & 0xFFFFFFFF)) & m
    h = ((h ^ (h >> np.uint64(15))) * np.uint64(0x2C1B3C6D)) & m
    h = ((h ^ (h >> np.uint64(12))) * np.uint64(0x297A2D39)) & m
    return (h ^ (h >> np.uint64(15))).astype(np.float64) / 4294967296.0


def _arch_noise(points, seed):
    """Value noise in [-1, 1] at `points` (N, 3)."""
    base = np.floor(points).astype(np.int64)
    f = points - base
    f = f * f * (3.0 - 2.0 * f)
    out = np.zeros(len(points))
    for dx in (0, 1):
        for dy in (0, 1):
            for dz in (0, 1):
                w = ((f[:, 0] if dx else 1 - f[:, 0]) * (f[:, 1] if dy else 1 - f[:, 1])
                     * (f[:, 2] if dz else 1 - f[:, 2]))
                out += w * _arch_hash(base[:, 0] + dx, base[:, 1] + dy, base[:, 2] + dz, seed)
    return out * 2.0 - 1.0


def _arch_cosine_dirs(n):
    """`n` cosine-weighted directions about +Z (Hammersley: no randomness)."""
    i = np.arange(n)
    bits = np.zeros(n)
    base, k = 0.5, i.copy()
    while k.any():
        bits += base * (k & 1)
        k >>= 1
        base *= 0.5
    u = (i + 0.5) / n
    r, phi = np.sqrt(u), 2.0 * math.pi * bits
    return np.stack([r * np.cos(phi), r * np.sin(phi), np.sqrt(1.0 - u)], axis=1)


def _arch_basis(n):
    a = Vector((1.0, 0.0, 0.0)) if abs(n.x) < 0.9 else Vector((0.0, 1.0, 0.0))
    t = n.cross(a).normalized()
    return t, n.cross(t)


def _arch_hemisphere(bvh, origin, normal, dirs, spin, distance, ground=None):
    """The share of `dirs` (about `normal`, turned by `spin` radians) that hit nothing within
    `distance`. `ground`: a height below which a plane closes the world."""
    t, b = _arch_basis(normal)
    c, s = math.cos(spin), math.sin(spin)
    t, b = t * c + b * s, b * c - t * s
    hits = 0
    for x, y, z in dirs:
        d = t * x + b * y + normal * z
        if bvh.ray_cast(origin, d, distance)[0] is not None:
            hits += 1
        elif ground is not None and d.z < -1e-6 and (ground - origin.z) / d.z < distance and origin.z > ground:
            hits += 1
    return 1.0 - hits / len(dirs)


def _arch_spin(p, seed):
    q = np.array([[round(p.x * 977.0), round(p.y * 983.0), round(p.z * 991.0)]], np.int64)
    return float(_arch_hash(q[:, 0], q[:, 1], q[:, 2], seed)[0]) * 2.0 * math.pi


def _arch_sockets(o):
    """(name, place in the object) of each `snap.*` empty."""
    return sorted(((c.name, c.matrix_local.translation.copy()) for c in o.children
                   if c.type == 'EMPTY' and c.name.startswith("snap.")), key=lambda s: s[0])


# ---- foundation ----------------------------------------------------------------
def foundation(obj, depth=4.0, eps=0.01, gap=2.5, dry_run=False):
    """Extend the lower border straight down `depth` metres, so a house stands on any slope.
    Faces at the very bottom that look down (a box's underside) go first. An opening up to
    `gap` metres wide (a door) is closed underground: in a single sheet the border goes on
    across it, in a wall with a thickness a sill on the ground line joins the two reveals. UVs continue with the texture's scale; the new faces are marked `arch_under`."""
    o = _arch_obj(obj)
    _arch_applied(o)
    _arch_no_shape_keys(o)
    _arch_no_chamfer(o, "add the foundation")
    report = {"helper": "foundation", "object": o.name, "depth_m": depth, "did": []}
    if _arch_attr_bools(o.data, ARCH_UNDER).any():
        report["did"].append("nothing: it already has a foundation")
        return report
    bm = _arch_bm(o)
    zmin = min(v.co.z for v in bm.verts)
    report["bottom_z"] = round(zmin, 4)
    bm.normal_update()
    bottoms = [f for f in bm.faces
               if f.normal.z < -0.5 and all(v.co.z <= zmin + eps for v in f.verts)]
    if bottoms:
        report["did"].append(f"removed {len(bottoms)} underside face(s)")
        bmesh.ops.delete(bm, geom=bottoms, context='FACES')
    border = [e for e in bm.edges if e.is_boundary and all(v.co.z <= zmin + eps for v in e.verts)]
    if not border:
        report["did"].append("nothing: no open lower border")
        bm.free()
        return report
    under = _arch_new_face_flag(bm, ARCH_UNDER)
    uvs = list(bm.loops.layers.uv.values())
    colors = list(bm.loops.layers.float_color.values()) + list(bm.loops.layers.color.values())
    bm.normal_update()
    sills = _arch_sills(bm, border, gap, uvs, colors)
    if sills:
        report["did"].append(f"laid {sills} sill(s) between the sides of an opening in a thick wall")
        border = [e for e in bm.edges if e.is_boundary and all(v.co.z <= zmin + eps for v in e.verts)]
    down = Vector((0.0, 0.0, -depth))
    lower = {}
    border.sort(key=lambda e: sorted(tuple(round(c, 5) for c in v.co) for v in e.verts))
    segments = [(e.link_loops[0], e.link_loops[0].link_loop_next) for e in border]
    bridges = _arch_gaps(segments, gap)
    for la, lb in segments + bridges:
        a, b = la.vert, lb.vert
        for v in (a, b):
            if v not in lower:
                lower[v] = bm.verts.new(v.co + down, v)
        new = bm.faces.new((b, a, lower[a], lower[b]), la.face)
        new[under] = True
        # Corner data: the top corners as on the faces above, the lower ones continued down.
        for nl in new.loops:
            src = la if nl.vert in (a, lower[a]) else lb
            below = nl.vert in (lower[a], lower[b])
            for layer in colors:
                nl[layer] = src[layer]
            for layer in uvs:
                uv = src[layer].uv.copy()
                coeffs = _arch_along(src.face, down) if below else None
                if coeffs is not None:
                    (i0, i1, i2), (s, t) = coeffs
                    at = src.face.loops
                    uv += (at[i1][layer].uv - at[i0][layer].uv) * s + (at[i2][layer].uv - at[i0][layer].uv) * t
                nl[layer].uv = uv
    report["did"].append(f"extended {len(border)} border edge(s) down")
    if bridges:
        report["did"].append(f"closed {len(bridges)} opening(s) underground")
    report["faces_added"] = len(border) + len(bridges)
    return _arch_finish(o, bm, report, dry_run)


def _arch_joined(face, other, n, d):
    """Whether a lintel joins two reveals: a walk from one to the other over faces that stay
    between their two planes (`n` out of the first, `d` apart). Two free-standing columns
    share no such face."""
    origin = face.verts[0].co
    seen, queue = {face}, [face]
    for f in queue:
        for e in f.edges:
            for g in e.link_faces:
                if g not in seen and all(-1e-3 <= (v.co - origin).dot(n) <= d + 1e-3 for v in g.verts):
                    if g is other:
                        return True
                    seen.add(g)
                    queue.append(g)
    return False


def _arch_sills(bm, border, gap, uvs, colors):
    """Doorways through a wall with a thickness: the two reveals face each other and their
    lower edges lie in the border, with the wall going away from the opening at all four
    ends, and a lintel joins them above. A face on the ground line between them makes the inner and the outer border two
    rings that go down on their own. Returns how many were laid."""
    at = {}
    for e in border:
        for v in e.verts:
            at.setdefault(v, []).append(e)

    def goes(v, e, toward):
        """Whether the border leaves `v` (not along `e`) along `toward`."""
        others = [x for x in at[v] if x is not e]
        return len(others) == 1 and (others[0].other_vert(v).co - v.co).normalized().dot(toward) > 0.99

    order = lambda e: sorted(tuple(round(c, 5) for c in v.co) for v in e.verts)
    border = sorted(border, key=order)
    used, laid = set(), 0
    for e in border:
        n = e.link_faces[0].normal.copy()
        if e in used or abs(n.z) > 0.3:
            continue
        a, b = e.verts
        for other in border:
            if other is e or other in used or other.link_faces[0].normal.dot(n) > -0.99:
                continue
            mid = (other.verts[0].co + other.verts[1].co - a.co - b.co) / 2.0
            d = mid.dot(n)
            if not 1e-4 < d <= gap or (mid - n * d).length > 1e-3:
                continue
            across = {v: next((w for w in other.verts if (w.co - v.co - n * d).length < 1e-3), None)
                      for v in (a, b)}
            if None in across.values():
                continue
            if not all(goes(v, e, -n) and goes(across[v], other, n) for v in (a, b)):
                continue
            if not _arch_joined(e.link_faces[0], other.link_faces[0], n, d):
                continue
            face = e.link_faces[0]
            la = e.link_loops[0]
            lb = la.link_loop_next
            p, q = la.vert, lb.vert
            new = bm.faces.new((q, p, across[p], across[q]), face)
            new.normal_update()
            if new.normal.z < 0:
                new.normal_flip()
            # The corners on this side as the reveal has them; across, as if it went on down.
            far = {across[p]: la, across[q]: lb}
            coeffs = _arch_along(face, Vector((0.0, 0.0, -d)))
            for nl in new.loops:
                src = far[nl.vert] if nl.vert in far else (la if nl.vert is p else lb)
                for layer in colors:
                    nl[layer] = src[layer]
                for layer in uvs:
                    uv = src[layer].uv.copy()
                    if nl.vert in far and coeffs is not None:
                        (i0, i1, i2), (s, t) = coeffs
                        c = face.loops
                        uv += (c[i1][layer].uv - c[i0][layer].uv) * s + (c[i2][layer].uv - c[i0][layer].uv) * t
                    nl[layer].uv = uv
            used |= {e, other}
            laid += 1
            break
    return laid


def _arch_gaps(segments, gap):
    """Openings in the lower border: pairs (loop at a, loop at b) that continue the border
    segments on both sides in a straight line, `gap` metres or less apart."""
    starts, ends = {}, {}
    for la, lb in segments:
        starts[la.vert] = (la, lb)
        ends[lb.vert] = (la, lb)
    out = []
    order = lambda v: tuple(round(c, 5) for c in v.co)
    for v in sorted((v for v in ends if v not in starts), key=order):
        la, lb = ends[v]
        ahead = (lb.vert.co - la.vert.co).normalized()
        best = None
        for w in sorted((w for w in starts if w not in ends), key=order):
            to = w.co - v.co
            wa, wb = starts[w]
            if 1e-4 < to.length <= gap and to.normalized().dot(ahead) > 0.999 \
                    and (wb.vert.co - wa.vert.co).normalized().dot(ahead) > 0.999 \
                    and (best is None or to.length < best[0]):
                best = (to.length, wa)
        if best:
            out.append((lb, best[1]))
    return out


def _arch_along(face, move):
    """`move` (projected on the face) as `s * (p1 - p0) + t * (p2 - p0)` of three of its
    corners, so any corner value can be carried along it. None for a degenerate face."""
    pts = [l.vert.co for l in face.loops]
    best, pick = 0.0, None
    for i in range(1, len(pts) - 1):
        area = (pts[i] - pts[0]).cross(pts[i + 1] - pts[0]).length
        if area > best:
            best, pick = area, (0, i, i + 1)
    if pick is None or best < 1e-10:
        return None
    e1, e2 = pts[pick[1]] - pts[pick[0]], pts[pick[2]] - pts[pick[0]]
    a, b, c = e1.dot(e1), e1.dot(e2), e2.dot(e2)
    d, e = e1.dot(move), e2.dot(move)
    det = a * c - b * b
    return pick, ((c * d - b * e) / det, (a * e - b * d) / det)


# ---- loops ---------------------------------------------------------------------
def loops(obj, max_len=0.5, axes="xyz", dry_run=False):
    """Add only the loops that bending or painting needs: along each axis in `axes`, cut the
    faces that span more than `max_len` where their vertices leave a gap wider than it.
    Underground faces ask for none (they are cut only where a neighbour's loop runs on)."""
    o = _arch_obj(obj)
    _arch_applied(o)
    _arch_no_shape_keys(o)
    _arch_no_chamfer(o, "add loops")
    if max_len <= 0:
        raise ValueError("max_len must be positive")
    report = {"helper": "loops", "object": o.name, "max_len_m": max_len, "cuts": {}, "did": []}
    bm = _arch_bm(o)
    for axis, ch in enumerate("xyz"):
        if ch not in axes:
            continue
        under = _arch_face_flag(bm, ARCH_UNDER)
        spans = []
        for f in bm.faces:
            if under is not None and f[under]:
                continue
            c = [v.co[axis] for v in f.verts]
            if max(c) - min(c) > max_len + 1e-5:
                spans.append((min(c), max(c), sorted({round(x, 4) for x in c})))
        # A cut runs through every face it crosses, so each face first counts the cuts that
        # are already inside it and asks only for what is still too wide.
        cuts = []
        for lo, hi, own in sorted(spans):
            stops = sorted({*own, *[c for c in cuts if lo + 1e-4 < c < hi - 1e-4]})
            for a, b in zip(stops, stops[1:]):
                n = math.ceil((b - a) / max_len - 1e-3)
                cuts += [a + (b - a) * k / n for k in range(1, n)]
        cuts.sort()
        for c in cuts:
            under = _arch_face_flag(bm, ARCH_UNDER)
            faces = [f for f in bm.faces
                     if min(v.co[axis] for v in f.verts) < c - 1e-5 < max(v.co[axis] for v in f.verts) - 2e-5
                     and (max(v.co[axis] for v in f.verts) - min(v.co[axis] for v in f.verts)) > 1e-4]
            geom = list(dict.fromkeys(e for f in faces for e in f.edges)) \
                + list(dict.fromkeys(v for f in faces for v in f.verts)) + faces
            normal = Vector((0.0, 0.0, 0.0))
            normal[axis] = 1.0
            bmesh.ops.bisect_plane(bm, geom=geom, plane_co=normal * c, plane_no=normal, dist=1e-5)
        if cuts:
            report["cuts"][ch] = len(cuts)
    if report["cuts"]:
        report["did"].append(f"cut loops: {report['cuts']}")
    return _arch_finish(o, bm, report, dry_run)


# ---- age -----------------------------------------------------------------------
def age(obj, amount=0.04, scale=1.5, seed=0, lock=("borders", "sockets"), falloff=0.5, top=0.3,
        socket_radius=0.3, dry_run=False):
    """Bend and lean a part a little: low-frequency noise (`scale` metres across), up to
    `amount` metres at the foot and `top * amount` at the top. Locked vertices don't move, and
    the movement fades in over `falloff` metres from them. `lock`: any of "borders" (open
    edges), "sockets" (near `snap.*` empties, and the whole end face of the part that a
    socket sits on), "x"/"y"/"z" (the two ends of the part along an axis) and vertex group
    names. Sockets on no end face (more than 5 cm inside) are named in `sockets_off_end`."""
    o = _arch_obj(obj)
    _arch_applied(o)
    _arch_no_shape_keys(o)
    report = {"helper": "age", "object": o.name, "amount_m": amount, "seed": seed, "did": []}
    me = o.data
    n = len(me.vertices)
    co = np.empty(n * 3, np.float32)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3).astype(np.float64)

    locked = np.zeros(n, bool)
    lock = (lock,) if isinstance(lock, str) else tuple(lock)
    for what in lock:
        if what == "borders":
            bm = _arch_bm(o)
            for e in bm.edges:
                if e.is_boundary:
                    for v in e.verts:
                        locked[v.index] = True
            bm.free()
        elif what == "sockets":
            lo, hi = co.min(0), co.max(0)
            for name, p in _arch_sockets(o):
                p = np.array(p)
                locked |= np.linalg.norm(co - p, axis=1) <= socket_radius
                # The end face it sits on must keep its shape, or the neighbour no longer
                # meets it: the plane across the longest of the level axes it ends.
                ends = [a for a in range(3) if hi[a] - lo[a] > 0.1
                        and min(abs(p[a] - lo[a]), abs(hi[a] - p[a])) <= 0.05]
                ends = [a for a in ends if a < 2] or ends
                if ends:
                    a = max(ends, key=lambda a: hi[a] - lo[a])
                    side = lo[a] if abs(p[a] - lo[a]) <= abs(hi[a] - p[a]) else hi[a]
                    locked |= np.abs(co[:, a] - side) <= 0.01
                else:
                    report.setdefault("sockets_off_end", []).append(name)
                    report["did"].append(f"{name} is on no end face (more than 5 cm inside): no end is locked for it")
        elif what in ("x", "y", "z"):
            a = "xyz".index(what)
            locked |= (co[:, a] <= co[:, a].min() + 0.01) | (co[:, a] >= co[:, a].max() - 0.01)
        else:
            group = o.vertex_groups.get(what)
            if group is None:
                raise ValueError(f"{o.name}: no vertex group named {what!r} to lock")
            for v in me.vertices:
                locked[v.index] |= any(g.group == group.index and g.weight > 0 for g in v.groups)
    report["locked"] = int(locked.sum())

    weight = np.ones(n)
    if locked.any():
        tree = KDTree(int(locked.sum()))
        for i, k in enumerate(np.flatnonzero(locked)):
            tree.insert(co[k], i)
        tree.balance()
        dist = np.array([tree.find(p)[2] for p in co])
        weight = _arch_smoothstep(dist / max(falloff, 1e-6))
        weight[locked] = 0.0
    ground = max(float(co[:, 2].min()), 0.0)
    height = max(float(co[:, 2].max()) - ground, 1e-6)
    t = np.clip((co[:, 2] - ground) / height, 0.0, 1.0)
    strength = amount * (top + (1.0 - top) * (1.0 - t) ** 2)

    p = co / max(scale, 1e-6)
    move = np.stack([_arch_noise(p, seed * 7 + 1), _arch_noise(p, seed * 7 + 2),
                     _arch_noise(p, seed * 7 + 3) * 0.3], axis=1)
    lean = float(_arch_hash(np.array([seed]), np.array([1]), np.array([2]), 11)[0]) * 2.0 * math.pi
    move[:, 0] += math.cos(lean) * 0.5 * (1.0 - t)
    move[:, 1] += math.sin(lean) * 0.5 * (1.0 - t)
    move *= (strength * weight)[:, None]
    # The noise and the lean add up: cut each vertex back to its own share of `amount`.
    length = np.linalg.norm(move, axis=1)
    move *= np.minimum(1.0, strength * weight / np.maximum(length, 1e-12))[:, None]
    moved = np.linalg.norm(move, axis=1)
    third = t < 1.0 / 3.0
    report["max_move_m"] = round(float(moved.max()), 4)
    report["mean_move_low_m"] = round(float(moved[third].mean()) if third.any() else 0.0, 4)
    report["mean_move_high_m"] = round(float(moved[t > 2.0 / 3.0].mean()) if (t > 2.0 / 3.0).any() else 0.0, 4)
    if not dry_run:
        _arch_single(o)
        me = o.data
        me.vertices.foreach_set("co", (co + move).astype(np.float32).ravel())
        me.update()
        report["did"].append(f"moved {int((moved > 1e-6).sum())} vertices")
    return report


# ---- soft edges ------------------------------------------------------------------
def soft_edges(obj, width=0.02, angle=30.0, dry_run=False):
    """A one-segment chamfer on every edge sharper than `angle` degrees, with vertex normals
    weighted by face area (the strips don't count where a real face touches), so the big faces
    stay flat and the thin strip carries the turn. The custom normals export as glTF NORMAL,
    which the engine bakes."""
    o = _arch_obj(obj)
    _arch_applied(o)
    _arch_no_shape_keys(o)
    _arch_no_chamfer(o, "chamfer once")
    report = {"helper": "soft_edges", "object": o.name, "width_m": width, "did": []}
    bm = _arch_bm(o)
    bm.normal_update()
    report["triangles_before"] = sum(len(f.verts) - 2 for f in bm.faces)
    sharp = [e for e in bm.edges if e.is_manifold and e.calc_face_angle(0.0) > math.radians(angle)]
    report["edges"] = len(sharp)
    bm.verts.index_update()
    orig = [v.co.copy() for v in bm.verts]
    beveled = sorted({v.index for e in sharp for v in e.verts})
    flat = _arch_new_face_flag(bm, ARCH_FLAT)
    for f in bm.faces:
        f[flat] = not f.smooth
    chamfer = _arch_new_face_flag(bm, ARCH_CHAMFER)
    if sharp:
        made = bmesh.ops.bevel(bm, geom=sharp, offset=width, offset_type='OFFSET', segments=1,
                               profile=0.5, affect='EDGES', clamp_overlap=True)
        for f in made["faces"]:
            f[chamfer] = True
    # Which original vertex each one came from: itself when it didn't move, else the
    # nearest of those on a sharp edge (the bevel's own attributes mix several).
    everywhere, turned = KDTree(len(orig)), KDTree(max(len(beveled), 1))
    for i, p in enumerate(orig):
        everywhere.insert(p, i)
    for i in beveled:
        turned.insert(orig[i], i)
    everywhere.balance()
    turned.balance()
    off = bm.verts.layers.float_vector.get(ARCH_OFF) or bm.verts.layers.float_vector.new(ARCH_OFF)
    src = bm.verts.layers.int.get(ARCH_SRC) or bm.verts.layers.int.new(ARCH_SRC)
    for v in bm.verts:
        _, i, away = everywhere.find(v.co)
        if away > 1e-6 and beveled:
            _, i, _ = turned.find(v.co)
        v[src] = i + 1
        v[off] = orig[i] - v.co
    for f in bm.faces:
        f.smooth = True
    report["did"].append(f"chamfered {len(sharp)} edge(s)")
    report["triangles_after"] = sum(len(f.verts) - 2 for f in bm.faces)
    result = _arch_finish(o, bm, report, dry_run)
    if not dry_run:
        _arch_weighted_normals(o)
    return result


def _arch_weighted_normals(o):
    """One normal per vertex: its faces weighted by area, the chamfer strips left out where a
    real face touches the vertex, so the big faces stay flat."""
    me = o.data
    chamfer = _arch_attr_bools(me, ARCH_CHAMFER)
    total = [Vector() for _ in me.vertices]
    strip = [Vector() for _ in me.vertices]
    for p in me.polygons:
        for v in p.vertices:
            (strip if chamfer[p.index] else total)[v] += p.normal * p.area
    me.normals_split_custom_set_from_vertices(
        [tuple((t if t.length > 1e-12 else s).normalized()) for t, s in zip(total, strip)])
    me.update()


# ---- roof edges ---------------------------------------------------------------------
def _arch_roof_runs(o):
    """The roof's eaves, verges and ridges as straight runs: {kind, a, b, up, normal}."""
    me = o.data
    chamfer = _arch_attr_bools(me, ARCH_CHAMFER)
    top = [p for p in me.polygons if p.normal.z > 0.1 and not chamfer[p.index]]
    edges = {}
    for p in top:
        vs = list(p.vertices)
        for i in range(len(vs)):
            a, b = vs[i], vs[(i + 1) % len(vs)]
            edges.setdefault((min(a, b), max(a, b)), []).append(p)
    segments = []
    for (a, b), faces in edges.items():
        pa, pb = me.vertices[a].co.copy(), me.vertices[b].co.copy()
        d = pb - pa
        if d.length < 1e-4:
            continue
        level = abs(d.z) < 0.02 * d.length
        if len(faces) == 2:
            f, g = faces
            ridge = level and all(c.center.z < (pa.z + pb.z) / 2 - 1e-4 for c in faces) \
                and f.normal.dot(g.normal) < 0.999
            if ridge:
                segments.append(("ridge", pa, pb, Vector((0, 0, 1)), (f.normal + g.normal).normalized()))
            continue
        face = faces[0]
        inward = face.center - (pa + pb) / 2
        inward -= d.normalized() * inward.dot(d.normalized())
        up = face.normal.cross(d.normalized())
        if up.dot(inward) < 0:
            up = -up
        if level:
            kind = "ridge" if up.z < -1e-3 else "eave"  # the top of a slope, or a low or flat edge
        else:
            kind = "verge"
        segments.append((kind, pa, pb, up.normalized(), face.normal.copy()))

    # One-sided ridges that meet at the top are one ridge; collinear segments are one run.
    merged = {}
    for kind, a, b, up, n in segments:
        d = (b - a).normalized()
        for c in d:
            if abs(c) > 1e-6:
                if c < 0:
                    d, a, b = -d, b, a
                break
        origin = a - d * a.dot(d)
        key = (kind, tuple(round(c, 3) for c in d), tuple(round(c, 3) for c in origin),
               tuple(round(c, 2) for c in n) if kind != "ridge" else None)
        merged.setdefault(key, {"kind": kind, "d": d, "origin": origin, "ups": [], "ns": [], "spans": []})
        m = merged[key]
        m["ups"].append(up)
        m["ns"].append(n)
        m["spans"].append(tuple(sorted((a.dot(d), b.dot(d)))))
    runs = []
    for key in sorted(merged, key=repr):
        m = merged[key]
        spans = sorted(m["spans"])
        joined = [list(spans[0])]
        for lo, hi in spans[1:]:
            if lo <= joined[-1][1] + 1e-3:
                joined[-1][1] = max(joined[-1][1], hi)
            else:
                joined.append([lo, hi])
        n = sum(m["ns"], Vector()).normalized()
        up = sum(m["ups"], Vector()).normalized()
        for lo, hi in joined:
            runs.append({"kind": m["kind"], "a": m["origin"] + m["d"] * lo, "b": m["origin"] + m["d"] * hi,
                         "up": up, "normal": n})
    return runs


def roof_edges(roof, tile, rows=1, seed=0, ridge_tile=None, dry_run=False):
    """Modeled tiles (or plank ends) along the eaves, verges and ridge of `roof`, each a
    little off, as instances of `tile` (its data is shared). The tile's origin is the middle
    of its lower end; +X its width, +Y up the slope, +Z its thickness."""
    o = _arch_obj(roof)
    _arch_applied(o)
    t = _arch_obj(tile)
    rt = _arch_obj(ridge_tile) if ridge_tile else t
    report = {"helper": "roof_edges", "object": o.name, "seed": seed, "eaves": 0, "verge": 0, "ridge": 0,
              "did": []}

    def dims(x):
        co = [v.co for v in x.data.vertices]
        return [max(c[i] for c in co) - min(c[i] for c in co) for i in range(3)]

    runs = _arch_roof_runs(o)
    report["runs"] = {k: sum(1 for r in runs if r["kind"] == k) for k in ("eave", "verge", "ridge")}
    made = []
    for ri, run in enumerate(runs):
        kind = run["kind"]
        src = rt if kind == "ridge" else t
        width, length, thick = dims(src)
        span = (run["b"] - run["a"]).length
        d = (run["b"] - run["a"]).normalized()
        n = run["normal"]
        if kind == "eave":
            x_axis = d
            y_axis = run["up"]
            if x_axis.cross(y_axis).dot(n) < 0:
                x_axis = -x_axis
            step_len, start = width, run["a"] if x_axis.dot(d) > 0 else run["b"]
            along = x_axis
        else:
            y_axis = d if (kind == "ridge" or d.z > 0) else -d
            start = run["a"] if y_axis.dot(d) > 0 else run["b"]
            x_axis = y_axis.cross(n).normalized()
            step_len, along = length * 0.85, y_axis
        count = max(1, round(span / step_len))
        step = span / count
        for row in range(rows if kind == "eave" else 1):
            offset = y_axis * (row * length * 0.8) + n * (row * thick * 0.6) if kind == "eave" else Vector()
            stagger = 0.5 if (row % 2 and kind == "eave") else 0.0
            n_here = count - 1 if stagger else count
            for i in range(n_here):
                r = _arch_hash(np.full(4, ri * 131 + row * 17 + i, np.int64), np.arange(4),
                               np.full(4, 5), seed)
                jitter = r * 2.0 - 1.0
                at = start + along * (step * (i + 0.5 + stagger)) if kind == "eave" \
                    else start + along * (step * i)
                at = at + offset
                at += y_axis * (jitter[0] * length * 0.04) + n * (0.004 + r[1] * thick * 0.25)
                z_axis = x_axis.cross(y_axis).normalized()
                frame = Matrix((x_axis, y_axis, z_axis)).transposed().to_4x4()
                turn = Matrix.Rotation(jitter[2] * math.radians(2.5), 4, 'Z')
                grow = Matrix.Diagonal((min(step / max(width, 1e-6), 1.15) if kind == "eave" else 1.0,
                                        1.0 + jitter[3] * 0.04, 1.0, 1.0))
                made.append((kind, src, Matrix.Translation(at) @ frame @ turn @ grow))
    for kind, _, _ in made:
        report["eaves" if kind == "eave" else kind] += 1
    report["instances"] = len(made)
    report["triangles"] = sum(sum(len(p.vertices) - 2 for p in s.data.polygons) for _, s, _ in made)
    if dry_run:
        return report
    for c in [c for c in o.children if ARCH_ROOF_EDGE in c]:
        bpy.data.objects.remove(c, do_unlink=True)
    for i, (kind, src, matrix) in enumerate(made):
        inst = bpy.data.objects.new(f"{o.name}.{kind}.{i:03d}", src.data)
        inst[ARCH_ROOF_EDGE] = kind
        bpy.context.scene.collection.objects.link(inst)
        inst.parent = o
        inst.matrix_parent_inverse = Matrix.Identity(4)
        inst.matrix_basis = matrix
    bpy.context.view_layer.update()
    report["did"].append(f"placed {len(made)} instance(s)")
    return report


# ---- stitched corners -------------------------------------------------------------
def stitch_corner(obj, edges=None, span_m=None, px_per_m=512, texture_px=1024, fit=True, dry_run=False):
    """Unwrap the upright faces around corners as one run: U grows along the walls and goes
    on across each corner, V is the height. One texture repeat covers `span_m` metres
    (`texture_px / px_per_m` when not given). A run that closes on itself is cut along a
    corner line, followed edge by edge, so a bent wall still matches; a wall with a
    thickness is cut once for each way round it. `fit` stretches a run by up to a quarter so
    that a cut is a whole number of repeats, which a tiling texture doesn't show; a cut
    that can't be (the reveal of a door in a thick wall) is named in `breaks`. `edges`:
    corner edge indices; only the walls that meet at them are unwrapped."""
    o = _arch_obj(obj)
    _arch_applied(o)
    _arch_no_shape_keys(o)
    span = span_m or texture_px / px_per_m
    report = {"helper": "stitch_corner", "object": o.name, "span_m": round(span, 4), "runs": 0,
              "corners": 0, "closed": 0, "seams": 0, "max_break_uv": 0.0, "max_stretch": 0.0,
              "breaks": [], "did": []}
    bm = _arch_bm(o)
    bm.normal_update()

    def place(v):
        return tuple(round(c, 4) + 0.0 for c in v.co)

    def face_key(f):
        return tuple(round(c, 4) + 0.0 for c in f.calc_center_median())

    def edge_key(e):
        return tuple(sorted(place(v) for v in e.verts))

    walls = sorted((f for f in bm.faces if abs(f.normal.z) < 0.3), key=face_key)
    wall_set = set(walls)
    up = Vector((0, 0, 1))
    tangent = {f: up.cross(f.normal).normalized() for f in walls}
    # The edges two upright faces share, and those among them where the wall turns.
    pairs = {}
    for f in walls:
        for e in f.edges:
            faces = [g for g in e.link_faces if g in wall_set]
            if len(faces) == 2:
                pairs[e] = faces
    corner = {e for e, (f, g) in pairs.items() if f.normal.dot(g.normal) < 0.9}
    if edges is not None:
        named = [bm.edges[i] for i in edges]
        chain = _arch_chains(corner)
        picked = {chain[e] for e in named if e in chain}
        seeds = [e for e in corner if chain[e] in picked] + [e for e in named if e not in chain]
        keep, stack = set(), [f for e in seeds for f in e.link_faces if f in wall_set]
        while stack:
            f = stack.pop()
            if f in keep:
                continue
            keep.add(f)
            stack += [g for e in f.edges if e in pairs and e not in corner for g in pairs[e]]
        walls = [f for f in walls if f in keep]
        wall_set = keep
        pairs = {e: fs for e, fs in pairs.items() if fs[0] in keep and fs[1] in keep}
        corner = {e for e in corner if e in pairs}
    layer = bm.loops.layers.uv.active or bm.loops.layers.uv.new("UVMap")

    seen = set()
    for first in walls:
        if first in seen:
            continue
        comp, stack = [], [first]
        seen.add(first)
        while stack:
            f = stack.pop()
            comp.append(f)
            for e in f.edges:
                for g in pairs.get(e, ()):
                    if g not in seen:
                        seen.add(g)
                        stack.append(g)
        comp.sort(key=face_key)
        inside = set(comp)
        here = {e: fs for e, fs in pairs.items() if fs[0] in inside}
        turns = sorted((e for e in here if e in corner), key=edge_key)
        chain = _arch_chains(turns)
        report["corners"] += len(set(chain.values()))
        cuts = _arch_corner_cuts(comp, here, turns, chain, face_key)
        _arch_round_cuts(comp, here, tangent, cuts, edge_key)
        solved = _arch_run_u(comp, here, tangent, cuts, span, fit)
        u, cut_t = solved["u"], solved["t"]
        cut_edges = {e for edges_, t in zip(cuts, cut_t) if t != 0.0 for e in edges_}
        report["runs"] += 1
        report["closed"] += int(bool(cut_edges))
        report["seams"] += sum(1 for t in cut_t if t != 0.0)
        report["max_stretch"] = round(max(report["max_stretch"], solved["stretch"]), 4)
        for edges_, t in zip(cuts, cut_t):
            repeats = t / span
            if abs(repeats - round(repeats)) > 1e-3:
                v = min((v for e in edges_ for v in e.verts), key=lambda v: (v.co.z < 0.0, place(v)))
                report["breaks"].append({"at": [round(v.co.x, 3), round(v.co.y, 3)], "repeats": round(repeats, 3)})
        for f in comp:
            for l in f.loops:
                l[layer].uv = (u[(f, l.vert)] / span, l.vert.co.z / span)
        for e, (f, g) in here.items():
            if e in cut_edges:
                continue
            for v in e.verts:
                uf = next(l[layer].uv for l in f.loops if l.vert is v)
                ug = next(l[layer].uv for l in g.loops if l.vert is v)
                report["max_break_uv"] = round(max(report["max_break_uv"], (uf - ug).length), 6)
    report["did"].append(f"unwrapped {report['runs']} wall run(s) across {report['corners']} corner(s)")
    if dry_run:
        bm.free()
    else:
        _arch_single(o)
        bm.to_mesh(o.data)
        bm.free()
        _arch_canon(o)
    return report


def _arch_root(parent, i):
    while parent[i] != i:
        parent[i] = parent[parent[i]]
        i = parent[i]
    return i


def _arch_chains(edges):
    """{edge: chain number} of the edges that touch, numbered in the order given."""
    edges = list(edges)
    parent = list(range(len(edges)))
    at = {}
    for i, e in enumerate(edges):
        for v in e.verts:
            if v in at:
                parent[_arch_root(parent, i)] = _arch_root(parent, at[v])
            else:
                at[v] = i
    return {e: _arch_root(parent, i) for i, e in enumerate(edges)}


def _arch_corner_cuts(comp, pairs, turns, chain, face_key):
    """The corner lines that close a way round the walls, as lists of edges: a spanning
    forest over the flat panels keeps the other ones. Short lines are kept first (a door's
    reveal), then those farthest from the middle, so a cut falls inside."""
    panel = {f: i for i, f in enumerate(comp)}
    parent = list(range(len(comp)))
    turning = set(turns)
    for e, (f, g) in pairs.items():
        if e not in turning:
            parent[_arch_root(parent, panel[f])] = _arch_root(parent, panel[g])
    links = {}
    for e in turns:
        f, g = pairs[e]
        ends = tuple(sorted((_arch_root(parent, panel[f]), _arch_root(parent, panel[g]))))
        links.setdefault((chain[e], ends), []).append(e)
    pts = np.array([v.co[:2] for f in comp for v in f.verts])
    middle = (pts.min(0) + pts.max(0)) / 2.0

    def rank(item):
        line = [v for e in item[1] for v in e.verts]
        z = [v.co.z for v in line]
        xy = np.array([v.co[:2] for v in line]).mean(0)
        return (round(max(z) - min(z), 1), -round(float(np.linalg.norm(xy - middle)) * 4.0),
                -round(float(xy[0]), 1), -round(float(xy[1]), 1), -round(min(z), 1))

    cuts = []
    for (_, (a, b)), line in sorted(links.items(), key=rank):
        ra, rb = _arch_root(parent, a), _arch_root(parent, b)
        if ra == rb:
            cuts.append(line)
        else:
            parent[ra] = rb
    cuts.reverse()
    return cuts


def _arch_path(came, f):
    """The edges crossed from the start of a walk over the faces to `f`."""
    out = []
    while came[f] is not None:
        f, e = came[f]
        out.append(e)
    return out


def _arch_loop_run(loop, pairs, tangent):
    """Metres walked along the walls once round a loop of crossed edges."""
    mids = {}
    for e in loop:
        for f in pairs[e]:
            mids.setdefault(f, []).append((e.verts[0].co + e.verts[1].co) / 2.0)
    return math.fsum(abs((at[1] - at[0]).dot(tangent[f])) for f, at in mids.items() if len(at) == 2)


def _arch_bend(run):
    """The most a way round of `run` metres may disagree and still be only a bend: a quarter
    of its own length (a thin post's whole way round is shorter than 25 cm), 25 cm at most."""
    return min(0.25, max(0.01, 0.25 * run))


def _arch_round_cuts(comp, pairs, tangent, cuts, edge_key):
    """A round wall has no corner to cut: where walking it two ways still disagrees by more
    than a bend would, cut an upright line of the way round. Adds to `cuts`."""
    upright = [e for e in sorted(pairs, key=edge_key)
               if abs(e.verts[0].co.z - e.verts[1].co.z) > 0.7 * e.calc_length()]
    lines = _arch_chains(upright)
    for _ in range(len(lines) + 1):
        cut = {e for line in cuts for e in line}
        mid = {e: (e.verts[0].co + e.verts[1].co) / 2.0 for e in pairs}
        s0, came = {}, {}
        worst = None
        for start in comp:
            if start in s0:
                continue
            s0[start], came[start] = 0.0, None
            queue = [start]
            for f in queue:
                for e in f.edges:
                    if e not in pairs or e in cut:
                        continue
                    g = pairs[e][0] if pairs[e][1] is f else pairs[e][1]
                    at = s0[f] + mid[e].dot(tangent[f]) - mid[e].dot(tangent[g])
                    if g not in s0:
                        s0[g], came[g] = at, (f, e)
                        queue.append(g)
                        continue
                    off = abs(s0[g] - at)
                    if off <= 0.01 or (worst is not None and off <= worst[0] + 1e-4):
                        continue
                    loop = set(_arch_path(came, f)) ^ set(_arch_path(came, g)) | {e}
                    if off > _arch_bend(_arch_loop_run(loop, pairs, tangent)):
                        worst = (off, loop, e)
        if worst is None:
            return

        _, loop, last = worst
        across = sorted((e for e in loop if e in lines), key=edge_key)
        cuts.append([e for e in upright if lines[e] == lines[across[0]] and e not in cut] if across else [last])


def _arch_cg(rows, cols, vals, rhs, n):
    """The least squares answer of a sparse system (conjugate gradient on the normal
    equations). The dot products are summed exactly: BLAS adds in an order that depends on
    where the arrays sit in memory, and two runs then differ in their last bit."""
    dot = lambda a, b: math.fsum((a * b).tolist())
    mul = lambda x: np.bincount(rows, vals * x[cols], len(rhs))
    back = lambda y: np.bincount(cols, vals * y[rows], n)
    diag = np.bincount(cols, vals * vals, n)
    scale = 1.0 / np.where(diag > 0.0, diag, 1.0)
    x = np.zeros(n)
    r = back(rhs)
    z = scale * r
    p = z.copy()
    rz = dot(r, z)
    done = 1e-24 * max(rz, 1.0)
    for _ in range(20 * n + 100):
        if rz <= done:
            break
        q = back(mul(p))
        pq = dot(p, q)
        if pq <= 0.0:
            break
        a = rz / pq
        x += a * p
        r -= a * q
        z = scale * r
        rz, old = dot(r, z), rz
        p = z + (rz / old) * p
    return x


def _arch_run_u(comp, pairs, tangent, cuts, span, fit):
    """U in metres for every (face, vertex) of one run: along each face's edges U grows by
    the edge's length along the wall, and across a cut by that cut's own jump."""
    m = len(cuts)
    cut_of = {e: k for k, line in enumerate(cuts) for e in line}
    # Around each vertex, the faces that a cut doesn't part read the same U; the others are
    # off by the jumps of the cuts between them.
    around = {}
    for f in comp:
        for v in f.verts:
            around.setdefault(v, []).append(f)
    off = {}
    zero = np.zeros(m)
    for v, faces in around.items():
        parent = {f: f for f in faces}
        split = []
        for e in v.link_edges:
            if e not in pairs:
                continue
            f, g = pairs[e]
            if e in cut_of:
                split.append(e)
            else:
                parent[_arch_root(parent, f)] = _arch_root(parent, g)
        jumps = {}
        for e in split:
            f, g = pairs[e]
            mid = (e.verts[0].co + e.verts[1].co) / 2.0
            # The face behind the cut (along the wall) is where the run ends.
            if (f.calc_center_median() - mid).dot(tangent[f]) > (g.calc_center_median() - mid).dot(tangent[g]):
                f, g = g, f
            a, b = _arch_root(parent, f), _arch_root(parent, g)
            if a != b:
                unit = np.zeros(m)
                unit[cut_of[e]] = 1.0
                jumps.setdefault(a, []).append((b, -unit))
                jumps.setdefault(b, []).append((a, unit))
        known = {}
        for f in faces:
            r = _arch_root(parent, f)
            if r in known:
                continue
            known[r] = zero
            queue = [r]
            for a in queue:
                for b, step in jumps.get(a, ()):
                    if b not in known:
                        known[b] = known[a] + step
                        queue.append(b)
        for f in faces:
            off[(f, v)] = known[_arch_root(parent, f)]

    index = {v: i for i, v in enumerate(around)}
    n = len(index)
    rows, cols, vals, rhs, jump_rows, weight = [], [], [], [], [], []
    for f in comp:
        for l in f.loops:
            a, b = l.vert, l.link_loop_next.vert
            r = len(rhs)
            rhs.append((b.co - a.co).dot(tangent[f]))
            rows += [r, r]
            cols += [index[a], index[b]]
            vals += [-1.0, 1.0]
            jump_rows.append(off[(f, b)] - off[(f, a)])
            # Error in proportion to length: a run that must stretch does it evenly, and a
            # short edge is not pulled out of shape.
            weight.append(1.0 / math.sqrt(max((b.co - a.co).length, 0.01)))
    rows, cols = np.array(rows), np.array(cols)
    weight = np.array(weight)
    vals = np.array(vals) * weight[rows]
    rhs = np.array(rhs) * weight
    jump = np.array(jump_rows).reshape(len(rhs), m) * weight[:, None]

    def solve(fixed):
        free = [k for k in range(m) if k not in fixed]
        r2, c2, v2 = [rows], [cols], [vals]
        for j, k in enumerate(free):
            hit = np.flatnonzero(jump[:, k])
            r2.append(hit)
            c2.append(np.full(len(hit), n + j))
            v2.append(jump[hit, k])
        target = rhs - sum((jump[:, k] * t for k, t in fixed.items()), np.zeros(len(rhs)))
        x = _arch_cg(np.concatenate(r2), np.concatenate(c2), np.concatenate(v2), target, n + len(free))
        t = np.zeros(m)
        for k, value in fixed.items():
            t[k] = value
        t[free] = x[n:]
        return x[:n], t

    def run_round(k):
        """The length of the way round that cut `k` closes, None if it parts the run."""
        f, g = pairs[cuts[k][0]]
        came, queue = {f: None}, [f]
        for a in queue:
            for e in a.edges:
                if e in pairs and e not in cut_of:
                    b = pairs[e][0] if pairs[e][1] is a else pairs[e][1]
                    if b not in came:
                        came[b] = (a, e)
                        queue.append(b)
        return _arch_loop_run(_arch_path(came, g) + [cuts[k][0]], pairs, tangent) if g in came else None

    u, t = solve({})
    fixed, natural = {}, {}
    for k in range(m):
        run = run_round(k)
        if abs(t[k]) < (0.25 if run is None else _arch_bend(run)):  # no way round here, only a bend
            fixed[k] = 0.0
        elif fit:
            whole = math.copysign(max(1, round(abs(t[k]) / span)) * span, t[k])
            if abs(whole / t[k] - 1.0) <= 0.25:
                fixed[k], natural[k] = whole, t[k]
    if fixed:
        u, t = solve(fixed)
    corners = {key: float(u[index[key[1]]]) + math.fsum((off[key] * t).tolist()) for key in off}
    closing = [k for k in range(m) if t[k] != 0.0]
    if closing:
        low = min((v for e in cuts[closing[0]] for v in e.verts),
                  key=lambda v: (round(v.co.z, 3), round(v.co.x, 3), round(v.co.y, 3)))
        zero_at = min(value for key, value in corners.items() if key[1] is low)
    else:
        zero_at = min(corners.values())
    stretch = max((abs(fixed[k] / was - 1.0) for k, was in natural.items()), default=0.0)
    return {"u": {key: value - zero_at for key, value in corners.items()},
            "t": [float(x) for x in t], "stretch": float(stretch)}


# ---- texel density ---------------------------------------------------------------
def _arch_uv_islands(me, uv):
    parent = list(range(len(me.polygons)))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    at = {}
    for p in me.polygons:
        for li in p.loop_indices:
            k = (me.loops[li].vertex_index, round(uv[li][0], 5), round(uv[li][1], 5))
            if k in at:
                parent[root(p.index)] = root(at[k])
            else:
                at[k] = p.index
    return [root(i) for i in range(len(me.polygons))]


def _arch_percentile(values, weights, q):
    order = np.argsort(values, kind="stable")
    cum = np.cumsum(weights[order])
    return float(values[order][min(int(np.searchsorted(cum, q * cum[-1])), len(order) - 1)])


def _arch_density_numbers(o, uv, px):
    me = o.data
    m = np.array(o.matrix_world, np.float64)[:3, :3]
    co = np.empty(len(me.vertices) * 3, np.float32)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3).astype(np.float64) @ m.T
    me.calc_loop_triangles()
    face_area = np.zeros(len(me.polygons))
    face_uv = np.zeros(len(me.polygons))
    stretch, stretch_w = [], []
    under = _arch_attr_bools(me, ARCH_UNDER)
    for tri in me.loop_triangles:
        p = co[list(tri.vertices)]
        t = uv[list(tri.loops)] * px
        e1, e2 = p[1] - p[0], p[2] - p[0]
        area = 0.5 * np.linalg.norm(np.cross(e1, e2))
        d1, d2 = t[1] - t[0], t[2] - t[0]
        area_uv = 0.5 * abs(d1[0] * d2[1] - d1[1] * d2[0])
        face_area[tri.polygon_index] += area
        face_uv[tri.polygon_index] += area_uv
        if area > 1e-10 and area_uv > 1e-10 and not under[tri.polygon_index]:
            # Singular values of the map from the triangle's plane to texels.
            ax = e1 / np.linalg.norm(e1)
            normal = np.cross(e1, e2)
            ay = np.cross(normal / np.linalg.norm(normal), ax)
            q = np.array([[e1 @ ax, e2 @ ax], [e1 @ ay, e2 @ ay]])
            s = np.linalg.svd(np.column_stack([d1, d2]) @ np.linalg.inv(q), compute_uv=False)
            stretch.append(s[0] / max(s[1], 1e-9))
            stretch_w.append(area)
    keep = (~under) & (face_area > 1e-10)
    return face_area, face_uv, keep, np.array(stretch), np.array(stretch_w)


def density(obj, px_per_m=None, texture_px=1024, dry_run=False):
    """Read the texel density of the active UV map (pixels of a `texture_px` texture per metre:
    area-weighted median, 5th and 95th percentile, U/V stretch; underground faces left out) and,
    with `px_per_m`, scale each UV island about its center until its median is that."""
    o = _arch_obj(obj)
    me = o.data
    if me.uv_layers.active is None:
        raise ValueError(f"{o.name}: no UV map")
    px = np.array(texture_px if isinstance(texture_px, (tuple, list)) else (texture_px, texture_px), np.float64)
    uv = np.empty(len(me.loops) * 2, np.float32)
    me.uv_layers.active.data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2).astype(np.float64)

    def numbers(uv):
        area, area_uv, keep, stretch, sw = _arch_density_numbers(o, uv, px)
        if not keep.any():
            raise ValueError(f"{o.name}: no face above ground with an area")
        d = np.sqrt(area_uv[keep] / area[keep])
        return {"median": round(_arch_percentile(d, area[keep], 0.5), 2),
                "p5": round(_arch_percentile(d, area[keep], 0.05), 2),
                "p95": round(_arch_percentile(d, area[keep], 0.95), 2),
                "stretch_median": round(_arch_percentile(stretch, sw, 0.5), 3) if len(stretch) else 0.0}

    report = {"helper": "density", "object": o.name, "before": numbers(uv), "did": []}
    if px_per_m is None:
        return report
    islands = _arch_uv_islands(me, uv)
    area, area_uv, keep, _, _ = _arch_density_numbers(o, uv, px)
    members = {}
    for i, root in enumerate(islands):
        members.setdefault(root, []).append(i)
    each = np.sqrt(area_uv / np.maximum(area, 1e-12))
    whole = _arch_percentile(each[keep], area[keep], 0.5)
    new = uv.copy()
    for faces in members.values():
        k = np.array([f for f in faces if keep[f]], np.int64)
        here = _arch_percentile(each[k], area[k], 0.5) if len(k) else whole
        if here < 1e-9:
            continue
        loops_ = [li for f in faces for li in me.polygons[f].loop_indices]
        pts = uv[loops_]
        center = (pts.min(0) + pts.max(0)) / 2.0
        new[loops_] = center + (pts - center) * (px_per_m / here)
    report["islands"] = len(members)
    report["after"] = numbers(new)
    if not dry_run:
        _arch_single(o)
        me = o.data
        me.uv_layers.active.data.foreach_set("uv", new.astype(np.float32).ravel())
        me.update()
        report["did"].append(f"scaled {len(members)} island(s) to {px_per_m:g} px/m")
    return report


# ---- vertex masks ------------------------------------------------------------------
def _arch_material_name(mat):
    if mat is None:
        return None
    base, _, tail = mat.name.rpartition(".")
    return base if base and tail.isdigit() else mat.name


def _arch_write_surf(me, values):
    """The one place that knows how the masks are carried: four corner floats, which the glTF
    exporter writes as `_ENTRY`, `_DIRT`, `_OCCL`, `_WET` scalars and never as a color."""
    _arch_remove_masks(me)
    for i, name in enumerate(ARCH_MASKS):
        a = me.attributes.new(name, 'FLOAT', 'CORNER')
        a.data.foreach_set("value", values[:, i].astype(np.float32))


def _arch_read_surf(me):
    """(loops, 4): entry, dirt, occlusion, free; None without masks."""
    if any(me.attributes.get(name) is None for name in ARCH_MASKS):
        return None
    out = np.empty((len(me.loops), 4), np.float32)
    for i, name in enumerate(ARCH_MASKS):
        column = np.empty(len(me.loops), np.float32)
        me.attributes[name].data.foreach_get("value", column)
        out[:, i] = column
    return out


def masks(obj, dirt=None, ao=None, index_by="material", entries=None, free=0.0, occluders=(), seed=0,
          dry_run=False):
    """Write the four vertex masks of a surface palette (issue #367): `_ENTRY` (from the
    Blender material: its place in `entries`, else the material slot), `_DIRT` (near the
    ground, in cavities and in shade), `_OCCL` (1 open, 0 closed; rays against the model,
    `occluders` and the ground) and `_WET`, the free channel (`free`). `dirt` and `ao` are dicts over the
    defaults (False turns one off). Vertex-painted detail needs vertices: run `loops` first."""
    o = _arch_obj(obj)
    _arch_applied(o)
    me = o.data
    dirt_opts = {"height": 1.0, "ground": 0.8, "cavity": 0.6, "shade": 0.4, "noise": 0.25, "scale": 0.5}
    ao_opts = {"rays": 48, "distance": 1.5, "strength": 1.0}
    if isinstance(dirt, dict):
        unknown = set(dirt) - set(dirt_opts)
        if unknown:
            raise ValueError(f"masks: unknown dirt option(s) {sorted(unknown)}")
        dirt_opts.update(dirt)
    if isinstance(ao, dict):
        unknown = set(ao) - set(ao_opts)
        if unknown:
            raise ValueError(f"masks: unknown ao option(s) {sorted(unknown)}")
        ao_opts.update(ao)
    report = {"helper": "masks", "object": o.name, "did": []}

    # Entry of each face.
    names = [_arch_material_name(s.material) for s in o.material_slots]
    if index_by not in ("material", None):
        raise ValueError("masks: index_by is 'material' or None")

    def entry_of(mesh, own):
        out = np.zeros(len(mesh.polygons))
        for p in mesh.polygons:
            if index_by != "material":
                continue
            name = own[p.material_index] if p.material_index < len(own) else None
            if entries is None:
                k = names.index(name) if name in names else p.material_index
            elif isinstance(entries, dict):
                if name not in entries:
                    raise ValueError(f"{o.name}: material {name!r} has no entry (known: {sorted(entries)})")
                k = entries[name]
            else:
                if name not in entries:
                    raise ValueError(f"{o.name}: material {name!r} is not in entries {list(entries)}")
                k = list(entries).index(name)
            if not 0 <= k < 16:
                raise ValueError(f"{o.name}: entry {k} is outside 0..15")
            out[p.index] = k
        return out

    entry = entry_of(me, names)
    used = {}
    for k in entry:
        used[int(k)] = used.get(int(k), 0) + 1
    report["faces_per_entry"] = {str(k): used[k] for k in sorted(used)}
    # The pieces `roof_edges` put on it share one mesh: they get their entry, no dirt and
    # the open sky.
    pieces = {}
    for child in o.children:
        if ARCH_ROOF_EDGE in child:
            mesh = child.data
            pieces[mesh] = entry_of(mesh, [_arch_material_name(m) for m in mesh.materials])
    report["roof_edge_meshes"] = len(pieces)

    co = [v.co.copy() for v in me.vertices]
    world = o.matrix_world
    polys = [list(p.vertices) for p in me.polygons]
    points = [world @ c for c in co]
    for other in occluders:
        x = _arch_obj(other)
        base = len(points)
        points += [x.matrix_world @ v.co for v in x.data.vertices]
        polys += [[base + i for i in p.vertices] for p in x.data.polygons]
    bvh = BVHTree.FromPolygons(points, polys)
    normal3 = world.to_3x3()
    under = _arch_attr_bools(me, ARCH_UNDER)

    vnormal = [Vector() for _ in co]
    for p in me.polygons:
        for v in p.vertices:
            vnormal[v] += p.normal * p.area
    neighbors = [set() for _ in co]
    for e in me.edges:
        a, b = e.vertices
        neighbors[a].add(b)
        neighbors[b].add(a)

    def cavity(v):
        n = vnormal[v].normalized()
        if not neighbors[v]:
            return 0.0
        s = sum(max(0.0, (co[w] - co[v]).normalized().dot(n)) for w in neighbors[v])
        return min(1.0, 3.0 * s / len(neighbors[v]))

    cav = [cavity(v) for v in range(len(co))] if dirt is not False else [0.0] * len(co)
    dirs = _arch_cosine_dirs(int(ao_opts["rays"])).tolist()
    out = np.zeros((len(me.loops), 4))
    memo = {}
    rays = 0
    noise_at = np.array([tuple(world @ c) for c in co]) / max(dirt_opts["scale"], 1e-6)
    noise = _arch_noise(noise_at, seed + 101) if len(co) else np.zeros(0)
    for p in me.polygons:
        center = world @ p.center
        n = (normal3 @ p.normal).normalized()
        for li in p.loop_indices:
            v = me.loops[li].vertex_index
            wv = world @ co[v]
            k = (v, round(n.x, 3), round(n.y, 3), round(n.z, 3), bool(under[p.index]))
            if k not in memo:
                open_ = 1.0
                if ao is not False and not under[p.index]:
                    start = wv.lerp(center, 0.02) + n * 2e-3
                    share = _arch_hemisphere(bvh, start, n, dirs, _arch_spin(wv, seed),
                                             ao_opts["distance"], ground=0.0)
                    rays += len(dirs)
                    open_ = 1.0 - ao_opts["strength"] * (1.0 - share)
                grime = 0.0
                if dirt is not False and not under[p.index]:
                    foot = 1.0 - float(_arch_smoothstep(max(wv.z, 0.0) / max(dirt_opts["height"], 1e-6)))
                    grime = (dirt_opts["ground"] * foot + dirt_opts["cavity"] * cav[v]
                             + dirt_opts["shade"] * (1.0 - open_))
                    grime *= 1.0 + dirt_opts["noise"] * float(noise[v])
                memo[k] = (min(max(grime, 0.0), 1.0), min(max(open_, 0.0), 1.0))
            g, occ = memo[k]
            out[li] = (entry[p.index], round(g * 255) / 255, round(occ * 255) / 255, free)
    report["rays"] = rays
    report["dirt_max"] = round(float(out[:, 1].max()), 3)
    report["occlusion_min"] = round(float(out[:, 2].min()), 3)
    report["occlusion_mean"] = round(float(out[:, 2].mean()), 3)
    if not dry_run:
        _arch_single(o)
        _arch_write_surf(o.data, out)
        o.data.update()
        for mesh, ids in pieces.items():
            values = np.zeros((len(mesh.loops), 4))
            for p in mesh.polygons:
                values[p.loop_start:p.loop_start + p.loop_total] = (ids[p.index], 0.0, 1.0, free)
            _arch_write_surf(mesh, values)
            mesh.update()
        report["did"].append(f"wrote {', '.join(ARCH_MASKS)} on {len(o.data.loops)} corners")
    return report


# ---- high to low bake ----------------------------------------------------------------
def _arch_tris(obj):
    """World-space loop triangles of a mesh: positions, corner normals and UVs (N,3,*),
    and each triangle's roughness and metallic."""
    o = _arch_obj(obj)
    deps = bpy.context.evaluated_depsgraph_get()
    ev = o.evaluated_get(deps)
    me = ev.to_mesh()
    try:
        me.calc_loop_triangles()
        m = np.array(ev.matrix_world, np.float64)
        co = np.empty(len(me.vertices) * 3, np.float32)
        me.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3).astype(np.float64) @ m[:3, :3].T + m[:3, 3]
        normals = np.array([tuple(c.vector) for c in me.corner_normals])
        normals = normals @ np.linalg.inv(m[:3, :3])
        normals /= np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-12)
        uv = None
        if me.uv_layers.active:
            uv = np.empty(len(me.loops) * 2, np.float32)
            me.uv_layers.active.data.foreach_get("uv", uv)
            uv = uv.reshape(-1, 2).astype(np.float64)
        materials = []
        for mat in me.materials or [None]:
            rough, metal = 0.8, 0.0
            if mat and mat.use_nodes:
                for node in mat.node_tree.nodes:
                    if node.type == 'BSDF_PRINCIPLED':
                        rough = node.inputs["Roughness"].default_value
                        metal = node.inputs["Metallic"].default_value
            materials.append((rough, metal))
        P, N, T, R = [], [], [], []
        for tri in me.loop_triangles:
            P.append(co[list(tri.vertices)])
            N.append(normals[list(tri.loops)])
            T.append(uv[list(tri.loops)] if uv is not None else np.zeros((3, 2)))
            R.append(materials[min(tri.material_index, len(materials) - 1)])
        return np.array(P), np.array(N), np.array(T), np.array(R)
    finally:
        ev.to_mesh_clear()


def _arch_uv_frame(p, uv, n):
    """Tangent (along +U) and bitangent (along +V, up in the image) of a triangle at a point
    with normal `n`: what the shader derives from screen derivatives (no stored tangent)."""
    e1, e2 = p[1] - p[0], p[2] - p[0]
    d1, d2 = uv[1] - uv[0], uv[2] - uv[0]
    det = d1[0] * d2[1] - d1[1] * d2[0]
    if abs(det) < 1e-12:
        raise ValueError("a UV triangle of the low mesh has no area")
    pu = (d2[1] * e1 - d1[1] * e2) / det
    pv = (d1[0] * e2 - d2[0] * e1) / det
    pu = pu - n * np.sum(n * pu, axis=-1, keepdims=True)
    pv = pv - n * np.sum(n * pv, axis=-1, keepdims=True)
    unit = lambda v: v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-12)
    return unit(pu), unit(pv)


def _arch_grow(image, have, steps):
    """Spread the written texels into their empty neighbors `steps` times (edge padding)."""
    image, have = image.copy(), have.copy()
    for _ in range(steps):
        total = np.zeros_like(image)
        count = np.zeros(have.shape)
        for dy, dx in ((0, 1), (1, 0), (0, -1), (-1, 0), (1, 1), (-1, -1), (1, -1), (-1, 1)):
            shifted = np.roll(image, (dy, dx), (0, 1))
            mask = np.roll(have, (dy, dx), (0, 1))
            total += shifted * mask[..., None]
            count += mask
        new = (~have) & (count > 0)
        image[new] = total[new] / count[new][:, None]
        have |= new
    return image


def _arch_write_png(path, pixels):
    """An 8-bit PNG from (H, W, 1 or 3) values in 0..255."""
    h, w, ch = pixels.shape
    raw = b"".join(b"\0" + pixels[y].astype(np.uint8).tobytes() for y in range(h))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, {1: 0, 3: 2}[ch], 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(png)


def bake_maps(high, low, size=256, out=None, cage=None, samples=32, ao_distance=None, padding=4,
              height_range=None, dry_run=False):
    """Bake `high` (a mesh or a list) onto `low`'s UVs: `<out>_n.png` (tangent space, green up,
    as glTF), `<out>_orm.png` (occlusion, roughness, metal) and `<out>_h.png` (height over the
    low surface, white the highest, `height_range_m` black to white). Rays start `cage` metres
    above the low surface; texels that hit nothing are counted and left flat."""
    lo = _arch_obj(low)
    highs = [_arch_obj(h) for h in (high if isinstance(high, (list, tuple)) else [high])]
    if lo.data.uv_layers.active is None:
        raise ValueError(f"{lo.name}: no UV map to bake into")
    LP, LN, LT, _ = _arch_tris(lo)
    parts = [_arch_tris(h) for h in highs]
    HP, HN, _, HR = (np.concatenate([p[i] for p in parts]) for i in range(4))
    points = HP.reshape(-1, 3)
    bvh = BVHTree.FromPolygons(points.tolist(), [(3 * i, 3 * i + 1, 3 * i + 2) for i in range(len(HP))])
    diag = float(np.linalg.norm(points.max(0) - points.min(0)))
    if cage is None:
        low_pts = LP.reshape(-1, 3)
        low_bvh = BVHTree.FromPolygons(low_pts.tolist(), [(3 * i, 3 * i + 1, 3 * i + 2) for i in range(len(LP))])
        cage = max(1.25 * max(low_bvh.find_nearest(Vector(p))[3] for p in points), 0.01)
    ao_distance = ao_distance or 0.25 * diag

    # Which low triangle covers each texel, and where (row 0 is the top of the image: v = 1).
    tri_of = np.full((size, size), -1)
    bary = np.zeros((size, size, 3))
    cols = (np.arange(size) + 0.5) / size
    for i in range(len(LP)):
        t = LT[i]
        x0, x1 = int(max(t[:, 0].min() * size - 1, 0)), int(min(t[:, 0].max() * size + 1, size))
        y0, y1 = int(max((1 - t[:, 1].max()) * size - 1, 0)), int(min((1 - t[:, 1].min()) * size + 1, size))
        if x1 <= x0 or y1 <= y0:
            continue
        u = cols[x0:x1][None, :]
        v = (1.0 - cols[y0:y1])[:, None]
        d = (t[1, 1] - t[2, 1]) * (t[0, 0] - t[2, 0]) + (t[2, 0] - t[1, 0]) * (t[0, 1] - t[2, 1])
        if abs(d) < 1e-14:
            continue
        a = ((t[1, 1] - t[2, 1]) * (u - t[2, 0]) + (t[2, 0] - t[1, 0]) * (v - t[2, 1])) / d
        b = ((t[2, 1] - t[0, 1]) * (u - t[2, 0]) + (t[0, 0] - t[2, 0]) * (v - t[2, 1])) / d
        c = 1.0 - a - b
        inside = (a >= -1e-9) & (b >= -1e-9) & (c >= -1e-9)
        region = tri_of[y0:y1, x0:x1]
        take = inside & (region < 0)
        region[take] = i
        bary[y0:y1, x0:x1][take] = np.stack([a, b, c], axis=-1)[take]

    covered = tri_of >= 0
    normal_ts = np.zeros((size, size, 3))
    normal_ts[..., 2] = 1.0
    orm = np.zeros((size, size, 3))
    orm[..., 0] = 1.0
    orm[..., 1] = 0.8
    height = np.zeros((size, size))
    hit_mask = np.zeros((size, size), bool)
    dirs = _arch_cosine_dirs(samples).tolist()
    missed = 0
    frames = {}
    for y, x in zip(*np.nonzero(covered)):
        i = int(tri_of[y, x])
        w = bary[y, x]
        p = w @ LP[i]
        n = w @ LN[i]
        n /= np.linalg.norm(n)
        start = Vector(p + n * cage)
        loc, _, face, _ = bvh.ray_cast(start, Vector(-n), 2.0 * cage)
        if loc is None:
            missed += 1
            continue
        hp = np.array(loc)
        hit_mask[y, x] = True
        # Barycentrics of the hit in the high triangle, for its smooth normal.
        a, b_, c = HP[face]
        v0, v1, v2 = b_ - a, c - a, hp - a
        d00, d01, d11, d20, d21 = v0 @ v0, v0 @ v1, v1 @ v1, v2 @ v0, v2 @ v1
        den = d00 * d11 - d01 * d01
        s = (d11 * d20 - d01 * d21) / den
        t_ = (d00 * d21 - d01 * d20) / den
        nh = (1 - s - t_) * HN[face][0] + s * HN[face][1] + t_ * HN[face][2]
        nh /= np.linalg.norm(nh)
        tan, bit = _arch_uv_frame(LP[i], LT[i], n)
        m = np.array([nh @ tan, nh @ bit, max(nh @ n, 1e-3)])
        normal_ts[y, x] = m / np.linalg.norm(m)
        height[y, x] = float((hp - p) @ n)
        if samples:
            start = Vector(hp + nh * max(diag * 1e-4, 1e-5))
            orm[y, x, 0] = _arch_hemisphere(bvh, start, Vector(nh), dirs, _arch_spin(Vector(hp), 0), ao_distance)
        orm[y, x, 1], orm[y, x, 2] = HR[face]
    if height_range:
        h_lo, h_hi = height_range
    elif hit_mask.any():
        h_lo, h_hi = float(height[hit_mask].min()), float(height[hit_mask].max())
    else:
        h_lo, h_hi = 0.0, 0.0
    span = h_hi - h_lo
    grey = np.clip((height - h_lo) / span, 0, 1) if span > 1e-6 else np.full(height.shape, 0.5)
    grey[~hit_mask] = np.clip((0.0 - h_lo) / span, 0, 1) if span > 1e-6 else 0.5

    report = {"helper": "bake_maps", "high": [h.name for h in highs], "low": lo.name, "size": size,
              "texels": int(covered.sum()), "missed": missed,
              "miss_share": round(missed / max(int(covered.sum()), 1), 5), "cage_m": round(float(cage), 4),
              "height_range_m": [round(h_lo, 5), round(h_hi, 5)], "did": [], "files": []}
    if dry_run or out is None:
        return report
    stack = _arch_grow(np.concatenate([normal_ts, orm, grey[..., None]], axis=2), covered, padding)
    n_out = stack[..., 0:3]
    n_out = n_out / np.maximum(np.linalg.norm(n_out, axis=2, keepdims=True), 1e-9)
    images = {"_n": n_out * 0.5 + 0.5, "_orm": stack[..., 3:6], "_h": stack[..., 6:7]}
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    for suffix, image in images.items():
        path = f"{out}{suffix}.png"
        _arch_write_png(path, np.clip(np.floor(image * 255.0 + 0.5), 0, 255))
        report["files"].append(path)
    report["did"].append(f"wrote {len(images)} maps")
    return report


# ---- drawings ----------------------------------------------------------------------
def elevations(front, height_m, side=None, figure_m=1.8, dry_run=False):
    """Orthographic drawings as planes at true scale (front from -Y, side from +X) with a
    1.8 m figure beside the front one. The single-view `elevation` is ref_tools'."""
    if "elevation" not in globals():
        raise RuntimeError("load ref_tools.py into the same namespace first")
    report = {"helper": "elevations", "height_m": height_m, "views": {}, "did": []}
    views = [("front", front, 0.0, figure_m)] + ([("side", side, 90.0, None)] if side else [])
    for name, image, yaw, figure in views:
        v = globals()["elevation"](image, height_m=height_m, yaw=yaw, name=f"elevation_{name}",
                                   figure_m=figure, planes=not dry_run)
        cam = v["camera"]
        report["views"][name] = {"px_per_m": round(cam["px_per_m"], 3),
                                 "width_m": round(cam["resolution"][0] / cam["px_per_m"], 3)}
    if not dry_run:
        report["did"].append(f"placed {len(views)} drawing(s)" + (" and a figure" if figure_m else ""))
    return report


# ---- console variant ---------------------------------------------------------------
def _arch_srgb_to_linear(c):
    c = np.asarray(c, np.float64) / 255.0
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def _arch_base_color(mat):
    if mat is None:
        return np.array([0.8, 0.8, 0.8])
    if mat.use_nodes and mat.node_tree:
        for node in mat.node_tree.nodes:
            if node.type == 'BSDF_PRINCIPLED':
                return np.array(node.inputs["Base Color"].default_value[:3])
    return np.array(mat.diffuse_color[:3])


def variant(obj, tier="n64", entry_colors=None, dirt_color=(52, 40, 28), dirt_strength=0.7,
            ao_strength=0.8, colors=True, dry_run=False):
    """A console copy of a part, named `<name>_<tier>`: no underground faces, no chamfers, no
    roof edges, and the masks baked into vertex colors (the entry's color, darkened by
    occlusion, turned to `dirt_color` by dirt). `entry_colors`: {material name: sRGB 0..255},
    else the material's base color (times an existing color attribute). Sockets are copied.
    `colors=False` only strips the geometry and keeps the masks and colors, for a model with a
    surface palette, whose console colors the engine's bake makes itself."""
    if tier not in ("n64", "n3ds"):
        raise ValueError(f"variant: tier is n64 or n3ds, not {tier!r}")
    o = _arch_obj(obj)
    _arch_no_shape_keys(o)
    me = o.data
    report = {"helper": "variant", "object": o.name, "tier": tier, "did": [],
              "triangles_before": sum(len(p.vertices) - 2 for p in me.polygons),
              "roof_edges_dropped": sum(1 for c in o.children_recursive if ARCH_ROOF_EDGE in c)}
    surf = _arch_read_surf(me)
    col = me.color_attributes.active_color
    old = None
    if col is not None:
        old = np.empty(len(col.data) * 4, np.float32)
        col.data.foreach_get("color", old)
        old = old.reshape(-1, 4)
        if col.domain == 'POINT':
            old = old[[l.vertex_index for l in me.loops]]
    mats = [s.material for s in o.material_slots] or [None]
    names = [_arch_material_name(m) for m in mats]
    unknown = set(entry_colors or ()) - set(n for n in names if n)
    if unknown:
        raise ValueError(f"{o.name}: entry_colors names no material of it: {sorted(unknown)}")
    rgba = np.ones((len(me.loops), 4))
    dirt_linear = _arch_srgb_to_linear(dirt_color)
    for p in me.polygons:
        slot = min(p.material_index, len(mats) - 1)
        if entry_colors and names[slot] in entry_colors:
            base = _arch_srgb_to_linear(entry_colors[names[slot]])
        else:
            base = _arch_base_color(mats[slot])
            if mats[slot] is None and old is not None:
                base = np.ones(3)
        for li in p.loop_indices:
            c = base * (old[li, :3] if old is not None else 1.0)
            if surf is not None:
                _, grime, occ, _ = surf[li]
                c = c * (1.0 - ao_strength * (1.0 - occ))
                c = c + (dirt_linear - c) * min(grime * dirt_strength, 1.0)
            rgba[li, :3] = np.clip(c, 0.0, 1.0)
    wanted = f"{o.name}_{tier}"
    stale = bpy.data.objects.get(wanted)
    if stale is not None and stale.get(ARCH_VARIANT) != o.name:
        raise ValueError(f"{wanted}: an object of that name is not a variant of {o.name}; rename it")
    if stale is not None and not dry_run:
        mesh = stale.data
        for c in list(stale.children):
            bpy.data.objects.remove(c, do_unlink=True)
        bpy.data.objects.remove(stale, do_unlink=True)
        if mesh.users == 0:
            bpy.data.meshes.remove(mesh)
    copy = o.copy()
    copy.data = me.copy()
    copy[ARCH_VARIANT] = o.name
    copy.name = wanted
    copy.data.name = copy.name
    bpy.context.scene.collection.objects.link(copy)
    new = copy.data
    if colors:
        for c in list(new.color_attributes):
            new.color_attributes.remove(c)
        attr = new.color_attributes.new("Col", 'FLOAT_COLOR', 'CORNER')
        attr.data.foreach_set("color", rgba.astype(np.float32).ravel())
        new.color_attributes.active_color = attr
        new.color_attributes.render_color_index = new.color_attributes.active_color_index
        _arch_remove_masks(new)

    bm = _arch_bm(copy)
    under = _arch_face_flag(bm, ARCH_UNDER)
    if under is not None:
        gone = [f for f in bm.faces if f[under]]
        report["underground_dropped"] = len(gone)
        bmesh.ops.delete(bm, geom=gone, context='FACES')
    src = bm.verts.layers.int.get(ARCH_SRC)
    off = bm.verts.layers.float_vector.get(ARCH_OFF)
    if src is not None and off is not None:
        clusters = {}
        for v in bm.verts:
            clusters.setdefault(v[src], []).append(v)
        targets = []
        for k, verts in clusters.items():
            if k <= 0:
                continue
            at = sum((v.co + Vector(v[off]) for v in verts), Vector()) / len(verts)
            for v in verts:
                v.co = at
            targets += verts
        before = len(bm.faces)
        bmesh.ops.remove_doubles(bm, verts=targets, dist=1e-5)
        bmesh.ops.dissolve_degenerate(bm, dist=1e-5, edges=bm.edges[:])
        report["chamfer_faces_dropped"] = before - len(bm.faces)
    flat = _arch_face_flag(bm, ARCH_FLAT)
    if flat is not None:  # soft_edges smoothed everything: back to how it was modeled
        for f in bm.faces:
            f.smooth = not f[flat]
    bm.to_mesh(new)
    bm.free()
    for name in (ARCH_SRC, ARCH_OFF, ARCH_CHAMFER, ARCH_FLAT, ARCH_UNDER, "custom_normal"):
        a = new.attributes.get(name)
        if a is not None:
            new.attributes.remove(a)
    if colors:
        new.materials.clear()
    _arch_canon(copy)
    for c in o.children:
        if c.type == 'EMPTY' and c.name.startswith("snap."):
            e = c.copy()
            bpy.context.scene.collection.objects.link(e)
            e.parent = copy
            e.matrix_parent_inverse = c.matrix_parent_inverse.copy()
    report["triangles_after"] = sum(len(p.vertices) - 2 for p in copy.data.polygons)
    if dry_run:
        for c in list(copy.children):
            bpy.data.objects.remove(c, do_unlink=True)
        gone = copy.data
        bpy.data.objects.remove(copy, do_unlink=True)
        bpy.data.meshes.remove(gone)
    else:
        report["did"].append(f"{'replaced' if stale is not None else 'made'} {wanted}")
        report["variant"] = copy.name
    return report
