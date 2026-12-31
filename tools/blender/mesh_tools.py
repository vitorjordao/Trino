# Repairs for a model that was not made here (generated, downloaded, scanned): what
# `cargo xtask model intake` answers with `clean`.
#
# Load: exec(open(r"<repo>/tools/blender/mesh_tools.py", encoding="utf-8").read(), bpy.app.driver_namespace)
#
#   r = ns["clean"]("Rock")                      # weld, doubles, specks, holes, faces out
#   r = ns["clean"]("Rock", scale=0.01)          # intake's "scale by": a file in centimetres
#   r = ns["clean"]("Rock", reduce_to=8000)      # and at most this many triangles
#   ns["intake"]("/tmp/rock.glb")["verdict"]     # the judge, on the exported file
#   r["did"]      # ["welded 212 vertices", "filled 1 hole", ...], [] when nothing was wrong
#   r["moved"]    # metres: the farthest the surface went from where it was, both ways
#
# It repairs, it doesn't model: a big hole, faces sharing an edge by threes and a joint
# without loops stay as they are.
import bmesh, bpy, json, math, os, subprocess
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

# The same numbers as xtask/src/intake.rs (TINY_SHARE, HOLE_SHARE).
TINY_SHARE = 0.02
HOLE_SHARE = 0.25


def clean(obj, weld=1e-4, holes=8, scale=None, reduce_to=None):
    """Repair a mesh object in place. `weld`: metres, vertices closer are one. `holes`: the
    most edges of a hole it closes (0: none), and no hole wider than a quarter of the model.
    `scale`: multiply its size, about the world's origin. `reduce_to`: triangles.

    Returns {"did", "moved", "filled", "dropped", "triangles"}. `moved` is the largest distance
    between the surface before (at its new scale) and after, measured from each to the other
    at every vertex, edge middle and face centre. The patches over holes (`filled`: how far
    their middle is from the old surface) and the specks (`dropped`: the size of the largest)
    are changes on purpose, and are told apart."""
    obj = bpy.data.objects[obj] if isinstance(obj, str) else obj
    if obj.type != 'MESH' or not obj.data.polygons:
        raise ValueError(f"{obj.name}: not a mesh with faces")
    if reduce_to is not None and obj.data.shape_keys:
        raise ValueError(f"{obj.name}: remove its shape keys before reducing it (the engine doesn't read them)")
    did = []
    if obj.data.users > 1:
        obj.data = obj.data.copy()
    _apply_transform(obj, 1.0 if scale is None else scale, did)

    bm = bmesh.new()
    bm.from_mesh(obj.data)
    was, patch = bm.faces.layers.int.new("trino_was"), bm.faces.layers.int.new("trino_patch")
    before = []
    for i, f in enumerate(bm.faces):
        f[was] = i
        before.append([v.co.copy() for v in f.verts])
    size = _across(bm.verts)

    _drop_doubles_and_weld(bm, weld, did)
    specks, dropped = _drop_specks(bm, was, size, did)
    filled = _fill_holes(bm, patch, holes, size, did)
    _face_out(bm, did)
    if reduce_to is not None:
        _reduce(bm, reduce_to, did)
    patch = bm.faces.layers.int.get("trino_patch")
    after = [[v.co.copy() for v in f.verts] for f in bm.faces if patch is None or not f[patch]]
    for name in ("trino_was", "trino_patch"):
        layer = bm.faces.layers.int.get(name)
        if layer is not None:
            bm.faces.layers.int.remove(layer)
    bm.to_mesh(obj.data)
    bm.free()
    for name in ("trino_was", "trino_patch"):
        attr = obj.data.attributes.get(name)
        if attr is not None:
            obj.data.attributes.remove(attr)
    if did:
        _clear_custom_normals(obj)
    obj.data.update()

    kept = [f for i, f in enumerate(before) if i not in specks]
    return {
        "did": did,
        "moved": surface_distance(kept, after),
        "filled": max((_tree(kept).find_nearest(p)[3] for p in filled), default=0.0),
        "dropped": dropped,
        "triangles": sum(len(p.vertices) - 2 for p in obj.data.polygons),
    }


def intake(path, *args):
    """What the engine says of the file: `cargo xtask model intake <path> [args] --json`."""
    cmd = ["cargo", "xtask", "model", "intake", path, *args, "--json"]
    p = subprocess.run(cmd, cwd=globals().get("REPO") or os.getcwd(), capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(p.stderr[-2000:])
    return json.loads(p.stdout)


def surface_distance(a, b):
    """The farthest any vertex, edge middle or face centre of either list of faces (lists of
    points) is from the other one's surface."""
    if not a or not b:
        return 0.0 if a == b else math.inf

    def one_way(faces, tree):
        far = 0.0
        for f in faces:
            points = f + [(p + q) / 2 for p, q in zip(f, f[1:] + f[:1])] + [sum(f, Vector()) / len(f)]
            far = max([far] + [tree.find_nearest(p)[3] for p in points])
        return far

    return max(one_way(a, _tree(b)), one_way(b, _tree(a)))


def _tree(faces):
    points, polygons = [], []
    for f in faces:
        polygons.append(range(len(points), len(points) + len(f)))
        points.extend(f)
    return BVHTree.FromPolygons(points, polygons)


def _across(verts):
    """The diagonal of the box around them."""
    axes = list(zip(*(v.co for v in verts)))
    return math.dist([min(a) for a in axes], [max(a) for a in axes])


def _apply_transform(obj, scale, did):
    """Put the size and the rotation of the object, of the empties an importer hangs it from and
    `scale` into the mesh; an armature that deforms it goes along."""
    rig = obj.find_armature()
    pair = [o for o in (rig, obj) if o]
    bpy.context.view_layer.update()
    at = {o: o.matrix_world.copy() for o in pair}

    def plain(m):
        return all(abs(m[i][j] - (i == j)) < 1e-6 for i in range(3) for j in range(3))

    if scale == 1.0 and all(plain(m) for m in at.values()):
        return
    if rig and rig.animation_data and (rig.animation_data.action or rig.animation_data.nla_tracks):
        raise ValueError(f"{rig.name}: it has clips, whose movements would keep the old size: "
                         "scale the armature and its clips first")
    children = {c: c.matrix_world.copy() for o in pair for c in o.children if c not in pair}
    for o in pair:
        o.parent = None
        o.matrix_world = Matrix.Scale(scale, 4) @ at[o]
    bpy.context.view_layer.update()
    with bpy.context.temp_override(selected_editable_objects=pair, selected_objects=pair,
                                   active_object=pair[0], object=pair[0]):
        bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    bpy.context.view_layer.update()
    if rig:
        obj.parent = rig
        obj.matrix_parent_inverse = rig.matrix_world.inverted()
    for c, m in children.items():
        c.matrix_world = m
    bpy.context.view_layer.update()
    if scale != 1.0:
        did.append(f"scaled by {scale:g}")
    if not all(plain(m) for m in at.values()):
        did.append("applied the object's rotation and scale")


def _drop_doubles_and_weld(bm, weld, did):
    """One vertex where several are within `weld`, and one face where the same one is twice.
    A face with its own back (a leaf seen from both sides) is no double: its back keeps
    vertices of its own."""
    to = bmesh.ops.find_doubles(bm, verts=bm.verts[:], dist=weld)["targetmap"]
    seen, doubles, backs = {}, [], set()
    for f in bm.faces:
        ring = [to.get(v, v).index for v in f.verts]
        k = ring.index(min(ring))
        ring = tuple(ring[k:] + ring[:k])
        there = seen.setdefault(tuple(sorted(ring)), ring)
        if there is ring:
            continue
        if there == ring:
            doubles.append(f)
        else:
            backs.update(f.verts)
    if doubles:
        bmesh.ops.delete(bm, geom=doubles, context='FACES')
        did.append(f"dropped {len(doubles)} doubled face(s)")
    to = {v: t for v, t in to.items()
          if v.is_valid and t.is_valid and v not in backs and t not in backs}
    if to:
        bmesh.ops.weld_verts(bm, targetmap=to)
        did.append(f"welded {len(to)} vertices closer than {weld * 1000:g} mm")


def _islands(bm):
    left, out = set(bm.verts), []
    while left:
        group, todo = [], [left.pop()]
        while todo:
            v = todo.pop()
            group.append(v)
            for e in v.link_edges:
                o = e.other_vert(v)
                if o in left:
                    left.remove(o)
                    todo.append(o)
        out.append(group)
    return out


def _drop_specks(bm, was, size, did):
    gone, n, biggest = set(), 0, 0.0
    for group in _islands(bm):
        across = _across(group)
        if across >= TINY_SHARE * size:
            continue
        faces = {f for v in group for f in v.link_faces}
        gone.update(f[was] for f in faces)
        n += bool(faces)
        biggest = max(biggest, across)
        bmesh.ops.delete(bm, geom=group, context='VERTS')
    if n:
        did.append(f"dropped {n} loose speck(s) of {biggest:.4f} m or less")
    return gone, biggest


def _fill_holes(bm, patch, most, size, did):
    """Close the loops of open edges short enough to be damage. The patch takes its material,
    colors and texture coordinates from the faces around it."""
    middles, seen = [], set()
    for start in [e for e in bm.edges if e.is_boundary]:
        if start in seen:
            continue
        # Against the way the face beside it runs, so that the patch faces the same side.
        first = start.link_loops[0]
        loop, ring, simple = first, [], True
        while True:
            ring.append(loop)
            seen.add(loop.edge)
            v = loop.vert
            around = [e for e in v.link_edges if e.is_boundary and e is not loop.edge]
            if len(around) != 1 or len(ring) > len(bm.edges):
                simple = False
                break
            loop = around[0].link_loops[0]
            if loop is first:
                break
            if loop.edge in seen or loop.link_loop_next.vert is not v:
                simple = False
                break
        length = sum(l.edge.calc_length() for l in ring)
        if not simple or not 3 <= len(ring) <= most or length / math.pi > HOLE_SHARE * size:
            continue
        verts = [l.link_loop_next.vert for l in ring]
        try:
            face = bm.faces.new(verts, first.face)
        except ValueError:  # a sheet's own back
            continue
        face[patch] = 1
        for new, beside in zip(face.loops, ring):
            new.copy_from(beside.link_loop_next)
        middles.append(sum((v.co for v in verts), Vector()) / len(verts))
        face.normal_update()
        if len(verts) > 3:
            bmesh.ops.triangulate(bm, faces=[face])
    if middles:
        did.append(f"filled {len(middles)} hole(s)")
    return middles


def _face_out(bm, did):
    """Turn the parts whose faces disagree, and the closed parts that are inside out. A part
    inside another keeps its faces inward: it is a hollow."""
    bm.normal_update()
    turned = 0
    for group in _islands(bm):
        faces = list({f for v in group for f in v.link_faces})
        edges = {e for f in faces for e in f.edges}
        if any(len(e.link_loops) == 2 and not e.is_contiguous for e in edges):
            old = {f: f.normal.copy() for f in faces}
            bmesh.ops.recalc_face_normals(bm, faces=faces)
            turned += sum(f.normal.dot(n) < 0.0 for f, n in old.items())
        if all(e.is_manifold for e in edges) and _volume(faces) < 0.0 and not _mesh_inside(bm, faces):
            bmesh.ops.reverse_faces(bm, faces=faces)
            turned += len(faces)
    if turned:
        did.append(f"turned {turned} face(s) out")


def _volume(faces):
    return sum(f.verts[0].co.dot(a.co.cross(b.co)) for f in faces
               for a, b in zip(f.verts[1:], f.verts[2:])) / 6.0


def _mesh_inside(bm, faces):
    """Whether the other parts wrap this one: a ray out of it crosses them an odd number of times."""
    own = set(faces)
    others = [[v.co for v in f.verts] for f in bm.faces if f not in own]
    if not others:
        return False
    tree, way = _tree(others), Vector((0.5377, 0.2931, 0.7906)).normalized()
    p, crossed = faces[0].verts[0].co.copy(), 0
    while True:
        hit = tree.ray_cast(p, way)[0]
        if hit is None:
            return crossed % 2 == 1
        crossed += 1
        p = hit + way * 1e-5


def _clear_custom_normals(obj):
    """Drop stale split normals from an import once topology or winding has changed."""
    attr = obj.data.attributes.get("custom_normal")
    if attr is not None:
        obj.data.attributes.remove(attr)
    elif getattr(obj.data, "has_custom_normals", False):
        with bpy.context.temp_override(
            object=obj, active_object=obj, selected_objects=[obj], selected_editable_objects=[obj]
        ):
            bpy.ops.mesh.customdata_custom_splitnormals_clear()


def _reduce(bm, target, did):
    """Flat areas first, which costs no shape (paint and weights hang from their vertices, so
    not where there are any), then Blender's own collapse."""
    def count():
        return sum(len(f.verts) - 2 for f in bm.faces)

    was = count()
    if was <= target:
        return
    on_verts, on_loops = bm.verts.layers, bm.loops.layers
    if not any(map(len, (on_verts.deform, on_verts.color, on_verts.float_color,
                         on_loops.color, on_loops.float_color))):
        bmesh.ops.dissolve_limit(bm, angle_limit=math.radians(0.5), use_dissolve_boundaries=False,
                                 verts=bm.verts[:], edges=bm.edges[:],
                                 delimit={'MATERIAL', 'SEAM', 'SHARP', 'UV'})
    bmesh.ops.triangulate(bm, faces=bm.faces[:])
    for _ in range(4):  # it stops a little over what it is asked for
        if count() <= target:
            break
        me = bpy.data.meshes.new("trino_reduce")
        bm.to_mesh(me)
        o = bpy.data.objects.new("trino_reduce", me)
        bpy.context.scene.collection.objects.link(o)
        m = o.modifiers.new("reduce", 'DECIMATE')
        m.ratio = max(target - 1, 1) / count()
        m.use_collapse_triangulate = True
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        smaller = bpy.data.meshes.new_from_object(
            o.evaluated_get(dg), preserve_all_data_layers=True, depsgraph=dg)
        bm.clear()
        bm.from_mesh(smaller)
        bpy.data.objects.remove(o)
        bpy.data.meshes.remove(me)
        bpy.data.meshes.remove(smaller)
    did.append(f"reduced {was} triangles to {count()}")
