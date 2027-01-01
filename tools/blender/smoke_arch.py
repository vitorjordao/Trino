# Smoke test of tools/blender/arch_tools.py (issue #371): every helper on a small house, with
# planted defects that each check must see.
#
#   blender --background --factory-startup --python tools/blender/smoke_arch.py -- <out_dir> [--no-render]
#   (or: cargo xtask blender arch-smoke, which runs it twice and compares the bytes)
#
# Writes house.glb, house_n64.glb, the chamfered and the six-segment boxes, the baked maps,
# the part sheet and the rendered pairs into <out_dir>, and prints one JSON line
# `TRINO_BLENDER_SMOKE {...}`.
import bmesh, bpy, json, math, os, re, struct, sys, traceback
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())


# ---- the house -----------------------------------------------------------------
PLASTER, BRICK, ROOF, TIMBER = "plaster", "brick", "roof", "timber"
COLORS = {PLASTER: (0.80, 0.74, 0.62), BRICK: (0.47, 0.16, 0.10), ROOF: (0.33, 0.09, 0.06),
          TIMBER: (0.14, 0.08, 0.04)}


def material(name):
    m = bpy.data.materials.get(name)
    if m is None:
        m = bpy.data.materials.new(name)
        m.use_nodes = True
        bsdf = next(n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED')
        bsdf.inputs["Base Color"].default_value = (*COLORS[name], 1.0)
    return m


def quad(bm, points, mat, uv_axis=None):
    vs = [bm.verts.get((tuple(p))) if False else bm.verts.new(p) for p in points]
    f = bm.faces.new(vs)
    f.material_index = mat
    return f


def wall_panel(bm, a, b, z0, z1, mat):
    """A vertical quad from ground point a to b, z0..z1, facing right of a->b seen from above
    (outward when walking the footprint counterclockwise)."""
    uv = bm.loops.layers.uv.verify()
    f = bm.faces.new([bm.verts.new((a[0], a[1], z0)), bm.verts.new((b[0], b[1], z0)),
                      bm.verts.new((b[0], b[1], z1)), bm.verts.new((a[0], a[1], z1))])
    f.material_index = mat
    run = math.dist(a, b)
    for l, (u, v) in zip(f.loops, [(0, z0), (run, z0), (run, z1), (0, z1)]):
        l[uv].uv = (u * 0.5, v * 0.5)
    return f


def link(name, bm, mats, location=(0, 0, 0)):
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    o = mesh_obj(name, bm, location)
    for m in mats:
        o.data.materials.append(material(m))
    return o


W, H = 3.0, 2.4


def make_walls(name="Walls", door=True):
    """A 3 m square house shell: brick to 1 m, plaster above, a door on the front (-Y)."""
    bm = bmesh.new()
    h = W / 2
    corners = [(-h, -h), (h, -h), (h, h), (-h, h)]
    for i in range(4):
        a, b = corners[i], corners[(i + 1) % 4]
        t = lambda s, a=a, b=b: (a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s)
        cuts = [0.0, 0.35, 0.65, 1.0] if (i == 0 and door) else [0.0, 1.0]
        for k in range(len(cuts) - 1):
            lo, hi = cuts[k], cuts[k + 1]
            if not (door and i == 0 and k == 1):
                wall_panel(bm, t(lo), t(hi), 0.0, 1.0, 1)
                wall_panel(bm, t(lo), t(hi), 1.0, 2.0, 0)
            wall_panel(bm, t(lo), t(hi), 2.0, H, 0)
    o = link(name, bm, [PLASTER, BRICK])
    for x in (-h, h):
        e = bpy.data.objects.new("snap.side", None)
        bpy.context.scene.collection.objects.link(e)
        e.parent = o
        e.location = (x, 0.0, 0.0)
    return o


def make_roof(name="Roof"):
    """Two slopes with a ridge along X, overhanging 0.2 m."""
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    h, over, rise = W / 2, 0.2, 1.0
    ridge_l, ridge_r = bm.verts.new((-h - over, 0, H + rise)), bm.verts.new((h + over, 0, H + rise))
    for side in (-1, 1):
        low_l = bm.verts.new((-h - over, side * (h + over), H))
        low_r = bm.verts.new((h + over, side * (h + over), H))
        vs = [low_l, low_r, ridge_r, ridge_l] if side < 0 else [low_r, low_l, ridge_l, ridge_r]
        f = bm.faces.new(vs)
        for l in f.loops:
            l[uv].uv = (l.vert.co.x * 0.5, l.vert.co.y * 0.5)
    o = mesh_obj(name, bm)
    o.data.materials.append(material(ROOF))
    return o


def make_tile(name="Tile", w=0.28, l=0.34, t=0.035):
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation((0, l / 2, t / 2)) @ Matrix.Diagonal((w, l, t, 1.0)))
    o = mesh_obj(name, bm)
    o.data.materials.append(material(ROOF))
    return o


def cube(name, size=1.0, location=(0, 0, 0)):
    o = add_box(name, (size, size, size), location)
    bm = bmesh.new()
    bm.from_mesh(o.data)
    uv = bm.loops.layers.uv.verify()
    for f in bm.faces:
        for l, c in zip(f.loops, [(0, 0), (1, 0), (1, 1), (0, 1)]):
            l[uv].uv = c
    bm.to_mesh(o.data)
    bm.free()
    return o


# ---- a house whose walls have a thickness (the review of PR #441) ---------------
T, DOOR, DOOR_H = 0.3, 0.45, 2.0


def faced(bm, points, mat, toward):
    """A quad whose normal points `toward`, with UVs in meters times 0.5."""
    f = bm.faces.new([bm.verts.new(p) for p in points])
    f.normal_update()
    if f.normal.dot(Vector(toward)) < 0:
        f.normal_flip()
    f.material_index = mat
    uv = bm.loops.layers.uv.verify()
    n = f.normal
    for l in f.loops:
        co = l.vert.co
        if abs(n.z) > 0.5:
            l[uv].uv = (co.x * 0.5, co.y * 0.5)
        else:
            t = Vector((0, 0, 1)).cross(n).normalized()
            l[uv].uv = (co.dot(t) * 0.5, co.z * 0.5)
    return f


def make_thick(name="House", mats=(PLASTER, BRICK)):
    """A 3 m square house with walls `T` thick, a door on the front, a lintel, a cap on the
    walls and faces under them."""
    bm = bmesh.new()
    h, i = W / 2, W / 2 - T
    levels = (0.0, 1.0, DOOR_H, H)
    for z0, z1 in zip(levels, levels[1:]):
        low = 1 if z0 < 0.5 else 0
        front = [(-h, -DOOR), (DOOR, h)] + ([(-DOOR, DOOR)] if z0 >= DOOR_H else [])
        for x0, x1 in front:
            faced(bm, [(x0, -h, z0), (x1, -h, z0), (x1, -h, z1), (x0, -h, z1)], low, (0, -1, 0))
        faced(bm, [(h, -h, z0), (h, h, z0), (h, h, z1), (h, -h, z1)], low, (1, 0, 0))
        faced(bm, [(h, h, z0), (-h, h, z0), (-h, h, z1), (h, h, z1)], low, (0, 1, 0))
        faced(bm, [(-h, h, z0), (-h, -h, z0), (-h, -h, z1), (-h, h, z1)], low, (-1, 0, 0))
        inner = [(-i, -DOOR), (DOOR, i)] + ([(-DOOR, DOOR)] if z0 >= DOOR_H else [])
        for x0, x1 in inner:
            faced(bm, [(x0, -i, z0), (x1, -i, z0), (x1, -i, z1), (x0, -i, z1)], 0, (0, 1, 0))
        faced(bm, [(i, -i, z0), (i, i, z0), (i, i, z1), (i, -i, z1)], 0, (-1, 0, 0))
        faced(bm, [(i, i, z0), (-i, i, z0), (-i, i, z1), (i, i, z1)], 0, (0, -1, 0))
        faced(bm, [(-i, i, z0), (-i, -i, z0), (-i, -i, z1), (-i, i, z1)], 0, (1, 0, 0))
        if z1 <= DOOR_H:
            for x, toward in ((-DOOR, (1, 0, 0)), (DOOR, (-1, 0, 0))):
                faced(bm, [(x, -h, z0), (x, -i, z0), (x, -i, z1), (x, -h, z1)], 0, toward)
    faced(bm, [(-DOOR, -h, DOOR_H), (DOOR, -h, DOOR_H), (DOOR, -i, DOOR_H), (-DOOR, -i, DOOR_H)], 0, (0, 0, -1))
    for z, toward, fronts in ((0.0, (0, 0, -1), False), (H, (0, 0, 1), True)):
        faced(bm, [(-h, -h, z), (-DOOR, -h, z), (-DOOR, -i, z), (-i, -i, z)], 0, toward)
        faced(bm, [(DOOR, -h, z), (h, -h, z), (i, -i, z), (DOOR, -i, z)], 0, toward)
        if fronts:
            faced(bm, [(-DOOR, -h, z), (DOOR, -h, z), (DOOR, -i, z), (-DOOR, -i, z)], 0, toward)
        faced(bm, [(h, -h, z), (h, h, z), (i, i, z), (i, -i, z)], 0, toward)
        faced(bm, [(h, h, z), (-h, h, z), (-i, i, z), (i, i, z)], 0, toward)
        faced(bm, [(-h, h, z), (-h, -h, z), (-i, -i, z), (-i, i, z)], 0, toward)
    return link(name, bm, list(mats))


# ---- reading a .glb back ----------------------------------------------------------
def glb(path):
    b = open(path, "rb").read()
    n = struct.unpack_from("<I", b, 12)[0]
    doc = json.loads(b[20:20 + n])
    binary = b[20 + n + 8:]

    def accessor(i):
        a = doc["accessors"][i]
        view = doc["bufferViews"][a["bufferView"]]
        dtype = {5121: np.uint8, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}[a["componentType"]]
        width = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}[a["type"]]
        off = view.get("byteOffset", 0) + a.get("byteOffset", 0)
        return np.frombuffer(binary, dtype, a["count"] * width, off).reshape(a["count"], width)

    return doc, accessor


def primitives(path):
    doc, acc = glb(path)
    out = []
    for m in doc.get("meshes", []):
        for p in m["primitives"]:
            attrs = {k: acc(i) for k, i in p["attributes"].items()}
            attrs["indices"] = acc(p["indices"]).ravel()
            out.append(attrs)
    return out


# ---- a small renderer for the pictures' numbers ----------------------------------
def raster(tris, shade, size=320, view=(0.55, -0.75, 0.38), extent=0.78):
    """Orthographic picture of triangles (N,3,3) looked at from `view`, with
    `shade(tri_ids, barycentrics)` giving gray values. Returns (image, coverage)."""
    d = np.array(view, float)
    d /= np.linalg.norm(d)
    right = np.cross((0.0, 0.0, 1.0), d)
    right /= np.linalg.norm(right)
    up = np.cross(d, right)
    sx = (tris @ right) / extent * size / 2 + size / 2
    sy = size / 2 - (tris @ up) / extent * size / 2
    depth = tris @ d
    zbuf = np.full((size, size), -np.inf)
    image = np.zeros((size, size))
    cover = np.zeros((size, size), bool)
    for i in range(len(tris)):
        x, y = sx[i], sy[i]
        x0, x1 = int(max(x.min() - 1, 0)), int(min(x.max() + 2, size))
        y0, y1 = int(max(y.min() - 1, 0)), int(min(y.max() + 2, size))
        if x1 <= x0 or y1 <= y0:
            continue
        det = (x[1] - x[0]) * (y[2] - y[0]) - (x[2] - x[0]) * (y[1] - y[0])
        if abs(det) < 1e-9:
            continue
        px = np.arange(x0, x1)[None, :] + 0.5
        py = np.arange(y0, y1)[:, None] + 0.5
        b1 = ((px - x[0]) * (y[2] - y[0]) - (x[2] - x[0]) * (py - y[0])) / det
        b2 = ((x[1] - x[0]) * (py - y[0]) - (px - x[0]) * (y[1] - y[0])) / det
        b0 = 1.0 - b1 - b2
        inside = (b0 >= -1e-7) & (b1 >= -1e-7) & (b2 >= -1e-7)
        z = b0 * depth[i, 0] + b1 * depth[i, 1] + b2 * depth[i, 2]
        near = inside & (z > zbuf[y0:y1, x0:x1])
        if not near.any():
            continue
        zbuf[y0:y1, x0:x1][near] = z[near]
        cover[y0:y1, x0:x1][near] = True
        bary = np.stack([b0, b1, b2], axis=-1)[near]
        image[y0:y1, x0:x1][near] = shade(np.full(len(bary), i), bary)
    return image, cover


def glb_triangles(path):
    """The file's triangles in Blender's axes: positions (N,3,3) and normals (N,3,3)."""
    back = lambda v: np.stack([v[:, 0], -v[:, 2], v[:, 1]], axis=1)
    pos, nrm = [], []
    for p in primitives(path):
        i = p["indices"].reshape(-1, 3)
        pos.append(back(p["POSITION"])[i])
        nrm.append(back(p["NORMAL"])[i])
    return np.concatenate(pos).astype(float), np.concatenate(nrm).astype(float)


def lit(normals, light):
    n = normals / np.linalg.norm(normals, axis=-1, keepdims=True)
    l = np.array(light) / np.linalg.norm(light)
    return 0.2 + 0.8 * np.clip(n @ l, 0.0, 1.0)


def render_glb(path, light, size=320):
    pos, nrm = glb_triangles(path)
    return raster(pos, lambda t, b: lit(np.einsum("ni,nij->nj", b, nrm[t]), light), size)


def save_gray(path, image):
    rgb = np.repeat(np.clip(image * 255 + 0.5, 0, 255)[..., None], 3, axis=2)
    arch["_arch_write_png"](path, rgb)


# ---- checks ------------------------------------------------------------------------
def uv_break_at_corners(o, seam=None):
    """The largest UV jump across vertical edges between two walls that turn (one corner
    left out: the seam a closed run must have)."""
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.normal_update()
    uv = bm.loops.layers.uv.active
    jumps = {}
    for e in bm.edges:
        faces = [f for f in e.link_faces if abs(f.normal.z) < 0.3]
        if len(faces) != 2 or faces[0].normal.dot(faces[1].normal) > 0.9:
            continue
        key = (round(e.verts[0].co.x, 2), round(e.verts[0].co.y, 2))
        worst = 0.0
        for v in e.verts:
            a, b = (next(l[uv].uv for l in f.loops if l.vert is v) for f in faces)
            worst = max(worst, (a - b).length)
        jumps[key] = max(jumps.get(key, 0.0), worst)
    bm.free()
    return jumps


def profile(o, plane_x):
    """The open-edge vertices of a part on the join plane x = plane_x, relative to the part:
    what `kit check` compares between neighbours."""
    bm = bmesh.new()
    bm.from_mesh(o.data)
    pts = sorted({(round(v.co.y, 4), round(v.co.z, 4)) for e in bm.edges if e.is_boundary
                  for v in e.verts if abs(v.co.x - plane_x) < 0.02})
    bm.free()
    return pts


def edge_lengths(o, skip_under=True):
    under = arch["_arch_attr_bools"](o.data, "arch_under") if skip_under else None
    longest = 0.0
    for p in o.data.polygons:
        if under is not None and under[p.index]:
            continue
        pts = [o.data.vertices[i].co for i in p.vertices]
        for a, b in zip(pts, pts[1:] + pts[:1]):
            longest = max(longest, (a - b).length)
    return longest


def coords(o):
    return np.array([v.co[:] for v in o.data.vertices])


def dry_runs_change_nothing(report, name, calls):
    before = scene_hash()
    for call in calls:
        call()
    report.gate(name, scene_hash() == before, f"{len(calls)} dry run(s)")


def face_keys(o, skip_under=False):
    """The faces of a mesh as sets of positions: what stays the same whatever the order."""
    under = arch["_arch_attr_bools"](o.data, "arch_under")
    return sorted(tuple(sorted(tuple(round(c, 4) + 0.0 for c in o.data.vertices[i].co) for i in p.vertices))
                  for p in o.data.polygons if not (skip_under and under[p.index]))


def wall_seams(o, span):
    """Every edge between two upright faces, read from the file's own UVs: how far from a
    whole repeat the worst jump is, how many edges jump at all, and how much the U run is
    squeezed or stretched against the wall's own length."""
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.normal_update()
    uv = bm.loops.layers.uv.active
    off, cut, squash, most = 0.0, 0, 1.0, 1.0
    broken = set()
    up = Vector((0, 0, 1))
    for f in bm.faces:
        if abs(f.normal.z) >= 0.3:
            continue
        t = up.cross(f.normal).normalized()
        for l in f.loops:
            step = l.link_loop_next.vert.co - l.vert.co
            run = step.dot(t)
            if abs(run) > 0.05 and abs(run) > 0.7 * step.length:  # level edges: U runs along them
                ratio = (l.link_loop_next[uv].uv.x - l[uv].uv.x) * span / run
                squash, most = min(squash, ratio), max(most, ratio)
    for e in bm.edges:
        faces = [f for f in e.link_faces if abs(f.normal.z) < 0.3]
        if len(faces) != 2:
            continue
        jumped = False
        for v in e.verts:
            a, b = (next(l[uv].uv for l in f.loops if l.vert is v) for f in faces)
            du, dv = a.x - b.x, a.y - b.y
            off = max(off, abs(du - round(du)), abs(dv))
            if max(abs(du - round(du)), abs(dv)) > 1e-3:
                x = sum(w.co.x for w in e.verts) / 2
                y = sum(w.co.y for w in e.verts) / 2
                broken.add((round(x, 1), round(y, 1)))
            jumped |= abs(du) > 0.5 or abs(dv) > 0.5
        cut += jumped
    bm.free()
    return {"off_a_whole_repeat": round(off, 5), "edges_cut": cut, "broken_at": sorted(broken),
            "u_over_length": [round(squash, 3), round(most, 3)]}


def seamless(m, reveal=False):
    """No break but whole repeats, and no squeezed wall. With `reveal` (a door in a thick
    wall) one upright edge of the reveal may keep a break."""
    where = m["broken_at"]
    ok = not where or (reveal and all(abs(abs(x) - DOOR) < 0.15 and W / 2 - T - 0.15 < -y < W / 2 + 0.15
                                      and abs(x - where[0][0]) < 0.25 and abs(y - where[0][1]) < 0.25
                                      for x, y in where))
    return ok and m["u_over_length"][0] > 0.75 and m["u_over_length"][1] < 1.3


def review_gates(out_dir, render, report):
    """What a review of PR #441 found in headless Blender, each as a gate: the helpers run
    in the order the skill teaches, on walls with a thickness."""
    foundation, loops, age, soft_edges = (arch[n] for n in ("foundation", "loops", "age", "soft_edges"))
    stitch, density, masks, variant = (arch[n] for n in ("stitch_corner", "density", "masks", "variant"))

    def gate(name, fn):
        clear_scene()
        try:
            ok, detail = fn()
        except Exception as err:
            traceback.print_exc()
            ok, detail = False, f"{type(err).__name__}: {err}"
        report.gate(name, ok, detail)

    def copy_after_chamfer():
        o = make_walls()
        foundation(o)
        loops(o, max_len=0.5)
        before = face_keys(o, skip_under=True)
        soft_edges(o, width=0.02)
        data = np.empty(len(o.data.vertices) * 3, np.float32)
        o.data.attributes["arch_off"].data.foreach_get("vector", data)
        far = float(np.linalg.norm(data.reshape(-1, 3), axis=1).max())
        v = bpy.data.objects[variant(o)["variant"]]
        after = face_keys(v)
        low = min(p.co.z for p in v.data.vertices)
        return far < 0.03 and after == before and low > -1e-4, {
            "farthest_from_its_source_m": round(far, 4), "lowest_m": round(float(low), 3),
            "faces": [len(before), len(after)], "faces_that_differ": len(set(before) ^ set(after))}

    gate("variant_after_chamfer", copy_after_chamfer)

    def aged_seams():
        found = {}
        for name, make in (("sheet", make_walls), ("thick", make_thick)):
            o = make(name)
            foundation(o)
            loops(o, max_len=0.5)
            age(o, amount=0.1, seed=1)
            r = stitch(o, px_per_m=256, texture_px=512)
            found[name] = {**wall_seams(o, 2.0), "closed": r["closed"], "reported": r["max_break_uv"],
                           "breaks": r.get("breaks")}
        ok = (seamless(found["sheet"]) and seamless(found["thick"], reveal=True)
              and len(found["thick"]["breaks"] or []) == 1
              and all(m["closed"] >= 1 and m["reported"] < 1e-4 for m in found.values()))
        return ok, found

    gate("stitch_aged", aged_seams)

    def round_tower():
        ring = lambda z: [(1.5 * math.cos(2 * math.pi * k / 16), 1.5 * math.sin(2 * math.pi * k / 16), z)
                          for k in range(16)]
        o = link("Tower", tube([ring(0.0), ring(1.0), ring(2.0)]), [PLASTER])
        r = stitch(o, px_per_m=256, texture_px=512)
        m = wall_seams(o, 2.0)
        return seamless(m) and r["closed"] == 1 and r["max_break_uv"] < 1e-4, {**m, "closed": r["closed"]}

    gate("stitch_round", round_tower)

    def only_named():
        o = make_walls(door=False)
        loops(o, max_len=0.5)
        uv = o.data.uv_layers.active.data
        for u in uv:
            u.uv = (7.0, 7.0)
        bm = bmesh.new()
        bm.from_mesh(o.data)
        bm.normal_update()
        bm.edges.ensure_lookup_table()
        at = Vector((W / 2, -W / 2, 0.0))
        named = next(e.index for e in bm.edges if all((v.co.xy - at.xy).length < 1e-4 for v in e.verts))
        bm.free()
        r = stitch(o, edges=[named], px_per_m=256, texture_px=512)
        uv = o.data.uv_layers.active.data
        touched = set()
        for p in o.data.polygons:
            if any(abs(uv[li].uv.x - 7.0) + abs(uv[li].uv.y - 7.0) > 1e-4 for li in p.loop_indices):
                touched.add(tuple(round(c) for c in p.normal))
        jumps = uv_break_at_corners(o)
        here = jumps[(round(at.x, 2), round(at.y, 2))]
        return (touched == {(0, -1, 0), (1, 0, 0)} and r["corners"] == 1 and here < 1e-4), {
            "walls_unwrapped": sorted(touched), "corners": r["corners"], "break_at_the_corner": round(here, 5)}

    gate("stitch_named_edges", only_named)

    def groups_and_keys():
        o = make_walls()
        low = [v.index for v in o.data.vertices if v.co.z < 1e-4]
        o.vertex_groups.new(name="foot").add(low, 1.0, 'REPLACE')
        o.vertex_groups.new(name="half").add(low[:1], 0.5, 'REPLACE')
        at = tuple(o.data.vertices[low[0]].co)
        lost = []
        steps = [("foundation", lambda: foundation(o)), ("loops", lambda: loops(o, max_len=0.5)),
                 ("stitch_corner", lambda: stitch(o)), ("soft_edges", lambda: soft_edges(o))]
        for name, step in steps:
            step()
            if [g.name for g in o.vertex_groups] != ["foot", "half"]:
                lost.append(name)
                break
            g = o.vertex_groups["half"].index
            weights = [(v.co, x.weight) for v in o.data.vertices for x in v.groups if x.group == g]
            # A chamfer mixes weights; the others leave the vertex's own.
            if name != "soft_edges" and not any(
                    (co - Vector(at)).length < 1e-4 and abs(w - 0.5) < 1e-6 for co, w in weights):
                lost.append(f"weights after {name}")
        if not lost:
            copy = bpy.data.objects[variant(o)["variant"]]
            if [g.name for g in copy.vertex_groups] != ["foot", "half"]:
                lost.append("variant")
        said = {}
        keyed = make_walls("Keyed")
        keyed.shape_key_add(name="Basis")
        keyed.shape_key_add(name="lean").data[0].co.x += 0.5
        for name, step in (("foundation", foundation), ("loops", loops), ("age", age),
                           ("stitch_corner", stitch), ("soft_edges", soft_edges), ("variant", variant)):
            try:
                step(keyed)
                said[name] = "no error"
            except ValueError as err:
                said[name] = str(err)
        kept = keyed.data.shape_keys is not None and len(keyed.data.shape_keys.key_blocks) == 2
        ok = not lost and kept and all("shape key" in m for m in said.values())
        return ok, {"groups_lost_in": lost, "shape_keys_kept": kept,
                    "not_refused": sorted(k for k, m in said.items() if "shape key" not in m)}

    gate("keeps_groups_and_keys", groups_and_keys)

    def kit_box():
        o = add_box("KitWall", (4.0, 0.3, 3.0), (0, 0, 0))
        o.data.transform(Matrix.Translation((0, 0, 1.5)))
        for x in (-2.0, 2.0):
            e = bpy.data.objects.new("snap.wall", None)
            bpy.context.scene.collection.objects.link(e)
            e.parent = o
            e.location = (x, 0.0, 1.5)
        bpy.context.view_layer.update()
        loops(o, max_len=0.5)
        base = coords(o)
        age(o, amount=0.1, seed=1)
        now = coords(o)
        moved = np.linalg.norm(now - base, axis=1)
        ends = np.abs(np.abs(base[:, 0]) - 2.0) < 1e-4
        return ends.sum() > 8 and moved[ends].max() < 1e-6 and moved[~ends].max() > 0.01, {
            "end_vertices": int(ends.sum()), "ends_moved_m": round(float(moved[ends].max()), 4),
            "inside_moved_m": round(float(moved[~ends].max()), 4)}

    gate("age_kit_ends", kit_box)

    def up_to():
        o = make_walls(door=False)
        loops(o, max_len=0.25)
        co = coords(o)
        t = np.clip(co[:, 2] / H, 0.0, 1.0)
        bound = 0.1 * (0.3 + 0.7 * (1.0 - t) ** 2)
        worst, over = 0.0, 0.0
        mesh = o.data.copy()
        for seed in range(8):
            o.data = mesh.copy()
            age(o, amount=0.1, seed=seed, lock=())
            moved = np.linalg.norm(coords(o) - co, axis=1)
            worst = max(worst, float(moved.max()))
            over = max(over, float((moved - bound).max()))
        return worst <= 0.1 + 1e-5 and over <= 1e-5, {"amount_m": 0.1, "moved_m": round(worst, 4),
                                                      "over_the_height_profile_m": round(over, 4)}

    gate("age_up_to_amount", up_to)

    def shared_density():
        a = cube("SharedA", 1.0)
        b = bpy.data.objects.new("SharedB", a.data)
        bpy.context.scene.collection.objects.link(b)
        bpy.context.view_layer.update()
        density(a, 256, texture_px=512)
        got = [density(x, texture_px=512)["before"]["median"] for x in (a, b)]
        return abs(got[0] - 256) < 1 and abs(got[1] - 512) < 1, {"set": got[0], "the_other": got[1]}

    gate("density_shared_mesh", shared_density)

    def thick_door():
        o = make_thick()
        r = foundation(o, depth=4.0)
        tree = BVHTree.FromObject(o, bpy.context.evaluated_depsgraph_get())
        outside = tree.ray_cast(Vector((0.0, -5.0, -2.0)), Vector((0.0, 1.0, 0.0)))[0]
        inside = tree.ray_cast(Vector((0.0, 0.0, -2.0)), Vector((0.0, -1.0, 0.0)))[0]
        bm = bmesh.new()
        bm.from_mesh(o.data)
        open_above = sum(1 for e in bm.edges if e.is_boundary and max(v.co.z for v in e.verts) > -3.9)
        bm.free()
        ys = [None if hit is None else round(hit.y, 3) for hit in (outside, inside)]
        return ys == [-W / 2, -W / 2 + T] and open_above == 0, {
            "hit_from_outside_and_inside_y": ys, "open_edges_above_the_bottom": open_above, "did": r["did"]}

    gate("foundation_thick_door", thick_door)

    def every_tile_masked():
        roof, tile = make_roof(), make_tile()
        arch["roof_edges"](roof, tile, rows=1, seed=2)
        r = masks(roof, entries={ROOF: 2})
        path = os.path.join(out_dir, "roof.glb")
        arch["export_glb"](["Roof"], path, animations=False)
        prims = primitives(path)
        bare = sum(1 for p in prims if "_ENTRY" not in p or "_OCCL" not in p)
        entries = sorted({int(round(float(v))) for p in prims if "_ENTRY" in p for v in p["_ENTRY"][:, 0]})
        return len(prims) > 1 and bare == 0 and entries == [2], {
            "primitives": len(prims), "without_masks": bare, "entries": entries}

    gate("masks_roof_tiles", every_tile_masked)

    def copied_twice():
        o = make_walls()
        variant(o)
        meshes = len(bpy.data.meshes)
        objects = len(bpy.data.objects)
        r = variant(o)
        names = sorted(x.name for x in bpy.data.objects if x.name.startswith("Walls_n64"))
        return (names == ["Walls_n64"] and r["variant"] == "Walls_n64" and len(bpy.data.meshes) == meshes
                and len(bpy.data.objects) == objects and r["did"][-1] == "replaced Walls_n64"), {
            "copies": names, "meshes": [meshes, len(bpy.data.meshes)], "objects": [objects, len(bpy.data.objects)]}

    gate("variant_replaces", copied_twice)

    def flags_kept():
        o = cube("SmoothBeam", 1.0)
        for p in o.data.polygons:
            p.use_smooth = p.normal.z < 0.5
        soft_edges(o, width=0.05)
        v = bpy.data.objects[variant(o, colors=False)["variant"]]
        got = sorted((p.use_smooth, p.normal.z < 0.5) for p in v.data.polygons)
        return got == [(False, False)] + [(True, True)] * 5, {"smooth_and_not_the_top": got}

    gate("variant_keeps_shading", flags_kept)

    def other_seed():
        o = make_walls()
        loops(o, max_len=0.5)
        masks(o, seed=4)
        first = arch["_arch_read_surf"](o.data).copy()
        masks(o, seed=5)
        changed = float(np.abs(arch["_arch_read_surf"](o.data) - first).max())
        return changed > 1.0 / 255.0, {"largest_change": round(changed, 4)}

    gate("masks_seed", other_seed)

    def drawings_dry():
        front = os.path.join(out_dir, "front_drawing.png")
        before = scene_hash()
        r = arch["elevations"](front, 3.6, side=front, dry_run=True)
        return scene_hash() == before and r["views"]["front"]["px_per_m"] > 0, r["views"]

    gate("elevations_dry", drawings_dry)

    def whole_chain():
        o = make_thick()
        foundation(o, depth=4.0)
        loops(o, max_len=0.5)
        aged = age(o, amount=0.1, seed=3)
        before = face_keys(o, skip_under=True)
        soft_edges(o, width=0.02)
        r = stitch(o, px_per_m=256, texture_px=512)
        seams = wall_seams(o, 2.0)
        points = {p for f in before for p in f}
        texels = density(o, texture_px=512)["before"]
        marked = masks(o, entries=[PLASTER, BRICK], seed=3)
        copy = variant(o, entry_colors={BRICK: (150, 70, 55)})
        v = bpy.data.objects[copy["variant"]]
        after = face_keys(v)
        # The same vertices, and every face of the copy a face of the house or half of one.
        stray = [f for f in after if not any(set(f) <= set(g) for g in before)]
        lost = [g for g in before if not any(set(f) <= set(g) for f in after)]
        same = {p for f in after for p in f} == points and not stray and not lost
        path = os.path.join(out_dir, "thick_house.glb")
        arch["export_glb"](["House"], path, animations=False)
        console = os.path.join(out_dir, "thick_house_n64.glb")
        arch["export_glb"]([v.name], console, animations=False)
        masked = all("_ENTRY" in p for p in primitives(path))
        colored = all("COLOR_0" in p for p in primitives(console))
        if render:
            arch["part_sheet"](os.path.join(out_dir, "thick_sheet.png"), o)
        ok = (aged["max_move_m"] <= 0.1 + 1e-5 and r["closed"] >= 1 and seamless(seams, reveal=True)
              and abs(texels["median"] - 256) < 13 and marked["dirt_max"] > 0.5 and same
              and masked and colored)
        return ok, {"aged_m": aged["max_move_m"], "seams": seams, "px_per_m": texels["median"],
                    "dirt_max": marked["dirt_max"], "console_stray_faces": len(stray), "console_lost_faces": len(lost),
                    "triangles": [copy["triangles_before"], copy["triangles_after"]],
                    "masks_exported": masked, "console_colored": colored}

    gate("chain_thick_house", whole_chain)

    def thin_posts():
        square = add_box("Post", (0.05, 0.05, 2.0), (0, 0, 0))
        square.data.transform(Matrix.Translation((0, 0, 1.0)))
        ring = lambda z: [(0.03 * math.cos(2 * math.pi * k / 16), 0.03 * math.sin(2 * math.pi * k / 16), z)
                          for k in range(16)]
        round_ = link("Rod", tube([ring(0.0), ring(1.0), ring(2.0)]), [PLASTER])
        found, ok = {}, True
        for o in (square, round_):
            r = stitch(o, px_per_m=256, texture_px=512)
            bm = bmesh.new()
            bm.from_mesh(o.data)
            bm.normal_update()
            uv = bm.loops.layers.uv.active
            ratios = []
            for f in bm.faces:
                if abs(f.normal.z) >= 0.3:
                    continue
                t = Vector((0, 0, 1)).cross(f.normal).normalized()
                for l in f.loops:
                    run = (l.link_loop_next.vert.co - l.vert.co).dot(t)
                    if abs(run) > 0.005:
                        ratios.append((l.link_loop_next[uv].uv.x - l[uv].uv.x) * 2.0 / run)
            bm.free()
            found[o.name] = {"u_over_length": [round(min(ratios), 3), round(max(ratios), 3)],
                             "closed": r["closed"], "breaks": len(r["breaks"])}
            # Far shorter than the texture: true to length, with its one break named.
            ok &= min(ratios) > 0.95 and max(ratios) < 1.05 and r["closed"] == 1 and len(r["breaks"]) == 1
        return ok, found

    gate("stitch_thin_posts", thin_posts)

    def two_columns():
        bm = bmesh.new()
        for x in (-1.15, 1.15):
            bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation((x, 0, 1.2))
                                  @ Matrix.Diagonal((0.3, 0.3, 2.4, 1.0)))
        o = link("Columns", bm, [PLASTER])
        r = foundation(o, depth=4.0)
        tree = BVHTree.FromObject(o, bpy.context.evaluated_depsgraph_get())
        slab = tree.ray_cast(Vector((0.0, 0.0, 1.0)), Vector((0.0, 0.0, -1.0)))[0]
        wall = tree.ray_cast(Vector((0.0, -5.0, -2.0)), Vector((0.0, 1.0, 0.0)))[0]
        return slab is None and wall is None and r["faces_added"] == 8, {
            "slab_between": slab is not None, "wall_between": wall is not None, "did": r["did"]}

    gate("foundation_columns", two_columns)

    def socket_inside():
        o = add_box("KitWall", (4.0, 0.3, 3.0), (0, 0, 0))
        o.data.transform(Matrix.Translation((0, 0, 1.5)))
        for name, x in (("snap.end", -2.0), ("snap.short", 1.9)):
            e = bpy.data.objects.new(name, None)
            bpy.context.scene.collection.objects.link(e)
            e.parent = o
            e.location = (x, 0.0, 1.5)
        bpy.context.view_layer.update()
        r = age(o, amount=0.1, seed=1, dry_run=True)
        named = r.get("sockets_off_end")
        return named == ["snap.short"] and any("snap.short" in d for d in r["did"]), {
            "sockets_off_end": named, "did": r["did"]}

    gate("age_socket_off_the_end", socket_inside)

    if render:
        def sheet_of_instances():
            roof, tile = make_roof(), make_tile()
            arch["roof_edges"](roof, tile, rows=1, seed=2)
            before = sorted(a.name for a in tile.data.attributes)
            arch["part_sheet"](os.path.join(out_dir, "roof_sheet.png"), roof, res=128)
            left = sorted(a.name for a in tile.data.attributes)
            return left == before, {"left_on_the_tile": len(left) - len(before)}

        gate("part_sheet_instances", sheet_of_instances)
    clear_scene()


def main(out_dir, render, report):
    global arch
    arch = load_tools(out_dir, "qa_render.py", "ref_tools.py", "trino_export.py", "arch_tools.py")
    foundation, loops, age, soft_edges = (arch[n] for n in ("foundation", "loops", "age", "soft_edges"))
    roof_edges, stitch, masks = arch["roof_edges"], arch["stitch_corner"], arch["masks"]
    bake_maps, density, variant = arch["bake_maps"], arch["density"], arch["variant"]
    export = arch["export_glb"]

    # ---- foundation --------------------------------------------------------------
    walls = make_walls()
    dry_runs_change_nothing(report, "foundation_dry", [lambda: foundation(walls, dry_run=True)])
    before_uv = density(walls, texture_px=512)["before"]["median"]
    r = foundation(walls, depth=4.0)
    z = coords(walls)[:, 2]
    under = arch["_arch_attr_bools"](walls.data, "arch_under")
    # v = z / 2 on every wall: the underground continues it exactly.
    off = 0.0
    uv = walls.data.uv_layers.active.data
    for p in walls.data.polygons:
        for li in p.loop_indices:
            vz = walls.data.vertices[walls.data.loops[li].vertex_index].co.z
            off = max(off, abs(uv[li].uv.y - vz * 0.5))
    report.checks("foundation", {
        "bottom": (float(z.min()), -4.0, 1e-5), "top": (float(z.max()), H, 1e-5),
        "under_faces": (int(under.sum()), r["faces_added"], None), "uv_continues": (off, 0.0, 1e-4)})
    tree = BVHTree.FromObject(walls, bpy.context.evaluated_depsgraph_get())
    step = tree.ray_cast(Vector((0.0, -5.0, -2.0)), Vector((0.0, 1.0, 0.0)))[0]
    report.gate("foundation_door", step is not None and abs(step.y + W / 2) < 1e-4
                and "closed 1 opening(s) underground" in r["did"], r["did"])
    again = foundation(walls)
    report.gate("foundation_once", again["did"] == ["nothing: it already has a foundation"], again["did"])
    box = cube("SlabDefect", 1.0, (10, 0, 0.5))
    r = foundation(box, depth=2.0)
    report.gate("foundation_underside", "removed 1 underside face(s)" in r["did"]
                and abs(coords(box)[:, 2].min() + 2.5) < 1e-5, r["did"])
    bpy.data.objects.remove(box)

    # ---- loops --------------------------------------------------------------------
    dry_runs_change_nothing(report, "loops_dry", [lambda: loops(walls, max_len=0.5, dry_run=True)])
    n_before = len(walls.data.vertices)
    loops(walls, max_len=0.5)
    longest = edge_lengths(walls)
    off = 0.0
    uv = walls.data.uv_layers.active.data
    for p in walls.data.polygons:
        for li in p.loop_indices:
            vz = walls.data.vertices[walls.data.loops[li].vertex_index].co.z
            off = max(off, abs(uv[li].uv.y - vz * 0.5))
    report.gate("loops", longest <= 0.5 + 1e-4 and len(walls.data.vertices) > n_before and off < 1e-4,
                {"longest_edge_m": round(longest, 4), "vertices": [n_before, len(walls.data.vertices)],
                 "uv_off": off})
    r = loops(walls, max_len=0.5)
    report.gate("loops_enough", not r["cuts"], r["cuts"])
    smooth = cube("SmoothBeam", 1.0, (10, 0, 0))
    for p in smooth.data.polygons:
        p.use_smooth = p.normal.z < 0.5
    loops(smooth, max_len=0.5)
    shading = {(p.use_smooth, p.normal.z < 0.5) for p in smooth.data.polygons}
    report.gate("loops_keeps_shading", shading == {(True, True), (False, False)}, sorted(shading))
    bpy.data.objects.remove(smooth)

    # ---- age: two parts still join --------------------------------------------------
    def part(name, x):
        o = make_walls(name, door=False)
        bm = bmesh.new()
        bm.from_mesh(o.data)
        # Keep the front wall only: an open strip with its two ends to join.
        gone = [f for f in bm.faces if f.calc_center_median().y > -W / 2 + 0.01]
        bmesh.ops.delete(bm, geom=gone, context='FACES')
        bm.to_mesh(o.data)
        bm.free()
        o.location = (x, 5.0, 0.0)
        loops(o, max_len=0.5)
        return o

    def seam_matches(a, b):
        pa, pb = profile(a, W / 2), profile(b, -W / 2)
        return len(pa) > 2 and len(pa) == len(pb) and all(
            abs(u[0] - v[0]) < 1e-3 and abs(u[1] - v[1]) < 1e-3 for u, v in zip(pa, pb))

    a, b = part("PartA", -W / 2), part("PartB", W / 2)
    report.gate("age_seam_before", seam_matches(a, b), "the fresh parts join")
    dry_runs_change_nothing(report, "age_dry", [lambda: age(a, amount=0.1, seed=1, dry_run=True)])
    base = coords(a)
    ra = age(a, amount=0.1, seed=1, lock=("borders",))
    age(b, amount=0.1, seed=2, lock=("borders",))
    moved = np.linalg.norm(coords(a) - base, axis=1)
    report.gate("age_moves", ra["max_move_m"] > 0.03 and ra["mean_move_low_m"] > ra["mean_move_high_m"] * 1.3,
                {k: ra[k] for k in ("max_move_m", "mean_move_low_m", "mean_move_high_m", "locked")})
    report.gate("age_joins", seam_matches(a, b), "open borders unmoved: the profiles still match")

    def kit_part(o, file):
        """A copy of a front wall as a part of a kit: its origin in the middle of its foot, a
        `snap.side` at each end facing out (an empty faces its -Y). `arch_smoke.rs` runs
        `kit check` over these."""
        part_ = o.copy()
        part_.data = o.data.copy()
        bpy.context.scene.collection.objects.link(part_)
        part_.data.transform(Matrix.Translation((0.0, W / 2, 0.0)))
        part_.location = (0.0, 0.0, 0.0)
        made = [part_]
        for x, degrees in ((W / 2, 90.0), (-W / 2, -90.0)):
            e = bpy.data.objects.new("snap.side", None)
            bpy.context.scene.collection.objects.link(e)
            e.parent = part_
            e.matrix_basis = Matrix.Translation((x, 0.0, 0.0)) @ Matrix.Rotation(math.radians(degrees), 4, 'Z')
            made.append(e)
        bpy.context.view_layer.update()
        export([part_.name], os.path.join(out_dir, file), animations=False)
        for m in made:
            bpy.data.objects.remove(m, do_unlink=True)

    kit_part(a, "kit_aged_a.glb")
    kit_part(b, "kit_aged_b.glb")
    c, d = part("PartC", -W / 2), part("PartD", -W / 2)
    age(c, amount=0.1, seed=1, lock=("borders",))
    age(d, amount=0.1, seed=3, lock=("borders",))
    report.gate("age_seed", np.allclose(coords(c), coords(a)) and not np.allclose(coords(d), coords(a)),
                "the same seed, the same mesh; another seed, another")
    s = part("PartS", 0.0)
    socket = s.children[0]
    socket.location = (0.0, -W / 2, 1.0)
    bpy.context.view_layer.update()
    base = coords(s)
    age(s, amount=0.1, seed=1, lock=("sockets",), socket_radius=0.4)
    moved = np.linalg.norm(coords(s) - base, axis=1)
    near = np.linalg.norm(base - np.array((0.0, -W / 2, 1.0)), axis=1)
    report.gate("age_sockets", (near <= 0.4).any() and moved[near <= 0.4].max() == 0.0 and moved[near > 1.0].max() > 0.01,
                {"locked_max_m": float(moved[near <= 0.4].max()), "far_max_m": round(float(moved[near > 1.0].max()), 4)})
    try:
        age(s, lock=("no_such_group",), dry_run=True)
        named = "no error"
    except ValueError as err:
        named = str(err)
    report.gate("age_unknown_lock", "no_such_group" in named, named)
    bpy.data.objects.remove(s, do_unlink=True)
    e, f = part("PartE", -W / 2), part("PartF", W / 2)
    age(e, amount=0.1, seed=1, lock=())
    age(f, amount=0.1, seed=2, lock=())
    report.gate("age_defect", not seam_matches(e, f), "planted: with nothing locked the seam opens")
    kit_part(e, "kit_open_a.glb")
    kit_part(f, "kit_open_b.glb")
    for o in (a, b, c, d, e, f):
        bpy.data.objects.remove(o, do_unlink=True)

    # ---- stitched corners and density ----------------------------------------------
    jumps = uv_break_at_corners(walls)
    report.gate("stitch_defect", max(jumps.values()) > 0.5, f"before: {jumps}")
    dry_runs_change_nothing(report, "stitch_dry", [lambda: stitch(walls, px_per_m=256, texture_px=512, dry_run=True)])
    r = stitch(walls, px_per_m=256, texture_px=512)
    jumps = uv_break_at_corners(walls)
    unbroken = sorted(jumps.values())[:-1]
    repeats = sorted(jumps.values())[-1]
    dens = density(walls, texture_px=512)["before"]
    report.checks("stitch", {
        "closed": (r["closed"], 1, None), "corners": (r["corners"], 4, None),
        "continuous_corners": (max(unbroken), 0.0, 1e-4),
        "seam_whole_repeats": (abs(repeats - round(repeats)), 0.0, 1e-3),
        "own_break": (r["max_break_uv"], 0.0, 1e-4),
        "px_per_m": (dens["median"], 256.0, 256.0 * 0.05)})

    unit = cube("DensityCube", 1.0, (0, -10, 0))
    got = density(unit, texture_px=512)["before"]["median"]
    unit.scale = (2, 2, 2)
    bpy.context.view_layer.update()
    scaled = density(unit, texture_px=512)["before"]["median"]
    unit.scale = (1, 1, 1)
    bpy.context.view_layer.update()
    dry_runs_change_nothing(report, "density_dry", [lambda: density(unit, 256, texture_px=512, dry_run=True)])
    density(unit, 256, texture_px=512)
    halved = density(unit, texture_px=512)["before"]["median"]
    report.checks("density", {"one_repeat": (got, 512.0, 0.5), "scaled_twice": (scaled, 256.0, 0.5),
                              "set": (halved, 256.0, 0.5)})
    # Underground faces don't count: ruin their UVs, the median stays.
    keep = density(walls, texture_px=512)["before"]["median"]
    uv = walls.data.uv_layers.active.data
    under = arch["_arch_attr_bools"](walls.data, "arch_under")
    saved = [tuple(u.uv) for u in uv]
    for p in walls.data.polygons:
        if under[p.index]:
            for li in p.loop_indices:
                uv[li].uv = (uv[li].uv.x * 40, uv[li].uv.y * 40)
    report.gate("density_underground", abs(density(walls, texture_px=512)["before"]["median"] - keep) < 1e-3
                and under.any(), {"median": keep, "under_faces": int(under.sum())})
    for u, s in zip(uv, saved):
        u.uv = s
    bpy.data.objects.remove(unit)

    # ---- masks ------------------------------------------------------------------
    dry_runs_change_nothing(report, "masks_dry", [lambda: masks(walls, entries=[PLASTER, BRICK], dry_run=True)])
    try:
        masks(walls, entries=[PLASTER])
        named = "no error"
    except ValueError as err:
        named = str(err)
    report.gate("masks_unknown_entry", "brick" in named, named)
    # An inside corner: a floor and a wall standing on it.
    bm = bmesh.new()
    for x0 in (0.0, 0.5, 1.0, 1.5):
        for y0 in (0.0, 0.5, 1.0, 1.5):
            quad(bm, [(x0, y0, 0), (x0 + .5, y0, 0), (x0 + .5, y0 + .5, 0), (x0, y0 + .5, 0)], 0)
        for z0 in (0.0, 0.5, 1.0, 1.5):
            quad(bm, [(x0, 2.0, z0), (x0 + .5, 2.0, z0), (x0 + .5, 2.0, z0 + .5), (x0, 2.0, z0 + .5)], 0)
    corner = link("Corner", bm, [PLASTER], (20, 0, 0))
    masks(corner, dirt=False, ao={"rays": 96, "distance": 2.0})
    occ = {}
    surf = arch["_arch_read_surf"](corner.data)
    for p in corner.data.polygons:
        for li in p.loop_indices:
            co = corner.data.vertices[corner.data.loops[li].vertex_index].co
            if p.normal.z > 0.5:
                occ.setdefault(round(2.0 - co.y, 2), []).append(float(surf[li, 2]))
    near, far = np.mean(occ[0.0]), np.mean(occ[2.0])
    report.gate("masks_occlusion", near < far - 0.2, {"at_the_wall": round(float(near), 3),
                                                      "two_metres_off": round(float(far), 3)})
    bpy.data.objects.remove(corner)
    r = masks(walls, entries=[PLASTER, BRICK], seed=4)
    surf = arch["_arch_read_surf"](walls.data)
    entry_ok = all(int(round(surf[li, 0])) == p.material_index for p in walls.data.polygons for li in p.loop_indices)
    foot, head = [], []
    under = arch["_arch_attr_bools"](walls.data, "arch_under")
    for p in walls.data.polygons:
        if under[p.index]:
            continue
        for li in p.loop_indices:
            z = walls.data.vertices[walls.data.loops[li].vertex_index].co.z
            (foot if z < 0.05 else head if z > 2.0 else []).append(float(surf[li, 1]))
    report.gate("masks", entry_ok and np.mean(foot) > np.mean(head) + 0.25 and r["faces_per_entry"].keys() == {"0", "1"},
                {"faces_per_entry": r["faces_per_entry"], "dirt_foot": round(float(np.mean(foot)), 3),
                 "dirt_top": round(float(np.mean(head)), 3), "occlusion_min": r["occlusion_min"]})
    first = surf.copy()
    masks(walls, entries=[PLASTER, BRICK], seed=4)
    report.gate("masks_same", np.array_equal(first, arch["_arch_read_surf"](walls.data)), "same seed, same masks")

    # ---- roof edges ----------------------------------------------------------------
    roof, tile = make_roof(), make_tile()
    dry_runs_change_nothing(report, "roof_dry", [lambda: roof_edges(roof, tile, seed=2, dry_run=True)])
    r1 = roof_edges(roof, tile, rows=1, seed=2)
    r = roof_edges(roof, tile, rows=2, seed=2)
    kids = [c for c in roof.children]
    eave_len = W + 0.4
    per_eave = round(eave_len / 0.28)
    report.checks("roof_edges", {
        "runs": (r["runs"], {"eave": 2, "verge": 4, "ridge": 1}, None),
        "eaves_one_row": (r1["eaves"], 2 * per_eave, None),
        "eaves_two_rows": (r["eaves"], 2 * (per_eave + per_eave - 1), None),
        "replaced": (len(kids), r["instances"], None),
        "instanced": (len({c.data.name for c in kids}), 1, None)})
    at = [tuple(np.round(np.array(c.matrix_basis).ravel(), 5)) for c in kids]
    r = roof_edges(roof, tile, rows=2, seed=2)
    again = [tuple(np.round(np.array(c.matrix_basis).ravel(), 5)) for c in roof.children]
    roof_edges(roof, tile, rows=2, seed=3)
    other = [tuple(np.round(np.array(c.matrix_basis).ravel(), 5)) for c in roof.children]
    report.gate("roof_seeded", sorted(at) == sorted(again) and sorted(at) != sorted(other),
                "the same seed, the same tiles")
    # Each a little off: the eave tiles' origins sit near their eave, their heights a few mm apart.
    roof_edges(roof, tile, rows=1, seed=2)
    eaves = [c for c in roof.children if c["arch_roof_edge"] == "eave"]
    lift = [c.matrix_basis.translation.z - H for c in eaves]
    turned = [abs(c.matrix_basis.to_3x3().normalized()[0][1]) for c in eaves]
    report.gate("roof_jitter", 0.001 < max(lift) - min(lift) < 0.05 and max(turned) > 1e-3
                and max(turned) < math.sin(math.radians(4)),
                {"lift_spread_mm": round((max(lift) - min(lift)) * 1000, 2), "turn": round(max(turned), 4)})
    tile.hide_render = True

    # ---- the house, exported ------------------------------------------------------
    foundation(roof)  # a roof has no lower border at its bottom: nothing to do but safe
    masks(roof, dirt={"ground": 0.0, "cavity": 0.0}, entries={ROOF: 2})
    house = os.path.join(out_dir, "house.glb")
    export(["Walls", "Roof"], house, animations=False)
    prims = primitives(house)
    names = ("_ENTRY", "_DIRT", "_OCCL", "_WET")
    masked = [p for p in prims if "_ENTRY" in p]
    ok = len(masked) == len(prims) > 0 and all(n in p and p[n].dtype == np.float32 and p[n].shape == (len(p["POSITION"]), 1)
                              and p[n].min() >= 0.0 for p in masked for n in names)
    entries = sorted({int(round(float(v))) for p in masked for v in p["_ENTRY"][:, 0]})
    dirt = max(float(p["_DIRT"].max()) for p in masked) if ok else 0.0
    colored = [k for p in prims for k in p if k.startswith("COLOR")]
    report.gate("masks_exported", ok and entries == [0, 1, 2] and dirt > 0.5 and not colored,
                {"primitives": len(prims), "entries": entries, "dirt_max": round(dirt, 3), "color_sets": colored})

    # ---- soft edges -------------------------------------------------------------------
    soft = cube("SoftBox", 1.0, (0, -20, 0))
    dry_runs_change_nothing(report, "soft_dry", [lambda: soft_edges(soft, width=0.06, dry_run=True)])
    r = soft_edges(soft, width=0.06)
    soft.location = (0, 0, 0)
    bpy.context.view_layer.update()
    soft_path = os.path.join(out_dir, "soft_box.glb")
    export(["SoftBox"], soft_path, animations=False)
    six = cube("BevelBox", 1.0)
    bm = bmesh.new()
    bm.from_mesh(six.data)
    bmesh.ops.bevel(bm, geom=bm.edges[:], offset=0.06, segments=6, profile=0.5, affect='EDGES')
    for face in bm.faces:
        face.smooth = True
    bm.to_mesh(six.data)
    bm.free()
    arch["_arch_canon"](six)
    # The reference: the same rounded box with the normals of the exact rounded surface.
    rounded = []
    for v in six.data.vertices:
        inner = Vector([max(-0.44, min(0.44, c)) for c in v.co])
        rounded.append(tuple((v.co - inner).normalized()))
    six.data.normals_split_custom_set_from_vertices(rounded)
    six_path = os.path.join(out_dir, "bevel6_box.glb")
    export(["BevelBox"], six_path, animations=False)
    flat = cube("PlainBox", 1.0)
    bm = bmesh.new()
    bm.from_mesh(flat.data)
    bmesh.ops.bevel(bm, geom=bm.edges[:], offset=0.06, segments=1, profile=0.5, affect='EDGES')
    for face in bm.faces:
        face.smooth = True  # smooth, but unweighted
    bm.to_mesh(flat.data)
    bm.free()
    arch["_arch_canon"](flat)
    plain_path = os.path.join(out_dir, "plain_box.glb")
    export(["PlainBox"], plain_path, animations=False)
    sizes = {n: len(glb_triangles(p)[0]) for n, p in (("soft", soft_path), ("six", six_path))}
    pos, nrm = glb_triangles(soft_path)
    on_face = (np.abs(np.abs(pos).max(axis=2) - 0.5) < 1e-4).any(axis=1)
    big = np.linalg.norm(np.cross(pos[:, 1] - pos[:, 0], pos[:, 2] - pos[:, 0]), axis=1) > 0.5
    face_n = np.cross(pos[big, 1] - pos[big, 0], pos[big, 2] - pos[big, 0])
    face_n /= np.linalg.norm(face_n, axis=1, keepdims=True)
    tilt = np.degrees(np.arccos(np.clip(np.einsum("ti,tvi->tv", face_n, nrm[big]), -1, 1))).max()
    errors, plain_errors = [], []
    pictures = []
    for light in ((0.4, -0.5, 0.75), (-0.8, -0.2, 0.55)):
        s, cs = render_glb(soft_path, light)
        g, cg = render_glb(six_path, light)
        p, cp = render_glb(plain_path, light)
        both = cs & cg
        errors.append(float(np.abs(s - g)[both].mean() * 255))
        plain_errors.append(float(np.abs(p - g)[cp & cg].mean() * 255))
        pictures.append(np.concatenate([s, g, np.clip(np.abs(s - g) * 4, 0, 1)], axis=1))
    save_gray(os.path.join(out_dir, "soft_vs_bevel6.png"), np.concatenate(pictures, axis=0))
    report.gate("soft_edges", sizes["soft"] == 44 and tilt < 0.5 and max(errors) < 2.0
                and all(plain > 2 * e for plain, e in zip(plain_errors, errors)),
                {"triangles": sizes["soft"], "bevel6_triangles": sizes["six"],
                 "flat_face_tilt_deg": round(float(tilt), 2),
                 "mean_error_255": [round(e, 3) for e in errors],
                 "unweighted_error_255": [round(e, 3) for e in plain_errors]})

    # ---- bake maps --------------------------------------------------------------------
    low, high = ornament()
    maps = os.path.join(out_dir, "ornament")
    dry_runs_change_nothing(report, "bake_dry", [lambda: bake_maps(high, low, size=32, samples=4, out=maps, dry_run=True)])
    r = bake_maps(high, low, size=128, out=maps, samples=32)
    planted = bake_maps(high, low, size=64, out=None, samples=0, cage=0.002)
    report.gate("bake_missed", r["missed"] == 0 and planted["missed"] > 20,
                {"missed": r["missed"], "planted_short_cage": planted["missed"]})
    images = {k: load_png(f"{maps}_{k}.png") for k in ("n", "orm", "h")}
    n_map, orm, height = images["n"], images["orm"], images["h"]
    # The pair at the origin, for the engine's own proof (`crates/platform-pc/tests`), the
    # relief at half the squares: a file small enough to keep.
    coarse_low, coarse_high = ornament(48)
    coarse_high.data.materials.clear()  # its base color would tint it apart from the square
    for o, file in ((coarse_low, "ornament_low.glb"), (coarse_high, "ornament_high.glb")):
        o.location = (0.0, 0.0, 0.0)
        bpy.context.view_layer.update()
        export([o.name], os.path.join(out_dir, file), animations=False)
        bpy.data.objects.remove(o, do_unlink=True)
    # Flat corner of the plate; green up on the dome's upper half (higher v = top of the image).
    flat_px = n_map[6, 6]
    dome_top = n_map[int(128 * 0.28), 64]
    dome_bottom = n_map[int(128 * 0.72), 64]
    report.checks("bake_maps", {
        "flat": (list(map(int, flat_px)), [128, 128, 255], 1.01),
        "green_up_top": (bool(dome_top[1] > 160), True, None),
        "green_up_bottom": (bool(dome_bottom[1] < 96), True, None),
        "height_white_on_top": (int(height[64, 64][0]), 255, 2),
        "height_black_at_base": (int(height[6, 6][0]), 0, 2),
        "roughness": (int(orm[64, 64][1]), int(0.3 * 255 + 0.5), 1),
        "contact_darker": (bool(orm[int(128 * 0.5), int(128 * 0.18)][0] < orm[6, 6][0]), True, None)})
    errors, flat_errors, pictures = [], [], []
    for light in ((0.55, 0.45, 0.70), (-0.75, -0.35, 0.56)):
        truth = shade_high(high, light)
        baked = shade_low(n_map, light)
        bare = shade_low(np.full_like(n_map, (128, 128, 255)), light)
        errors.append(float(np.abs(truth - baked).mean() * 255))
        flat_errors.append(float(np.abs(truth - bare).mean() * 255))
        pictures.append(np.concatenate([truth, baked, np.clip(np.abs(truth - baked) * 4, 0, 1)], axis=1))
    save_gray(os.path.join(out_dir, "bake_vs_high.png"), np.concatenate(pictures, axis=0))
    report.gate("bake_lit", max(errors) < 4.0 and min(flat_errors) > max(errors) * 3,
                {"mean_error_255": [round(e, 2) for e in errors],
                 "without_the_map_255": [round(e, 2) for e in flat_errors]})

    # ---- drawings ------------------------------------------------------------------------
    drawing = np.full((420, 400, 3), 255)
    drawing[60:420, 50:350] = 60  # a 3 x 3.6 m facade at 100 px/m, ground at the bottom
    front = os.path.join(out_dir, "front_drawing.png")
    arch["_arch_write_png"](front, drawing)
    r = arch["elevations"](front, 3.6, side=front)
    planes = [o for o in bpy.data.objects if o.name.startswith("RefPlane_")]
    figure = [o for o in bpy.data.objects if o.name.startswith("RefFigure_")]
    report.checks("elevations", {
        "px_per_m": (r["views"]["front"]["px_per_m"], 100.0, 0.5),
        "width": (r["views"]["front"]["width_m"], 4.0, 0.05),
        "planes": (len(planes) >= 2, True, None),
        "figure": (round(max((o.dimensions.z for o in figure), default=0), 1), 1.8, 0.05)})
    for o in list(bpy.data.objects):
        if o.name.startswith("Ref"):
            bpy.data.objects.remove(o, do_unlink=True)

    # ---- part sheet ----------------------------------------------------------------------
    if render:
        sheet = os.path.join(out_dir, "part_sheet.png")
        before_mats = [m.name for m in walls.data.materials]
        before_attrs = sorted(a.name for a in walls.data.attributes)
        arch["part_sheet"](sheet, walls)
        report.gate("part_sheet", os.path.getsize(sheet) > 5000
                    and [m.name for m in walls.data.materials] == before_mats
                    and sorted(a.name for a in walls.data.attributes) == before_attrs,
                    {"bytes": os.path.getsize(sheet), "left_alone": True})

    # ---- console variant ------------------------------------------------------------------
    dry_runs_change_nothing(report, "variant_dry", [lambda: variant(walls, dry_run=True), lambda: variant(soft, dry_run=True)])
    vw = variant(walls, entry_colors={BRICK: (150, 70, 55)})
    vr = variant(roof)
    vs = variant(soft)
    kept = variant(roof, tier="n3ds", colors=False)
    report.gate("variant_keeps_masks", arch["_arch_read_surf"](bpy.data.objects[kept["variant"]].data) is not None,
                "colors=False strips geometry only")
    walls64 = bpy.data.objects[vw["variant"]]
    col = walls64.data.color_attributes["Col"].data
    lum_foot, lum_top = [], []
    for p in walls64.data.polygons:
        for li in p.loop_indices:
            z = walls64.data.vertices[walls64.data.loops[li].vertex_index].co.z
            if p.material_index == 0:
                lum = sum(col[li].color[:3]) / 3
                (lum_foot if z < 1.01 else lum_top if z > 2.0 else []).append(lum)
    low_z = min(v.co.z for v in walls64.data.vertices)
    house64 = os.path.join(out_dir, "house_n64.glb")
    export([vw["variant"], vr["variant"]], house64, animations=False)
    p64 = primitives(house64)
    report.checks("variant", {
        "fewer_triangles": (vw["triangles_after"] < vw["triangles_before"], True, None),
        "no_underground": (low_z >= -1e-4, True, None),
        "chamfers_gone": (vs["triangles_after"], 12, None),
        "roof_edges_dropped": (vr["roof_edges_dropped"] > 0, True, None),
        "no_roof_edges": (len(bpy.data.objects[vr["variant"]].children), 0, None),
        "no_masks": (any("_ENTRY" in p for p in p64), False, None),
        "vertex_colors": (all("COLOR_0" in p for p in p64), True, None),
        "sockets_kept": (len([c for c in walls64.children if c.name.startswith("snap.")]), 2, None)})

    review_gates(out_dir, render, report)

    # ---- the skill's examples, as written ----------------------------------------------
    clear_scene()
    skill = os.path.join(REPO_ROOT, ".agents", "skills", "blender-asset", "references", "buildings.md")
    blocks = re.findall(r"^```python\n(.*?)^```", open(skill, encoding="utf-8").read(), re.M | re.S)
    space = {"REPO": REPO_ROOT, "OUT": os.path.join(out_dir, "examples")}
    os.makedirs(space["OUT"], exist_ok=True)
    for i, block in enumerate(blocks):
        exec(compile(block, f"buildings.md block {i}", "exec"), space)
    helpers = ("foundation", "age", "loops", "soft_edges", "roof_edges", "stitch_corner", "masks",
               "bake_maps", "density", "elevations", "variant", "part_sheet")
    missing = [h for h in helpers if not any(re.search(rf"\b{h}\(", b) for b in blocks)]
    report.gate("skill_examples", not missing, {"blocks": len(blocks), "without_an_example": missing})


# ---- the ornament: a high-poly plate with a dome, and its flat low quad ---------------------
DOME = 0.28  # radius on a 1 x 1 plate


def ornament(n=96):
    """A raised dome on a plate (`n` squares a side) and the flat square it is baked on."""
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    vs = []
    for j in range(n + 1):
        row = []
        for i in range(n + 1):
            x, y = i / n - 0.5, j / n - 0.5
            r = math.hypot(x, y)
            z = math.sqrt(max(DOME * DOME - r * r, 0.0)) * 0.45
            row.append(bm.verts.new((x, y, z)))
        vs.append(row)
    for j in range(n):
        for i in range(n):
            f = bm.faces.new((vs[j][i], vs[j][i + 1], vs[j + 1][i + 1], vs[j + 1][i]))
            f.smooth = True
    high = mesh_obj("OrnamentHigh", bm, (0, -30, 0))
    m = bpy.data.materials.new("stone_high")
    m.use_nodes = True
    next(x for x in m.node_tree.nodes if x.type == 'BSDF_PRINCIPLED').inputs["Roughness"].default_value = 0.3
    high.data.materials.append(m)
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    f = bm.faces.new([bm.verts.new(p) for p in ((-.5, -.5, 0), (.5, -.5, 0), (.5, .5, 0), (-.5, .5, 0))])
    for l in f.loops:
        l[uv].uv = (l.vert.co.x + 0.5, l.vert.co.y + 0.5)
    low = mesh_obj("OrnamentLow", bm, (0, -30, 0))
    bpy.context.view_layer.update()
    return low, high


def load_png(path):
    img = bpy.data.images.load(path, check_existing=False)
    img.colorspace_settings.name = 'Non-Color'
    w, h = img.size
    px = np.empty(w * h * 4, np.float32)
    img.pixels.foreach_get(px)
    bpy.data.images.remove(img)
    return np.round(px.reshape(h, w, 4)[::-1, :, :3] * 255).astype(np.int32)


def shade_high(high, light, size=128):
    """The high mesh seen from above, smooth-shaded."""
    me = high.data
    me.calc_loop_triangles()
    co = np.array([v.co[:] for v in me.vertices])
    vn = np.array([v.normal[:] for v in me.vertices])
    tris = np.array([t.vertices[:] for t in me.loop_triangles])
    pos, nrm = co[tris], vn[tris]
    # From straight above: x right, +y up in the picture.
    image = np.zeros((size, size))
    zbuf = np.full((size, size), -np.inf)
    for i in range(len(pos)):
        x = (pos[i, :, 0] + 0.5) * size
        y = (0.5 - pos[i, :, 1]) * size
        x0, x1 = int(max(x.min() - 1, 0)), int(min(x.max() + 2, size))
        y0, y1 = int(max(y.min() - 1, 0)), int(min(y.max() + 2, size))
        det = (x[1] - x[0]) * (y[2] - y[0]) - (x[2] - x[0]) * (y[1] - y[0])
        if x1 <= x0 or y1 <= y0 or abs(det) < 1e-9:
            continue
        px = np.arange(x0, x1)[None, :] + 0.5
        py = np.arange(y0, y1)[:, None] + 0.5
        b1 = ((px - x[0]) * (y[2] - y[0]) - (x[2] - x[0]) * (py - y[0])) / det
        b2 = ((x[1] - x[0]) * (py - y[0]) - (px - x[0]) * (y[1] - y[0])) / det
        b0 = 1 - b1 - b2
        inside = (b0 >= -1e-7) & (b1 >= -1e-7) & (b2 >= -1e-7)
        z = b0 * pos[i, 0, 2] + b1 * pos[i, 1, 2] + b2 * pos[i, 2, 2]
        near = inside & (z > zbuf[y0:y1, x0:x1])
        zbuf[y0:y1, x0:x1][near] = z[near]
        bary = np.stack([b0, b1, b2], -1)[near]
        image[y0:y1, x0:x1][near] = lit(bary @ nrm[i], light)
    return image


def shade_low(n_map, light):
    """The flat quad with its normal map, seen from above: T = +X, B = +Y (green up)."""
    m = n_map.astype(float) / 255.0 * 2.0 - 1.0
    m /= np.linalg.norm(m, axis=2, keepdims=True)
    return lit(m, light)


smoke_main(main)
