# The old street, built from nothing (issue #361): the kit's parts, the ground, the light
# copies for the consoles, each a `.glb` under `assets/shared/models/old_street/`.
#
#   cargo xtask blender old-street                    # every model
#   cargo xtask blender old-street --only wall_a,street_ground
#   cargo xtask blender old-street --layout           # the prefabs and the scene again, too
#   cargo xtask blender old-street --paint            # the leaves and the light houses' walls, too
#
# `old_street_kit.py` has one function per part, `old_street_layout.py` the street's plan and
# the houses as tables, `old_street_scene.py` writes the text files. Two runs write the same bytes.
import json
import math
import os
import runpy
import sys
import time

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True

import old_street_kit as kit       # noqa: E402
import old_street_layout as plan   # noqa: E402
import old_street_scene as text    # noqa: E402
from old_street_mesh import MATERIALS, PLAIN, spread   # noqa: E402

OUT = os.path.join(REPO, "assets/shared/models/old_street")
SHARP = math.radians(38)
TRIM = runpy.run_path(os.path.join(HERE, "trim_tools.py"))
LAYOUT = TRIM["load_layout"](os.path.join(REPO, "assets", "trims", "doorway.trim.ron"))
# The wide framed stone on the layout's `beam` strip, metres along the sheet, inside its margin.
BLOCK = (0.10, 1.15)


def linear(v):
    """A display value as light: what COLOR_0 holds."""
    return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4


def build(m):
    """A `Mesh` as a Blender object with its sockets under it."""
    places, verts, faces, kept = {}, [], [], []
    for f in m.painted():
        ids, corners = [], []
        for i, p in enumerate(f[0]):
            # Turned half way round: the exporter's Y-up and the manifest's `mirror_x`
            # then give (x, z, y), the plan seen from above.
            key = (round(-p[0], 4) + 0.0, round(-p[1], 4) + 0.0, round(p[2], 4) + 0.0)
            at = places.setdefault(key, len(verts))
            if at == len(verts):
                verts.append(key)
            if at not in ids:
                ids.append(at)
                corners.append(i)
        if len(ids) >= 3:
            faces.append(ids)
            kept.append((f, corners))
    mesh = bpy.data.meshes.new(m.name)
    mesh.from_pydata(verts, [], faces)
    used = sorted({MATERIALS.index("plain" if f[1] in PLAIN else f[1]) for f, _ in kept})
    for k in used:
        name = MATERIALS[k]
        mesh.materials.append(bpy.data.materials.get(name) or bpy.data.materials.new(name))
    slot = {MATERIALS[k]: i for i, k in enumerate(used)}
    uv = mesh.uv_layers.new(name="UVMap")
    color = mesh.color_attributes.new("Color", 'FLOAT_COLOR', 'CORNER')
    layered = all(len(c) > 4 for f, _ in kept for c in f[3])
    weights = mesh.color_attributes.new("Layers", 'FLOAT_COLOR', 'CORNER') if layered else None
    uvs, cols, more = [], [], []
    for poly, (f, corners) in zip(mesh.polygons, kept):
        poly.material_index = slot["plain" if f[1] in PLAIN else f[1]]
        poly.use_smooth = f[4]
        for i in corners:
            uvs += [f[2][i][0], f[2][i][1]]
            c = f[3][i]
            cols += [linear(c[0]), linear(c[1]), linear(c[2]), 1.0]
            if layered:
                more += [c[3], c[4], c[5], 1.0]
    uv.data.foreach_set("uv", uvs)
    color.data.foreach_set("color", cols)
    if layered:
        weights.data.foreach_set("color", more)
    mesh.color_attributes.active_color = color
    mesh.color_attributes.render_color_index = 0
    mesh.set_sharp_from_angle(angle=SHARP)
    mesh.update()
    if m.leaves:
        ball, normals = (-m.leaves[0], -m.leaves[1], m.leaves[2]), []
        for poly, (f, _) in zip(mesh.polygons, kept):
            for i in poly.loop_indices:
                if f[1] != "leaf":
                    normals.append(tuple(mesh.corner_normals[i].vector))
                    continue
                v = mesh.vertices[mesh.loops[i].vertex_index].co
                d = [v[k] - ball[k] for k in range(3)]
                far = math.sqrt(sum(k * k for k in d)) or 1.0
                normals.append(tuple(k / far for k in d))
        mesh.normals_split_custom_set(normals)
    obj = bpy.data.objects.new(m.name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    for name, p, deg in m.sockets:
        e = bpy.data.objects.new(name, None)
        bpy.context.scene.collection.objects.link(e)
        e.parent = obj
        e.location = (-p[0], -p[1], p[2])
        # What a marker faces is its -y here (the file's and the engine's +z): away from its
        # part, level at `deg` degrees from +x of the plan, or straight up or down.
        if deg in ("up", "down"):
            e.rotation_euler = (math.radians(-90.0 if deg == "up" else 90.0), 0.0, 0.0)
        else:
            e.rotation_euler = (0.0, 0.0, math.radians(deg - 90.0))
    return obj, layered


def trim_dressed(obj):
    """Every dressed stone on the doorway's trim sheet (issues #369, #361): its chamfers on the
    sheet's `bevel` strip, its faces on the middle of one framed stone of the `beam` strip, so a
    long face shows that stone's carved margin."""
    mesh = obj.data
    names = [m.name for m in mesh.materials]
    if "dressed" not in names:
        return
    slot = names.index("dressed")
    faces = [(p.index, tuple(p.normal), [tuple(mesh.vertices[i].co) for i in p.vertices])
             for p in mesh.polygons if p.material_index == slot]
    for index, normal, points in faces:
        main = max(range(3), key=lambda k: abs(normal[k]))
        spans = [max(p[k] for p in points) - min(p[k] for p in points) for k in range(3)]
        along = max((k for k in range(3) if k != main), key=lambda k: spans[k])
        if abs(normal[main]) < 0.85:
            strip, offset = "bevel", spread(0.0, 2.0, index, 5)
        else:
            # A short face takes any piece of that stone (its pits then don't repeat from block
            # to block); a long one takes it whole, margins and all.
            spare = BLOCK[1] - BLOCK[0] - spans[along]
            strip, offset = "beam", BLOCK[0] + spread(0.0, spare, index, 7) if spare > 0 else sum(BLOCK) / 2 - spans[along] / 2
        turn = "-" if spread(0.0, 1.0, index, 9) < 0.5 else ""   # and half of them mirrored
        TRIM["map_faces"](obj, [index], strip, along=turn + "xyz"[along], offset=offset, layout=LAYOUT)


def clear():
    for group in (bpy.data.objects, bpy.data.meshes, bpy.data.materials):
        for item in list(group):
            group.remove(item)


def export(m, path):
    clear()
    obj, layered = build(m)
    trim_dressed(obj)
    for o in bpy.context.scene.objects:
        o.select_set(True)
    bpy.context.view_layer.objects.active = obj
    bpy.ops.export_scene.gltf(
        filepath=path, export_format='GLB', use_selection=True, export_yup=True, export_apply=False,
        export_normals=True, export_texcoords=True, export_materials='EXPORT', export_image_format='NONE',
        export_vertex_color='ACTIVE', export_all_vertex_colors=layered, export_active_vertex_color_when_no_material=True,
        export_animations=False, export_skins=False, export_morph=False, export_cameras=False, export_lights=False)
    return sum(len(p.vertices) - 2 for p in obj.data.polygons), [s.name for s in obj.data.materials]


def main():
    args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    only = set()
    if "--only" in args:
        only = set(args[args.index("--only") + 1].split(",")) - {"none"}
    makers = {**kit.PARTS, **plan.worlds()}
    unknown = only - set(makers)
    if unknown:
        raise SystemExit(f"no part named {', '.join(sorted(unknown))}; there are {', '.join(makers)}")
    os.makedirs(OUT, exist_ok=True)
    start, report = time.time(), {}
    for name, make in makers.items():
        if "--only" in args and name not in only:
            continue
        m = make()
        file = name if name.startswith("street_") else "street_" + name
        tris, mats = export(m, os.path.join(OUT, file + ".glb"))
        report[file] = {"tris": tris, "materials": mats, "sockets": len(m.sockets)}
    wrote = text.write(REPO) if "--layout" in args else []
    if "--paint" in args:
        import old_street_paint
        old_street_paint.paint(REPO)
    print("OLD_STREET " + json.dumps({"models": len(report), "tris": sum(r["tris"] for r in report.values()), "texts": len(wrote), "seconds": round(time.time() - start, 1)}))
    if "--list" in args:
        print("OLD_STREET_LIST " + json.dumps(report))


main()
