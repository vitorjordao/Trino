# The review's Blender pictures of any exported model (`environment-art`, stages 2 and 6).
#   blender -b --factory-startup --python-exit-code 1 -P review.py -- <engine repo> <model.glb> <out dir>
#       [--turn <deg>] [--floor <z>]
#       [--front front.png] [--side side.png] --px-per-m <n> [--at-front u,v] [--at-side u,v]
#
# Writes silhouette.png (the black shape from eye height, from the floor up), orient.png (blue is
# a front face, red a back one: red seen from outside is a hole) and, with a drawing, overlay.png:
# the model half over each drawing at the drawing's scale. It also prints the model's size.
#
# Blender's axes as the file imports: Z up, `front` is seen from -Y, `side` from +X. A model whose
# front looks at +Y needs `--turn 180` (the old street's exporter). `--at-front` and `--at-side` say
# which pixel of a drawing is the model's origin (x 0, the floor): column and row from the top left.
# Without them the drawing's lowest line is the floor and the model's middle is the drawing's.
import math
import os
import sys

import bmesh
import bpy
import mathutils
import numpy as np

USAGE = ("review.py -- <engine repo> <model.glb> <out dir> [--turn deg] [--floor z] "
         "[--front f.png] [--side s.png] [--px-per-m n] [--at-front u,v] [--at-side u,v]")


def arguments():
    args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    options = {"--turn": "0", "--floor": "0", "--front": None, "--side": None,
               "--px-per-m": None, "--at-front": None, "--at-side": None}
    plain = []
    while args:
        a = args.pop(0)
        if a in options and args:
            options[a] = args.pop(0)
        elif a.startswith("--"):
            raise SystemExit(f"review.py: `{a}` is no option, or has no value\n{USAGE}")
        else:
            plain.append(a)
    if len(plain) != 3:
        raise SystemExit(USAGE)
    if (options["--front"] or options["--side"]) and not options["--px-per-m"]:
        raise SystemExit("review.py: a drawing needs --px-per-m")
    for path in (plain[1], options["--front"], options["--side"]):
        if path and not os.path.isfile(path):
            raise SystemExit(f"review.py: no file {path}")
    return [os.path.abspath(p) for p in plain], options


def load(glb, turn):
    """The file's meshes as one object, `model`, turned `turn` degrees about Z."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=glb)
    scene = bpy.context.scene
    meshes = [o for o in scene.objects if o.type == 'MESH']
    if not meshes:
        raise SystemExit(f"review.py: no mesh in {glb}")
    bpy.context.view_layer.update()
    spin = mathutils.Matrix.Rotation(math.radians(turn), 4, 'Z')
    placed = [(o, spin @ o.matrix_world) for o in meshes]
    for o, m in placed:
        o.data = o.data.copy()
        o.parent = None
        o.matrix_world = mathutils.Matrix.Identity(4)
        o.data.transform(m)
        if m.determinant() < 0:
            o.data.flip_normals()
    for o in list(scene.objects):
        if o.type != 'MESH':
            bpy.data.objects.remove(o)
    bpy.ops.object.select_all(action='DESELECT')
    for o in meshes:
        o.select_set(True)
    bpy.context.view_layer.objects.active = meshes[0]
    if len(meshes) > 1:
        bpy.ops.object.join()
    obj = bpy.context.view_layer.objects.active
    obj.name = "model"
    return obj


def bounds(obj):
    at = np.array([v.co[:] for v in obj.data.vertices])
    return at.min(axis=0), at.max(axis=0)


def framed(lo, hi):
    """A turntable's target and width for a box."""
    wide, deep, high = hi - lo
    return tuple(float(c) for c in (lo + hi) / 2), 1.15 * max(math.hypot(wide, deep), high, 0.2)


def over(path, view, ppm, at, lo, hi, out):
    """The drawing with the model half over it, as an array (rows from the bottom)."""
    drawing = bpy.data.images.load(path)
    w, h = drawing.size
    base = np.array(drawing.pixels[:], dtype=np.float32).reshape(h, w, 4)
    axis = 0 if view == "front" else 1
    middle = float(lo[axis] + hi[axis]) / 2
    if at:
        u, v = (float(x) for x in at.split(","))
    else:
        paper = base[h - 1, 0]
        ink = base[..., 3] > 0.5
        if paper[3] > 0.5:
            ink &= (np.abs(base[..., :3] - paper[:3]) > 0.08).any(axis=2)
        if not ink.any():
            raise SystemExit(f"review.py: {path} is all paper")
        u, v = w / 2 - middle * ppm, h - int(np.argmax(ink.any(axis=1)))
    # The camera's middle, in metres from the model's origin.
    along, up = (w / 2 - u) / ppm, (v - h / 2) / ppm
    scene = bpy.context.scene
    cam = bpy.data.cameras.new(view)
    cam.type, cam.ortho_scale, cam.clip_end = 'ORTHO', max(w, h) / ppm, 1000.0
    co = bpy.data.objects.new(view, cam)
    scene.collection.objects.link(co)
    if view == "front":
        co.location, co.rotation_euler = (along, -200.0, up), (math.pi / 2, 0.0, 0.0)
    else:
        co.location, co.rotation_euler = (200.0, along, up), (math.pi / 2, 0.0, math.pi / 2)
    scene.camera = co
    scene.render.engine = 'BLENDER_WORKBENCH'
    scene.display.shading.color_type = 'VERTEX'
    scene.display.shading.light = 'STUDIO'
    scene.view_settings.view_transform = 'Standard'
    scene.render.film_transparent = True
    scene.render.resolution_x, scene.render.resolution_y = w, h
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = 'PNG'
    scene.render.image_settings.color_mode = 'RGBA'
    scene.render.filepath = os.path.join(out, "_over.png")
    bpy.ops.render.render(write_still=True)
    shot = bpy.data.images.load(scene.render.filepath)
    model = np.array(shot.pixels[:], dtype=np.float32).reshape(h, w, 4)
    # (Paper that is transparent is white paper.)
    sheet = base[..., :3] * base[..., 3:] + (1.0 - base[..., 3:])
    mix = base.copy()
    on = model[..., 3:] > 0.5
    mix[..., :3] = np.where(on, sheet * 0.5 + model[..., :3] * 0.5, sheet)
    mix[..., 3] = 1.0
    bpy.data.images.remove(shot)
    os.remove(scene.render.filepath)
    bpy.data.objects.remove(co)
    scene.render.film_transparent = False    # the turntables have their own grounds
    print(f"REVIEW {view}: {w}x{h} px at {ppm:g} px/m, the model's origin at {u:g},{v:g}")
    return mix


def save(path, sheets):
    """The pictures side by side, their bottoms level."""
    high = max(s.shape[0] for s in sheets)
    padded = [np.pad(s, ((0, high - s.shape[0]), (0, 0), (0, 0)), constant_values=1.0) for s in sheets]
    both = np.concatenate(padded, axis=1)
    image = bpy.data.images.new("overlay", both.shape[1], both.shape[0], alpha=True)
    image.pixels[:] = both.ravel()
    image.filepath_raw, image.file_format = path, 'PNG'
    image.save()


def from_floor_up(obj, floor):
    """A copy of the model without what is under `floor`."""
    copy = obj.copy()
    copy.data = obj.data.copy()
    copy.name = "above"
    bpy.context.scene.collection.objects.link(copy)
    bm = bmesh.new()
    bm.from_mesh(copy.data)
    bmesh.ops.bisect_plane(bm, geom=bm.verts[:] + bm.edges[:] + bm.faces[:],
                           plane_co=(0, 0, floor), plane_no=(0, 0, 1), clear_inner=True)
    bm.to_mesh(copy.data)
    bm.free()
    return copy


def main():
    (repo, glb, out), options = arguments()
    os.makedirs(out, exist_ok=True)
    obj = load(glb, float(options["--turn"]))
    lo, hi = bounds(obj)
    size = hi - lo
    print(f"REVIEW model {size[0]:.2f} wide, {size[1]:.2f} deep, {size[2]:.2f} m high: "
          f"x {lo[0]:.2f}..{hi[0]:.2f}, y {lo[1]:.2f}..{hi[1]:.2f}, z {lo[2]:.2f}..{hi[2]:.2f}")

    sheets = [over(os.path.abspath(options[f"--{view}"]), view, float(options["--px-per-m"]),
                   options[f"--at-{view}"], lo, hi, out)
              for view in ("front", "side") if options[f"--{view}"]]
    if sheets:
        save(os.path.join(out, "overlay.png"), sheets)

    ns = {"REPO": repo, "SCRATCH": out}
    with open(os.path.join(repo, "tools/blender/qa_render.py"), encoding="utf-8") as f:
        exec(f.read(), ns)
    floor = float(options["--floor"])
    above = from_floor_up(obj, floor)
    if not above.data.vertices:
        raise SystemExit(f"review.py: nothing of the model is above --floor {floor}")
    obj.hide_render = True
    bpy.context.view_layer.update()
    ns["view_mode"]("silhouette", above)
    ns["turntable"]("silhouette.png", *framed(*bounds(above)), els=(8,))
    ns["view_mode"](None)
    bpy.data.objects.remove(above)
    obj.hide_render = False
    ns["orient_mode"](True, obj.name)
    ns["turntable"]("orient.png", *framed(lo, hi), els=(10, 60, -25))
    for left in ("_qa_tile.png",):
        if os.path.exists(os.path.join(out, left)):
            os.remove(os.path.join(out, left))
    print(f"REVIEW wrote {out}: silhouette.png, orient.png" + (", overlay.png" if sheets else ""))


main()
