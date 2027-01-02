# The candle maker's house's text files (issue #364, trial 3): its prefab, its own block of
# `scenes/old-street.scene.ron`, its entries of the manifest, and the few overrides that clear
# the garden where it stands. Plain Python, run by `candle_house.py --write` or alone:
#
#   python3 tools/blender/candle_house_text.py [--blockout]
#
# Everything it writes sits between markers or in overrides it writes whole, so running it again
# on a scene another change has edited puts the house back without touching the rest.
import math
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True


SCENE = "scenes/old-street.scene.ron"
PREFAB = "prefabs/old-street/candle-house.prefab.ron"
MANIFEST = "assets/manifest.toml"
BEGIN = "# ---- the candle maker's house (trial 3, tools/blender/candle_house.py) ----"
END = "# ---- end of the candle maker's house ----"

# Where it stands: on the street's right, before house A, whose side wall is at z = 3.0. The
# front of its stone is on the line the other fronts keep, its floor a step over the street at
# its door and over the highest ground under it.
FRONT_X, FLOOR, AT_Z = 3.1, 0.50, -1.0
# In the house's own frame (x the viewer's right, z into the house, y up): world x is
# FRONT_X + z, world z is AT_Z - x.
FOOT = (3.0, 11.4, AT_Z - 4.1, AT_Z + 3.4)    # x0, x1, z0, z1 of the ground it takes from the garden


def world(lx, ly, lz):
    return (FRONT_X + lz, FLOOR + ly, AT_Z - lx)


def n(v):
    return f"{round(v, 3) + 0.0}"


def v3(v):
    return "(" + ", ".join(n(x) for x in v) + ")"


def tr(pos=(0.0, 0.0, 0.0), rot=(0.0, 0.0, 0.0), scale=1.0):
    return f"transform: (pos: {v3(pos)}, rot: {v3(rot)}, scale: {v3((scale,) * 3)})"


def ent(name, t, *fields, children=()):
    head = ", ".join([f'name: "{name}"', t, *[f for f in fields if f]])
    if not children:
        return f"({head})"
    body = "".join(f"\n    {line}," for c in children for line in [c.replace("\n", "\n    ")])
    return f"({head}, children: [{body}\n])"


PC_ONLY = "platforms: (n64: Some((disabled: true)), n3ds: Some((disabled: true)))"
CONSOLE_ONLY = "platforms: (pc: Some((disabled: true)), web: Some((disabled: true)))"
STILL = "static: true, merge: Never"
CAST = "shadow: Some((cast: Mesh))"


def model(path, lod=False, materials=None):
    extra = ", lod: Auto" if lod else ""
    if materials:
        extra += ", materials: [" + ", ".join(f'"{m}"' for m in materials) + "]"
    return f'model: Some((path: "models/{path}"{extra}))'


def far(path, at, other=None):
    """A thing of the room: past `at` metres (the street) another model, or nothing."""
    then = f'Some("{other}")' if other else "None"
    return f'model: Some((path: "models/{path}", lod: [(distance: {at}, path: {then})]))'


def box(name, x0, x1, y0, y1, z0, z1):
    return (f'(name: "{name}", collider: Some((shape: Box(size: {v3((x1 - x0, y1 - y0, z1 - z0))}), '
            f'offset: {v3(((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2))})))')


def prefab(materials, blockout):
    def swap(name, **by):
        have = materials.get(name, [])
        return [by.get(m, "") for m in have] if any(m in by for m in have) else None

    shell = model("candle_shell", lod=not blockout,
                  materials=swap("candle_shell", stone="materials/old-street/stone-deep", plaster="materials/old-street/plaster-cream"))
    kids = [ent("shell", tr(), shell, CAST, STILL, "" if blockout else PC_ONLY)]
    if not blockout:
        # The door stands open, swung in against the wall beside it: a shop at work.
        kids.append(ent("door", tr((-2.07, 0.0, 0.30), (0.0, -68.0, 0.0)), model("candle_door"), CAST, PC_ONLY))
        kids.append(ent("light", tr(), model("candle_low"), CONSOLE_ONLY, "static: true"))
        kids.append(ent("tallow-barrel", tr((2.75, -0.70, -0.42), (0.0, 35.0, 0.0), 0.86), model("street_barrel", lod=True), CAST, PC_ONLY))
        cx, cy, cz = 0.05, 1.2, 3.6
        inside = [
            ent("shop", tr(), far("candle_room", 8.5, "models/candle_room_low")),
            ent("stool", tr((0.55, 0.0, 2.25), (0.0, 25.0, 0.0)), far("street_stool", 9.0)),
            ent("barrel-1", tr((-2.25, 0.0, 6.2), (0.0, -40.0, 0.0)), model("street_barrel", lod=True), CAST),
            ent("barrel-2", tr((1.75, 0.0, 6.3), (0.0, 20.0, 0.0), 0.8), model("street_barrel", lod=True), CAST),
            ent("embers", tr((2.28, 0.13, 4.52)), 'model: Some((path: "models/street_embers", material: Some("materials/old-street/glow"), lod: [(distance: 9.0, path: None)]))'),
            '(name: "fire", transform: (pos: (1.85, 0.65, 4.2), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), '
            'light: Some((color: (255, 150, 78), intensity: 1.5, radius: 4.6)))',
            '(name: "candles", transform: (pos: (0.6, 1.55, 1.9), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), '
            'light: Some((color: (255, 204, 150), intensity: 1.0, radius: 3.4)))',
        ]
        back = (-cx, -cy, -cz)
        room = [
            ent("inside", tr(back), PC_ONLY, children=inside),
            ent("light-room", tr(back), CONSOLE_ONLY, children=[ent("room-light", tr(), model("candle_room_low"), CONSOLE_ONLY)]),
        ]
        kids.append(ent("room", tr((cx, cy, cz)),
                        'vis: Some(Cell(size: (6.3, 2.42, 7.32), groups: ["old_street_room"], environment: Some((exposure: 0.25))))',
                        children=room))
        kids.append(ent("doorway", tr((-1.55, 1.02, 0.17)), 'vis: Some(Portal(size: (1.06, 2.05, 0.45), a: "room", b: "street", open: true))'))
    if not blockout:
        # Marks with a cause: damp at the foot under the sill, a leak where the sill sheds its water.
        for name, x, y, z, size, rect in (("damp-foot", 1.35, -0.05, -0.08, (2.9, 0.75), (0.0, 0.25, 1.0, 0.438)), ("leak-sill", 1.55, 0.3, -0.08, (1.1, 0.75), (0.2, 0.0, 0.75, 0.25)),
                                          ("leak-upper", -0.38, 2.95, -0.43, (1.15, 0.7), (0.2, 0.0, 0.75, 0.25))):
            kids.append(ent(name, tr((x, y, z), (0.0, 180.0, 0.0)),
                            f'decal: Some((material: "materials/old-street/marks", size: ({size[0]}, {size[1]}, 0.35), angle: 65.0, fade: 0.08, order: 1, rect: {rect}))', PC_ONLY))
    # What a body touches: a model stops nobody.
    solid = [
        box("floor", -3.13, 3.13, -2.4, 0.0, 0.0, 7.21),
        box("left", -3.13, -2.78, 0.0, 2.4, 0.35, 6.86),
        box("right", 2.78, 3.13, 0.0, 2.4, 0.35, 6.86),
        box("back", -3.13, 3.13, 0.0, 2.4, 6.86, 7.21),
        box("front-uphill", -3.13, -2.08, 0.0, 2.4, 0.0, 0.35),
        box("front", -1.02, 3.13, 0.0, 2.4, 0.0, 0.35),
        box("lintel", -2.08, -1.02, 2.05, 2.4, 0.0, 0.35),
        box("upper", -3.28, 3.48, 2.4, 4.9, -0.35, 7.21),
        '(name: "step", transform: (pos: (-1.55, -0.17, -0.34), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), '
        'collider: Some((shape: Ramp(size: (1.45, 0.34, 0.68), dir: PosZ))))',
    ]
    kids.append(ent("solid", tr(), children=solid))
    body = "".join("\n        " + k.replace("\n", "\n        ") + "," for k in kids)
    return ("// The candle maker's house (trial 3), from two drawings: one room, its door on the street.\n"
            "// Written by tools/blender/candle_house_text.py; its frame: x to the viewer's right, z into\n"
            f"// the house, y up from the floor.\n(\n    version: 2,\n    root: (name: \"candle-house\", children: [{body}\n    ]),\n)\n")


def look(eye, target, fov):
    dx, dy, dz = (target[i] - eye[i] for i in range(3))
    yaw = math.degrees(math.atan2(dx, dz))
    pitch = -math.degrees(math.atan2(dy, math.hypot(dx, dz)))
    return tr(eye, (pitch, yaw, 0.0)), f"camera: Some((fov: {n(fov)}, near: 0.1, far: Some(500.0)))"


CAMERAS = {
    "candle-door": ((-2.0, 1.85, -0.4), (3.1, 2.35, -0.7), 62.0),
    "candle-corner": ((2.35, 1.55, AT_Z - 4.15), (3.6, 1.35, AT_Z - 2.6), 62.0),
    "candle-inside": ((3.8, 2.15, -0.05), (6.9, 1.2, -2.4), 74.0),
    "candle-plan": ((5.0, 45.0, 0.0), (5.01, 0.0, 0.0), 30.0),
}


def block(blockout):
    kids = [ent("house", tr((FRONT_X, FLOOR, AT_Z), (0.0, 90.0, 0.0)), 'prefab: Some((path: "prefabs/old-street/candle-house"))')]
    end = AT_Z - 3.13
    # The piece bends in by half the wall's thickness, to meet the house flush with its front.
    run, bend = end + 6.04, 0.28
    yaw = round(90.0 + math.degrees(math.atan2(bend, run)), 2)
    kids.append(ent("wall-end", f"transform: (pos: {v3((3.1 + bend / 2, -0.27, (-6.04 + end) / 2))}, rot: (0.0, {yaw}, 0.0), scale: {v3((round(math.hypot(run, bend) / 3.0, 4), 1.0, 1.0))})",
                    model("street_garden_wall", lod=True), CAST, STILL, PC_ONLY))
    # The grass that grows where a wall meets the street.
    for i, (x, z, turn, s) in enumerate(((2.96, -4.05, 40.0, 0.62), (2.99, -3.25, 130.0, 0.44), (3.0, 1.25, 75.0, 0.5), (2.98, 1.95, 15.0, 0.6))):
        y = round(-0.128 + (z + 3.06) * 0.0715 - 0.03, 3)
        kids.append(ent(f"tuft-{i + 1}", tr((x, y, z), (0.0, turn, 0.0), s), 'model: Some((path: "models/street_grass_card", material: Some("materials/old-street/leaf")))', PC_ONLY))
    for name, (eye, target, fov) in CAMERAS.items():
        t, cam = look(eye, target, fov)
        kids.append(ent(name, t, cam))
    text = ent("candle-maker", tr(), children=kids)
    return "        // " + BEGIN[2:] + "\n        " + text.replace("\n", "\n        ") + ",\n        // " + END[2:] + "\n"


def set_overrides(scene, instance, overrides):
    """The overrides of the scene's instance `instance` of the street's prefabs: all of them."""
    path = f'prefab: Some((path: "prefabs/old-street/{instance}"'
    at = scene.index(f'(name: "{instance}", transform:')
    start = scene.index(path, at) + len(path)
    end = scene.index("\n", start)
    rest = scene[start:end]
    # Up to the `))` that closes `prefab: Some((`.
    tail = rest[rest.index(")), platforms:"):] if ")), platforms:" in rest else rest[rest.rindex("))),"):]
    body = f", overrides: [{', '.join(overrides)}]" if overrides else ""
    return scene[:start] + body + tail + scene[end:]


def garden_overrides():
    # The garden wall went on past here: its run stops at its second segment, and a shorter
    # piece of the same wall (`wall-end`, in the house's block) takes it to the house's corner.
    zs = (-12.0, -9.02, -6.04)
    ys = (-0.754, -0.546, -0.337)
    points = ", ".join(f"(3.1, {n(y)}, {n(z)})" for y, z in zip(ys, zs))
    return [f'(target: "wall-1", props: [(key: "points", value: Vec3s([{points}]))])']


def planting_overrides(root):
    text = open(os.path.join(root, "prefabs/old-street/planting.prefab.ron"), encoding="utf-8").read()
    x0, x1, z0, z1 = FOOT
    out = []
    for name, x, z in re.findall(r'\(name: "([^"]+)", transform: \(pos: \((-?[\d.]+), -?[\d.]+, (-?[\d.]+)\)', text):
        # A bush or a tree reaches past its foot.
        r = 0.9 if name.startswith(("bush", "tree", "hedge")) else 0.15
        if x0 - r < float(x) < x1 + r and z0 - r < float(z) < z1 + r:
            out.append(f'(target: "{name}", removed: true)')
    # The tree behind the house would put its crown through the back of the roof: a step further off.
    out.append('(target: "tree-9", transform: (pos: (15.2, 0.352, -2.6)))')
    return out


def yard_overrides():
    # The cart stood before the shop: it waits across the street, against the retaining wall.
    return ['(target: "cart", transform: (pos: (-1.75, 0.079, 0.2)))']


def manifest(materials, blockout=False):
    maps = {
        "stone": '{ normal = "sprites/street_stone_n", orm = "sprites/street_stone_orm" }',
        "plaster": '{ normal = "sprites/street_plaster_n", orm = "sprites/street_plaster_orm" }',
        "timber": '{ normal = "sprites/street_timber_n", orm = "sprites/street_timber_orm" }',
        "planks": '{ normal = "sprites/street_planks_n", orm = "sprites/street_planks_orm" }',
        "tiles": '{ normal = "sprites/street_tiles_n", orm = "sprites/street_tiles_orm" }',
        "dressed": '{ normal = "sprites/trim_doorway_n" }',
    }
    out = [BEGIN]
    for name, mats in materials.items():
        console = name in ("candle_low", "candle_room_low")
        every = name == "candle_room_low"     # the room from the street is the consoles' room
        textured = [m for m in mats if m != "plain"]
        out.append(f"\n[models.{name}]")
        out.append(f'file = "models/candle_house/{name}.glb"')
        out.append("mirror_x = true")
        out.append("submeshes = true")
        if textured:
            out.append("textures = { " + ", ".join(f'{m} = "sprites/street_{m}"' for m in textured) + " }")
            if not console:
                out.append("maps = { " + ", ".join(f"{m} = {maps[m]}" for m in textured) + " }")
        if name == "candle_shell":
            out.append("lods = { error = [0.012] }")
        if not blockout and not every:     # the grey massing is drawn by every target
            out.append(f'platforms = {["n64", "3ds"] if console else ["pc", "web"]}'.replace("'", '"'))
        out.append(f'groups = ["{"old_street_room" if "room" in name else "old_street"}"]')
        out.append('topology = { allow = ["islands", "open-borders"], reason = "stones, timbers, tiles and candles that touch, open where the next part or the ground closes them" }')
        out.append(f"\n[models.{name}.origin]")
        out.append('kind = "original"')
        out.append('tool = "tools/blender/candle_house.py"')
    out.append("\n" + END)
    return "\n".join(out) + "\n"


def between(text, new):
    """`new` in place of the marked block, or None when there is none yet."""
    a = text.find(BEGIN[2:])
    if a < 0:
        return None
    a = text.rfind("\n", 0, a) + 1
    b = text.index("\n", text.index(END[2:])) + 1
    return text[:a] + new + text[b:]


def save(root, path, text):
    with open(os.path.join(root, path), "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def write(root, blockout=False, materials=None):
    materials = materials or read_materials(root)
    save(root, PREFAB, prefab(materials, blockout))
    text = open(os.path.join(root, MANIFEST), encoding="utf-8").read()
    new = manifest(materials, blockout)
    save(root, MANIFEST, between(text, new) or text.rstrip("\n") + "\n\n" + new)
    scene = open(os.path.join(root, SCENE), encoding="utf-8").read()
    new = block(blockout)
    scene = between(scene, new) or scene.replace('        (name: "street", transform: (pos: (-0.9,', new + '        (name: "street", transform: (pos: (-0.9,', 1)
    scene = set_overrides(scene, "garden", garden_overrides())
    scene = set_overrides(scene, "planting", planting_overrides(root))
    scene = set_overrides(scene, "yard", yard_overrides())
    save(root, SCENE, scene)
    print("CANDLE wrote", PREFAB, SCENE, MANIFEST)


def read_materials(root):
    """Each model's materials in the order the file lists them, from its `.glb`."""
    import json
    import struct
    out = {}
    folder = os.path.join(root, "assets/shared/models/candle_house")
    order = ["candle_shell", "candle_door", "candle_room", "candle_low", "candle_room_low"]
    for name in order:
        path = os.path.join(folder, name + ".glb")
        if not os.path.exists(path):
            continue
        with open(path, "rb") as f:
            data = f.read()
        size = struct.unpack_from("<I", data, 12)[0]
        doc = json.loads(data[20:20 + size])
        names = [m["name"] for m in doc.get("materials", [])]
        prims = [p.get("material") for m in doc["meshes"] for p in m["primitives"]]
        out[name] = [names[i] for i in prims if i is not None]
    return out


if __name__ == "__main__":
    write(os.path.dirname(os.path.dirname(HERE)), blockout="--blockout" in sys.argv)
