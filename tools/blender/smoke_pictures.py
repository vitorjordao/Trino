# Smoke test of the numbers and the view modes of qa_render.py.
#
#   blender --background --factory-startup --python tools/blender/smoke_pictures.py -- <out_dir> [--no-render]
#   (`cargo xtask blender smoke` runs it with the others)
#
# Gates: every mode puts the scene back as it was; the bar, the normals, the silhouette and
# the close-up measure in pixels what they say. Look at `measure_modes_sheet.png` too.
import os

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())


def main(out_dir, render, report):
    if not render:
        return
    ns = load_tools(out_dir, "qa_render.py", "color_tools.py")
    bm, _ = limb([-0.40, -0.25, -0.12, -0.04, 0.0, 0.04, 0.12, 0.25, 0.40], bend_deg=50, segs=16)
    o = mesh_obj("DemoLimb", bm)
    names = ("upper_arm", "elbow_l", "forearm")
    ids = [1 if c.z < -0.07 else (3 if c.y < -0.07 else 2) for c in (p.center for p in o.data.polygons)]
    o.data.attributes.new("region", 'INT', 'FACE').data.foreach_set("value", ids)
    o["trino_regions"] = json.dumps(["none", *names])
    for m in ("skin", "cloth"):
        o.data.materials.append(bpy.data.materials.new(m))
    o.data.polygons[3].material_index = 1
    P = ns["Painter"]("DemoLimb")
    P.fill((180, 140, 100))
    P.commit()

    # Every mode puts back what it changed: materials per face, colors, engine, world.
    before = scene_hash()
    dirty = []
    for mode in ("wire", "regions", "depth", "normals", "silhouette"):
        ns["view_mode"](mode, "DemoLimb")
        ns["view_mode"](None)
        if scene_hash() != before:
            dirty.append(mode)
    report.gate("view_modes_put_everything_back", not dirty, {"left_changed": dirty})

    res, wide, target = 360, 0.9, (0.0, -0.12, 0.0)

    def shot(name, az=35, el=15, at=target, ortho=wide, **kw):
        return ns["shot"](os.path.join(out_dir, f"measure_{name}.png"), az, el, at, ortho, res=res, **kw)

    ns["vertex_color_mode"](True)
    plain, solid = shot("plain"), shot("annotated", annotate=True)
    white = (solid[res - 24:, :res // 2] > 0.99).all(axis=2)
    bar = max(int(row.sum()) for row in white)
    middle = slice(res // 4, 3 * res // 4)
    tiles, seen = [], {}
    for mode in ("wire", "regions", "depth", "normals", "silhouette"):
        ns["view_mode"](mode, "DemoLimb")
        tiles.append(shot(mode, annotate=True))
        seen[mode] = tiles[-1][middle, middle]
    ns["view_mode"]("silhouette", "DemoLimb")
    img = bpy.data.images.load(ns["closeup"]("DemoLimb", az=90, el=0, pad=1.4, res=res, annotate=False))
    ink = np.argwhere(np.array(img.pixels[:]).reshape(res, res, 4)[:, :, 0] < 0.5)
    bpy.data.images.remove(img)
    ns["view_mode"]("regions", "DemoLimb")
    ns["closeup"]("elbow_l", out="measure_closeup_elbow.png", az=60, el=15, res=res)
    ns["view_mode"](None)
    # A normal is a number in the picture: 0.5 + 0.5 n, here a wall that faces -Y.
    wall = add_box("Wall", (1, 1, 1), (9, 0, 0))
    ns["view_mode"]("normals", "Wall")
    n = shot("wall", 0, 0, (9, 0, 0), 0.5)[res // 2, res // 2]
    ns["view_mode"](None)
    bpy.data.objects.remove(wall, do_unlink=True)
    ns["sheet"](os.path.join(out_dir, "measure_modes_sheet.png"), tiles + [solid], 3,
                labels=["WIRE", "REGIONS", "DEPTH", "NORMALS", "SILHOUETTE", "COLORS"], title="DEMO LIMB")
    hues = {int(np.argmax(c)) for c in seen["regions"].reshape(-1, 3)[::7] if np.ptp(c) > 0.2}
    report.checks("pictures_carry_their_numbers", {
        "10 cm bar (pixels)": (bar, res * 0.1 / wide, 1.0),
        "annotate leaves the middle": (float(np.abs(solid - plain)[middle, middle].max()), 0, 0.01),
        "wall normal": ([float(x) for x in n], (0.5, 0, 0.5), 0.02),
        "silhouette": ([float(seen["silhouette"].min()), float(seen["silhouette"].max())], (0, 1), 0.02),
        "depth has a range": (float(np.ptp(seen["depth"])) > 0.5, True, None),
        "wire has lines": (float(np.ptp(seen["wire"])) > 0.4, True, None),
        "regions differ in color": (sorted(hues), [0, 1, 2], None),
        "closeup fills 1 / 1.4": (float(np.ptp(ink, axis=0).max()) / res, 1 / 1.4, 0.01),
        "closeup is centered": ([float(x) / res for x in (ink.max(axis=0) + ink.min(axis=0)) / 2], (0.5, 0.5), 0.01),
    })


smoke_main(main)
