# `ground_tools.py` on the old street's own ground (issue #375, ADR 0131): its exported glTF
# (painted, with UVs and split at its seams), `house-c` built from the exported parts, and the
# street's middle as an engine path. Nothing of the street is written: the results go to
# <out_dir>.
#
#   blender --background --factory-startup --python tools/blender/old_street_ground_trial.py -- <out_dir> [--no-render]
#
# Prints one JSON line `TRINO_GROUND_TRIAL {...}`.
import json
import math
import os
import sys
import time

import bpy
from mathutils import Matrix, Vector

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
MODELS = os.path.join(REPO, "assets/shared/models/old_street")
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True

import old_street_layout as plan   # noqa: E402
from old_street_mesh import Place  # noqa: E402

HOUSE = "house-c"      # turned 30 degrees to the street
ARGS = sys.argv[sys.argv.index("--") + 1:]
OUT = os.path.abspath(ARGS[0])


def tools():
    ns = {"REPO": REPO}
    exec(open(os.path.join(HERE, "ground_tools.py"), encoding="utf-8").read(), ns)
    return ns


def imported(name):
    """The objects of one of the street's models, as its script wrote them."""
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=os.path.join(MODELS, name + ".glb"))
    new = [o for o in bpy.data.objects if o not in before]
    bpy.context.view_layer.update()
    return new


def house(name):
    """The house from its parts, where the street's plan stands it."""
    h = next(h for h in plan.HOUSES if h["name"] == name)
    px, py, pz, deg = plan.PLACED[name]
    root = bpy.data.objects.new(name, None)
    bpy.context.scene.collection.objects.link(root)
    # The models are turned half way round (`old_street.py`): so are their places.
    root.location = (-px, -py, pz)
    bpy.context.view_layer.update()
    kept = {}
    for part, x, y, z, turn in plan.parts_of(h):
        if part not in kept:
            new = imported("street_" + part)
            kept[part] = [(o.data, o.matrix_world.copy()) for o in new if o.type == 'MESH']
            for o in new:
                bpy.data.objects.remove(o)
        at = Place(px, py, pz, deg)((x, y, z))
        place = Matrix.Translation((-at[0], -at[1], at[2])) @ Matrix.Rotation(math.radians(deg + turn), 4, 'Z')
        for mesh, local in kept[part]:
            o = bpy.data.objects.new(f"{name}_{part}", mesh)
            bpy.context.scene.collection.objects.link(o)
            o.parent = root
            o.matrix_world = place @ local
    bpy.context.view_layer.update()
    return root, pz


def lane():
    """The street's middle as a scene's path (Trino's x, height, z)."""
    points = []
    for s in range(-14, 44, 3):
        x, y = plan.at(s)
        points.append("(%.3f, %.3f, %.3f)" % (x, plan.rise(s), y))
    path = os.path.join(OUT, "lane.scene.ron")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write('(version: 17, name: "lane", entities: [(name: "lane", props: Some((kind: "lane", fields: [\n'
                f'    (key: "path", value: Vec3s([{", ".join(points)}])),\n])))])\n')
    return path


def state(o):
    """Everything of a mesh a ground helper must leave alone."""
    me = o.data
    uvs, colors = [], []
    for layer in me.uv_layers:
        flat = [0.0] * (len(me.loops) * 2)
        layer.data.foreach_get("uv", flat)
        uvs.append(flat)
    for a in me.color_attributes:
        flat = [0.0] * (len(a.data) * 4)
        a.data.foreach_get("color", flat)
        colors.append((a.name, flat))
    flat = [0.0] * (len(me.vertices) * 3)
    me.vertices.foreach_get("co", flat)
    return {"uv": uvs, "colors": dict(colors), "xy": [v for i, v in enumerate(flat) if i % 3 != 2],
            "faces": len(me.polygons)}


def floor_gap(ns, g, outline, height):
    """The farthest the ground under the house is from `height`, by Blender's own rays."""
    inv = g.matrix_world.inverted()
    xs, ys = [p[0] for p in outline], [p[1] for p in outline]
    worst, count = 0.0, 0
    x = min(xs)
    while x <= max(xs):
        y = min(ys)
        while y <= max(ys):
            if ns["_ground_inside"](x, y, [tuple(p) for p in outline]):
                start, end = inv @ Vector((x, y, height + 30.0)), inv @ Vector((x, y, height - 30.0))
                hit, place, _, _ = g.ray_cast(start, (end - start).normalized())
                if hit:
                    worst, count = max(worst, abs((g.matrix_world @ place).z - height)), count + 1
            y += 0.1
        x += 0.1
    return round(worst, 4), count


def pictures(ns_qa, out, target, prefix):
    ground = bpy.data.objects["street_ground"]
    ns_qa["vertex_color_mode"](True)
    for name, az, el, scale in (("top", 0, 89.9, 22), ("side", 55, 24, 18)):
        ns_qa["shot"](os.path.join(out, f"{prefix}_{name}.png"), az, el, target, scale, res=720)
    colors = ground.data.color_attributes
    was = colors.active_color.name
    colors.active_color = colors[len(colors) - 1]
    ns_qa["shot"](os.path.join(out, f"{prefix}_weights.png"), 0, 89.9, target, 22, res=720)
    colors.active_color = colors[was]


def main():
    os.makedirs(OUT, exist_ok=True)
    for group in (bpy.data.objects, bpy.data.meshes):
        for item in list(group):
            group.remove(item)
    ns = tools()
    out = {"blender": bpy.app.version_string}
    g = next(o for o in imported("street_ground") if o.type == 'MESH')
    g.name = "street_ground"
    me = g.data
    out["ground"] = {"vertices": len(me.vertices), "faces": len(me.polygons),
                     "colors": [a.name for a in me.color_attributes], "uvs": [u.name for u in me.uv_layers]}
    root, floor = house(HOUSE)
    before = state(g)

    t = time.perf_counter()
    pad = ns["conform"](g, root, offset=-0.05)
    out["conform_s"] = round(time.perf_counter() - t, 3)
    out["conform"] = pad
    after = state(g)
    out["conform_kept"] = {k: before[k] == after[k] for k in before}
    out["floor_gap_rays"] = floor_gap(ns, g, pad["outline"], pad["height"])
    out["again"] = ns["conform"](g, root, offset=-0.05, dry_run=True)["changed"]
    target = (sum(p[0] for p in pad["outline"]) / len(pad["outline"]),
              sum(p[1] for p in pad["outline"]) / len(pad["outline"]), floor)

    t = time.perf_counter()
    line = ns["scene_path"](lane(), "lane", True, smooth=True)   # the ground's mirror_x
    out["scene_path_s"] = round(time.perf_counter() - t, 3)
    out["path"] = {"length": line["length"], "places": len(line["line"])}
    # The weights the street's script wrote come back from the glTF as `Color.001`.
    layers = [a.name for a in g.data.color_attributes][-1]
    street = dict(width=4.6, heights="path", repeat=2.0, across=6, material="cobbles", layer=layers)
    wide = ns["road"](g, line["line"], dry_run=True, **street)
    out["road_defaults"] = {k: wide[k] for k in ("max_cut", "max_raise", "walls_changed", "moved")}
    # The retaining wall stands 3.2 m from the middle: level to the cobbles' edge and ease over 0.5 m.
    street.update(margin=0.0, falloff=0.5)
    before = state(g)
    t = time.perf_counter()
    r = ns["road"](g, line["line"], **street)
    out["road_s"] = round(time.perf_counter() - t, 3)
    out["road"] = r
    after = state(g)
    kept = {k: before[k] == after[k] for k in ("uv", "xy", "faces")}
    kept["colors"] = before["colors"]["Color"] == after["colors"]["Color"]
    kept["painted_weights_never_lowered"] = all(b >= a - 1e-6 for a, b in zip(before["colors"][layers], after["colors"][layers]))
    out["road_kept"] = kept
    out["layers"] = layers
    out["floor_gap_after_road"] = floor_gap(ns, g, pad["outline"], pad["height"])
    again = ns["road"](g, line["line"], dry_run=True, **street)
    out["road_again"] = {"changed": again["changed"], "weighted": again["weighted"]}
    out["digest"] = [ns["_ground_digest"](g)[:16], ns["_ground_digest"](bpy.data.objects["road"])[:16]]

    if "--no-render" not in ARGS:
        qa = {"SCRATCH": OUT}
        exec(open(os.path.join(HERE, "qa_render.py"), encoding="utf-8").read(), qa)
        pictures(qa, OUT, target, "after")
        ns["restore"](g)
        bpy.data.objects.remove(bpy.data.objects["road"])
        pictures(qa, OUT, target, "before")
    print("TRINO_GROUND_TRIAL " + json.dumps(out))


main()
