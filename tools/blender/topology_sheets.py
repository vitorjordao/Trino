# Draws docs/art/topology/*.png: each part of body_tools' body, its regions in
# a color over the wireframe. The pictures the `character-art` skill reads.
#
#   blender -b --factory-startup -P tools/blender/topology_sheets.py -- <repo> [part ..]
import bpy, colorsys, math, os, struct, sys, zlib
from mathutils import Matrix, Vector
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
ROOT, ONLY = args[0], args[1:]
OUT = os.path.join(ROOT, "docs/art/topology")
W, H = 560, 560

# part: (regions kept by their stem, build tier, views as (target, yaw, pitch, scale))
SHEETS = {
    "eye": (("socket", "lid", "eyeball", "face", "scalp", "jaw"), [((.041, -.09, 1.615), 0, 0, .085), ((.041, -.09, 1.615), 50, 8, .085)]),
    "mouth": (("lips", "mouth_ring", "face", "jaw", "scalp"), [((0, -.1, 1.548), 0, 0, .10), ((0, -.1, 1.548), 45, 12, .10)]),
    "ear": (("ear", "scalp", "face", "jaw"), [((.09, .01, 1.6), 90, 0, .11), ((.09, .01, 1.6), 25, 5, .11)]),
    "hand": (("palm", "web", "thumb", "index", "middle", "ring", "little", "wrist"), [((.607, 0, .947), 45, 40, .23), ((.607, 0, .947), -135, -40, .23)]),
    "shoulder": (("shoulder", "upper_arm", "chest", "neck"), [((.17, 0, 1.36), 0, 0, .36), ((.17, 0, 1.33), 40, -30, .36)]),
    "elbow": (("elbow", "forearm", "upper_arm"), [((.366, .01, 1.188), 0, 0, .28), ((.366, .01, 1.188), 180, 0, .28)]),
    "knee": (("knee", "thigh", "shin"), [((.1, 0, .5), 0, 0, .36), ((.1, 0, .5), 90, 0, .36)]),
    "hip": (("pelvis", "thigh", "crotch", "waist"), [((.0, 0, .87), 0, 0, .46), ((.0, 0, .84), 150, -20, .46)]),
    "foot": (("ankle", "heel", "foot", "ball", "toes", "shin"), [((.11, -.04, .06), 90, 5, .30), ((.11, -.04, .06), 25, -60, .30)]),
}


def stem(name):
    s, _, tail = name.rpartition("_")
    return s if s and tail in ("l", "r") else name


def write_png(path, rgb):
    """32 steps a channel and zlib's best: a fifth of what Blender writes."""
    px = (np.round(np.clip(rgb, 0, 1) * 31) * (255 / 31)).astype(np.uint8)
    raw = b"".join(b"\x00" + row.tobytes() for row in px)

    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", px.shape[1], px.shape[0], 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    ns = {}
    exec(open(os.path.join(ROOT, "tools/blender/body_tools.py"), encoding="utf-8").read(), ns)
    sc = bpy.context.scene
    sc.render.engine = "BLENDER_WORKBENCH"
    sh = sc.display.shading
    sh.light, sh.color_type, sh.show_cavity = "STUDIO", "OBJECT", False
    sc.display.render_aa = "8"
    sc.render.resolution_x, sc.render.resolution_y = W, H
    sc.render.film_transparent = False
    sc.view_settings.view_transform = "Standard"
    sc.world = bpy.data.worlds.new("w")
    sc.world.color = (.93, .93, .92)
    cam = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
    sc.collection.objects.link(cam)
    sc.camera = cam
    cam.data.type, cam.data.clip_start = "ORTHO", .001
    q, _ = ns["body_quads"](ns["proportions"]("adult"))
    os.makedirs(OUT, exist_ok=True)
    for part, (keep, views) in SHEETS.items():
        if ONLY and part not in ONLY:
            continue
        for o in [o for o in bpy.data.objects if o.type != "CAMERA"]:
            bpy.data.objects.remove(o)
        colors = {}
        for k, name in enumerate(keep):
            plain = name in ("face", "scalp", "jaw", "chest", "waist", "neck") and part not in ("hip",)
            colors[name] = (.80, .79, .77, 1) if plain else (*colorsys.hsv_to_rgb((k * .381966 + .03) % 1, .48, .92), 1)
            faces = [f for f, r in zip(q.f, q.r) if stem(q.names[r]) == name]
            for style in ("fill", "wire"):
                me = bpy.data.meshes.new(name)
                me.from_pydata(q.v, [], faces)
                o = bpy.data.objects.new(f"{name}_{style}", me)
                sc.collection.objects.link(o)
                o.color = colors[name] if style == "fill" else (.05, .05, .07, 1)
                if style == "wire":
                    m = o.modifiers.new("w", "WIREFRAME")
                    m.thickness, m.use_even_offset = views[0][3] * .0055, False
        rows = []
        for i, (target, yaw, pitch, scale) in enumerate(views):
            y, p = math.radians(yaw), math.radians(pitch)
            d = Vector((math.sin(y) * math.cos(p), -math.cos(y) * math.cos(p), math.sin(p)))
            cam.data.ortho_scale = scale
            cam.location = Vector(target) + d
            cam.rotation_euler = (-d).to_track_quat("-Z", "Y").to_euler()
            bpy.context.view_layer.update()
            labels = []
            if i == 0:
                at = cam.matrix_world
                shown = [n for n in keep if colors[n][:3] != (.80, .79, .77)]
                w, h = scale * .23, scale * (.052 * len(shown) + .03)
                back = bpy.data.meshes.new("back")
                back.from_pydata([(0, 0, 0), (w, 0, 0), (w, h, 0), (0, h, 0)], [], [(0, 1, 2, 3)])
                panel = bpy.data.objects.new("back", back)
                panel.matrix_world, panel.color = at @ Matrix.Translation((-scale * .495, scale * .495 - h, -.36)), (1, 1, 1, 1)
                sc.collection.objects.link(panel)
                labels.append(panel)
                for k, name in enumerate(shown):
                    s = scale * .040
                    pos = at @ Matrix.Translation((-scale * .48, scale * (.44 - .052 * k), -.35))
                    sq = bpy.data.meshes.new("sq")
                    sq.from_pydata([(0, 0, 0), (s * .8, 0, 0), (s * .8, s * .8, 0), (0, s * .8, 0)], [], [(0, 1, 2, 3)])
                    a = bpy.data.objects.new("sq", sq)
                    a.matrix_world, a.color = pos, colors[name]
                    c = bpy.data.curves.new("t", "FONT")
                    c.body, c.size = name.replace("_", " "), s
                    b = bpy.data.objects.new("t", c)
                    b.matrix_world, b.color = pos @ Matrix.Translation((s * 1.1, s * .1, 0)), (.05, .05, .07, 1)
                    for o in (a, b):
                        sc.collection.objects.link(o)
                        labels.append(o)
            tmp = os.path.join(bpy.app.tempdir or "/tmp", f"{part}_{i}.png")
            sc.render.filepath = tmp
            bpy.ops.render.render(write_still=True)
            im = bpy.data.images.load(tmp)
            rows.append(np.array(im.pixels[:], np.float32).reshape(H, W, 4))
            bpy.data.images.remove(im)
            for o in labels:
                bpy.data.objects.remove(o)
        both = np.concatenate(rows, axis=1)
        path = os.path.join(OUT, f"{part}.png")
        write_png(path, both[::-1, :, :3])
        print("wrote", path)


main()
