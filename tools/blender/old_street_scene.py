# The old street's prefabs and scene as text (issue #361), written from the tables in
# `old_street_layout.py`. They are sources like any other afterwards: the editor and people
# change them by hand, and only `cargo xtask blender old-street --layout` writes them again.
import math
import os
import tomllib

import old_street_layout as plan
from old_street_kit import BAND, CELL, HALF, HOLD, PARTS
from old_street_layout import BY_NAME, EDGE, HOUSES, PLACED, TIER, WALL_END, STAIR_S, along, at, ground, heading, joints, rise
from old_street_mesh import MATERIALS, PLAIN, spread, steps

NO_CONSOLE = "platforms: (n64: Some((disabled: true)), n3ds: Some((disabled: true)))"
ONLY_CONSOLE = "platforms: (pc: Some((disabled: true)), web: Some((disabled: true)))"
# Small things cast no shadow worth its draw.
NO_SHADOW = {"lantern_glow", "embers", "floor", "band", "roof_edge", "plank", "table", "stool", "hearth", "grass_card", "kerb"}
LEAVES = {"ivy_card", "grass_card", "tree", "bush"}
SHADOW = "shadow: Some((cast: Mesh))"
_used = {}


def n(v):
    v = round(float(v), 3)
    return f"{0.0 if v == 0 else v}"


def pose(x, y, z, deg=0.0, pitch=0.0, size=1.0):
    """A plan place as an entity's transform. The plan's (x, y, z) is the scene's (x, z, y)."""
    return f"transform: (pos: ({n(x)}, {n(z)}, {n(y)}), rot: ({n(pitch)}, {n((-deg + 180) % 360 - 180)}, 0.0), scale: ({n(size)}, {n(size)}, {n(size)}))"


def pose_on_slope(x, y, z, deg, s, size=1.0):
    """`pose` of what lies on the street at `s`: leaned with its slope."""
    a, g, h = math.radians(deg), math.atan(plan.grade(s)), math.radians(heading(s))
    ux, uy, lean_c, lean_s = math.cos(h), math.sin(h), math.cos(g), math.sin(g)

    def lean(v):   # about the level line across the street
        along_, over = v[0] * ux + v[1] * uy, v[0] * -uy + v[1] * ux
        along_, up = along_ * lean_c - v[2] * lean_s, along_ * lean_s + v[2] * lean_c
        return (along_ * ux - over * uy, along_ * uy + over * ux, up)
    X, Y, Z = lean((math.cos(a), math.sin(a), 0)), lean((-math.sin(a), math.cos(a), 0)), lean((0, 0, 1))
    # The scene's axes are the plan's x, z, y; its angles are about X, then Y, then Z.
    m = [[X[0], Z[0], Y[0]], [X[2], Z[2], Y[2]], [X[1], Z[1], Y[1]]]
    b = math.asin(max(-1.0, min(1.0, -m[2][0])))
    rx, rz = math.atan2(m[2][1], m[2][2]), math.atan2(m[1][0], m[0][0])
    rot = ", ".join(n(math.degrees(v)) for v in (rx, b, rz))
    return f"transform: (pos: ({n(x)}, {n(z)}, {n(y)}), rot: ({rot}), scale: ({n(size)}, {n(size)}, {n(size)}))"


def materials(part, swap):
    """`materials` of a part whose plaster is another one: a file for that range, and an
    empty place for each range that keeps the model's own surface and its maps."""
    if part not in _used:
        have = {f[1] for f in PARTS[part]().faces}
        _used[part] = [k for k in MATERIALS if k in {MATERIALS_OF(x) for x in have}]
    if not any(k in swap for k in _used[part]):
        return ""
    return ", materials: [" + ", ".join(f'"{swap.get(k, "")}"' for k in _used[part]) + "]"


def MATERIALS_OF(x):
    return "plain" if x in PLAIN else x


def indented(entities, by="    "):
    return ",\n".join(by + e.replace("\n", "\n" + by) for e in entities)


def ent(name, where, *fields, children=()):
    inner = ", ".join([f'name: "{name}"', where] + [f for f in fields if f])
    if children:
        return f"({inner}, children: [\n{indented(children)},\n])"
    return f"({inner})"


with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "assets", "manifest.toml"), "rb") as _f:
    # The parts whose manifest entry asks for levels of detail (issue #376).
    LEVELS = {k[len("street_"):] for k, v in tomllib.load(_f)["models"].items() if k.startswith("street_") and "lods" in v}


def part(name, kind, x, y, z, deg=0.0, size=1.0, swap={}, extra="", material="", pitch=0.0, on_slope=None):
    material = material or (LEAF if kind in LEAVES else "")
    own = f', material: Some("{material}")' if material else ""
    own += ", lod: Auto" if kind in LEVELS else ""
    base = WORN.get(kind, kind)   # the part a worn model stands for
    model = f'model: Some((path: "models/street_{kind}"{own}{materials(base, swap)}))'
    where = pose(x, y, z, deg, pitch, size) if on_slope is None else pose_on_slope(x, y, z, deg, on_slope, size)
    of = f'kit: Some((kit: "{KIT}", part: "{KIT_PARTS[base]}"))' if base in KIT_PARTS else ""
    return ent(name, where, model, "" if kind in NO_SHADOW else SHADOW, extra, of)


KIT = "kits/old_street"
# The same part with its edges broken by the bake (`relief_edges`), and its part's kind.
WORN = {"corner_stone_worn": "corner_stone"}
# The parts of `kits/old_street.kit.ron`: a model's kind to its part's name there.
KIT_PARTS = {kind: name for name, kinds in {
    "wall": ("wall_a", "wall_b", "wall_c"), "wall_window": ("wall_window",),
    "stone_wall": ("wall_stone_a", "wall_stone_b"), "stone_window": ("wall_stone_window",), "stone_door": ("wall_door",),
    "corner_stone": ("corner_stone",), "corner_timber": ("corner_timber",),
    "footing": ("foundation",), "footing_corner": ("foundation_corner",),
    "band": ("band",), "beams": ("beams",), "floor": ("floor",), "gable": ("gable",),
    "roof": ("roof_a", "roof_b"), "roof_edge": ("roof_edge",), "verge_left": ("roof_verge_b",), "verge_right": ("roof_verge_a",),
    "ridge": ("roof_ridge",), "ridge_left": ("ridge_end_b",), "ridge_right": ("ridge_end_a",), "chimney": ("chimney",),
    "stair": ("stair",), "kerb": ("kerb",), "retaining_pier": ("retaining_end",), "garden_pier": ("garden_corner",),
}.items() for kind in kinds}
# The pieces of the kit's runs, and how high each stands over the run's path.
RUN_PIECES = {"retaining_a": 0.0, "retaining_b": 0.0, "retaining_cap": HOLD, "garden_wall": 0.0}


def kit_prefabs():
    """One prefab a piece of the kit, which the kit names."""
    return {f"prefabs/old-street/parts/{kind}.prefab.ron": prefab(kind, [part("piece", kind, 0, 0, RUN_PIECES.get(kind, 0.0), extra=f"{STILL}, {NO_CONSOLE}" if kind in RUN_PIECES else NO_CONSOLE)],
                                                                  "A piece of `kits/old_street.kit.ron`.")
            for kind in sorted([*KIT_PARTS, *RUN_PIECES])}


def run(name, of, points, seed):
    """A wall that follows a path, of the kit's pieces."""
    path = ", ".join(f"({n(x)}, {n(z)}, {n(y)})" for x, y, z in points)
    return ent(name, pose(0, 0, 0), f'props: Some((kind: "line", fields: [(key: "points", value: Vec3s([{path}]))]))',
               f'run: Some((kit: "{KIT}", name: "{of}", seed: {seed}))')


def house_ground(h):
    """The ground a house stands on, for `scene check` to hold its foundations against: a box
    under it and a foundation's reach around it, its top the lowest ground its bounds cover (a
    walker's controller meets a turned box by its bounds, and this one must stay buried)."""
    x, y, _, deg = PLACED[h["name"]]
    hw, hd = h["w"] * HALF + HALF + 0.25, h["d"] * HALF + HALF + 0.25
    a = math.radians(-deg)
    ex = hw * abs(math.cos(a)) + hd * abs(math.sin(a)) + 0.4
    ey = hw * abs(math.sin(a)) + hd * abs(math.cos(a)) + 0.4
    low = None
    for i in range(-40, 101):
        for j in range(-28, 29):
            s, d = i * 0.5, j * 0.5
            px, py = at(s, d)
            if abs(px - x) <= ex and abs(py - y) <= ey:
                z = ground(s, d) if abs(d) > 2.3 else rise(s) - 0.05
                low = z if low is None else min(low, z)
    return ent(f"{h['name']}-ground", pose(x, y, low - 0.5, deg), 'tags: ["ground"]',
               f"collider: Some((shape: Box(size: ({n(2 * hw)}, 1.0, {n(2 * hd)}))))")


def numbered():
    seen = {}

    def name(kind):
        seen[kind] = seen.get(kind, 0) + 1
        return f"{kind}-{seen[kind]}"
    return name


def prefab(name, children, note):
    body = indented(children, "        ")
    return f"// {note}\n(\n    version: 2,\n    root: (name: \"{name}\", children: [\n{body},\n    ]),\n)\n"


LEAF, GLOW = "materials/old-street/leaf", "materials/old-street/glow"
# A range with a material of its own takes its maps from it (issue #365), not from the model.
PLASTER_MAPS = 'maps: (normal: "sprites/street_plaster_n", orm: "sprites/street_plaster_orm")'


def house(h):
    """A house from its table: the kit's parts for the PC and the Web, a light copy for the consoles."""
    swap = {} if h["plaster"] == "lime" else {"plaster": f"materials/old-street/plaster-{h['plaster']}"}
    # House A's stone has depth (issue #366): it is the wall a walker comes close to.
    if h["name"] == "house-a":
        swap["stone"] = "materials/old-street/stone-deep"
    name, kit = numbered(), []
    for kind, x, y, z, deg in plan.parts_of(h):
        # House A's front corners are what a walker passes closest.
        if h["name"] == "house-a" and kind == "corner_stone" and y < 0:
            kind = "corner_stone_worn"
        kit.append(part(name(kind), kind, x, y, z, deg, swap=swap, extra=STILL))
    w, d = h["w"], h["d"]
    door = h["ground"]["front"].index("wall_door")
    dx = -w * HALF + HALF + CELL * door
    front = -d * HALF
    tag = f'tags: ["leaf:{DOORWAY}"]' if h.get("open") else ""
    leaf = part("door", "door_leaf", dx - HINGE, front + 0.17, 0.05, extra=tag)
    low = ent("light", pose(0, 0, 0), f'model: Some((path: "models/street_{h["name"].replace("-", "_")}_low"))', ONLY_CONSOLE, MERGED)
    out = [ent("kit", pose(0, 0, 0), NO_CONSOLE, children=[*kit, leaf]), low]
    if h.get("open"):
        out += room(h, dx, front, name)
    return out


# What a mark may lie on; the PC and the Web draw it instanced, so joining its draws there earns none.
STILL = "static: true, merge: Never"
MERGED = "static: true"   # a console's light copy: the bake joins its draws (issue #378)


# House A's doorway (issue #377): the portal's name, and half its shut leaf's width.
DOORWAY, HINGE = "doorway", 0.605
STREET_CELL = "street"


def room(h, dx, front, name):
    """The room behind the door: a cell 6 x 6 m, one doorway, and the light in it."""
    swap = {}
    deep = 2 * CELL
    mid = front + deep / 2
    inside = []
    for i in range(h["w"]):
        for j in range(2):
            x, y = -h["w"] * HALF + HALF + CELL * i, front + HALF + CELL * j
            inside.append(part(name("floor"), "floor", x, y - mid, 0.0))
            # The ceiling shades the room: with the door shut nothing of the house above it is drawn.
            inside.append(part(name("floor"), "floor", x, y - mid, CELL + BAND, extra=SHADOW))
    for i, kind in enumerate(("wall_a", "wall_c")):
        inside.append(part(name("inner-wall"), kind, -HALF + CELL * i, deep / 2 - 0.02, 0.0))
    inside += [
        part("hearth", "hearth", 0.0, deep / 2 - 0.04, 0.0),
        ent("embers", pose(0.0, deep / 2 - 0.02, 0.0), f'model: Some((path: "models/street_embers", material: Some("{GLOW}")))',
            children=[ent("fire", pose(0.0, -0.55, 0.45), "light: Some((color: (255, 158, 88), intensity: 1.7, radius: 5.5))")]),
        part("table", "table", 1.25, -0.9, 0.0, 84.0),
        part("stool-1", "stool", 0.55, -0.85, 0.0, 82.0), part("stool-2", "stool", 1.95, -1.0, 0.0, 91.0),
        part("barrel-1", "barrel", 2.25, 2.0, 0.0, 20.0), part("barrel-2", "barrel", 1.72, 2.25, 0.0, 65.0, size=0.82),
        part("barrel-3", "barrel", -2.2, 2.1, 0.0, 130.0, size=0.9),
        part("barrel-4", "barrel", -2.42, -0.45, 0.0, 50.0), part("barrel-5", "barrel", -2.3, 0.15, 0.276, 24.0, size=0.8, pitch=90.0),   # on its side
        part("shelf", "plank", 1.0, -2.62, 1.52), part("shelf-high", "plank", 1.0, -2.62, 1.98),
        *(part(f"keg-{i + 1}", "barrel", x, -2.61, z, 40.0 * i, size=k) for i, (x, z, k) in enumerate(
            ((0.25, 1.56, 0.30), (0.52, 1.56, 0.24), (1.30, 1.56, 0.33), (1.62, 1.56, 0.26), (0.62, 2.02, 0.27), (1.10, 2.02, 0.22), (1.72, 2.02, 0.30)))),
        # Two boards leant on the wall, not alike: the second is turned and leans further.
        *(ent(f"lean-{i + 1}", f"transform: (pos: ({n(x)}, {n(up)}, {n(y)}), rot: (0.0, {n(yaw)}, {n(roll)}), scale: (1.0, 1.0, 1.0))",
              'model: Some((path: "models/street_plank"))')
          for i, (x, up, y, yaw, roll) in enumerate(((-2.53, 1.09, -1.45, 0.0, 95.0), (-2.43, 1.06, -1.02, 14.0, 102.0)))),
        lantern("wall-lantern", -0.22, -2.72, 2.0, 180.0),
        ent("candle", pose(1.25, -0.9, 1.10), "light: Some((color: (255, 204, 150), intensity: 1.1, radius: 4.0))"),
        part("walls", "room_walls", 0.0, 0.0, 0.0),
    ]
    # The shut door's face from the room, tagged as the street's leaf is.
    leaf_in = part("leaf-in", "door_leaf_in", dx - HINGE, front + 0.29 - mid, 0.05, extra=f'tags: ["leaf:{DOORWAY}"]')
    # The consoles' light room and the same leaf as outside, turned to face it.
    low = [ent("room-light", pose(0, 0, 0), 'model: Some((path: "models/street_room_low"))', ONLY_CONSOLE),
           ent("leaf-low-in", pose(dx, front + 0.345 - mid, 0, 180.0, size=1.02), f'tags: ["leaf:{DOORWAY}"]', 'model: Some((path: "models/street_door_low"))', ONLY_CONSOLE)]
    cell = ent("room", pose(0, mid, 1.55), 'vis: Some(Cell(size: (6.0, 3.1, 6.2), groups: ["old_street_room"], environment: Some((exposure: 0.25))))',
               children=[ent("floor-solid", pose(0, 0, -1.65), "collider: Some((shape: Box(size: (6.0, 0.2, 6.2))))"),
                         ent("inside", pose(0, 0, -1.55), NO_CONSOLE, children=inside + [leaf_in]),
                         ent("light-room", pose(0, 0, -1.55), ONLY_CONSOLE, children=low)])
    leaf_low = ent("leaf-low", pose(dx, front + 0.001, 0), f'tags: ["leaf:{DOORWAY}"]', 'model: Some((path: "models/street_door_low"))', ONLY_CONSOLE)
    way = ent(DOORWAY, pose(dx, front + 0.17, 1.12), 'model: Some((path: "models/street_door_dark"))',
              f'vis: Some(Portal(size: (1.24, 2.3, 0.5), a: "room", b: "{STREET_CELL}", open: false, preload: 4.0, limit: 2.0, stand_in: true))')
    lamp = lantern("lantern", dx + 1.02, front - 0.02, 2.05, 0.0)
    steps_ = part("steps", "stair", dx, front - 0.06 - 2.4 + 0.36, -1.5 + 0.02, 0.0, extra=NO_CONSOLE)
    return [cell, way, leaf_low, lamp, steps_]


def lantern(name, x, y, z, deg):
    return ent(name, pose(x, y, z, deg), 'model: Some((path: "models/street_lantern"))', NO_CONSOLE, children=[
        ent("glass", pose(0, 0, 0), f'model: Some((path: "models/street_lantern_glow", material: Some("{GLOW}")))'),
        ent("light", pose(0, -0.42, -0.05), "light: Some((color: (255, 176, 92), intensity: 1.2, radius: 3.6))")])


def edges():
    """Kerbs along both sides of the cobbles, following the path."""
    out, name = [], numbered()
    for d in (plan.ROAD, -plan.ROAD):
        for s, x, y, deg in along(d, -13.0, 1.455, 43.0):
            # A kerb's street side is its -y: it looks at the middle of the road.
            turn = deg if d < 0 else deg + 180.0
            out.append(part(name("kerb"), "kerb", x, y, rise(s) + 0.02, turn + spread(-1.2, 1.2, s * 10, d * 10), on_slope=s))
    return out


def tilt_of(s):
    return math.degrees(math.atan(plan.grade(s)))


def retaining():
    """The wall that holds the gardens on the left, in three steps, its stair, and the garden
    wall after it."""
    out, name = [], numbered()
    for i, (a, b, top) in enumerate(TIER):
        out.append(part(name("end"), "retaining_end", *at(a, -EDGE), top - HOLD, heading(a)))
        out.append(run(name("wall"), "retaining_wall", [(*at(s, -EDGE), top - HOLD) for s in joints(-EDGE, a, 1.485, b)], i + 1))
    out.append(part(name("end"), "retaining_end", *at(STAIR_S - 0.92, -EDGE - 0.1), TIER[2][2] - HOLD, heading(STAIR_S)))
    out.append(part(name("end"), "retaining_end", *at(STAIR_S + 0.98, -EDGE - 0.1), TIER[2][2] - HOLD + 0.1, heading(STAIR_S)))
    out.append(part("stair", "stair", *at(STAIR_S, -EDGE + 0.25), rise(STAIR_S) + 0.06, heading(STAIR_S)))
    d = -EDGE - 0.2
    out.append(run(name("garden"), "garden_wall",
                   [(*at(s, d), ground(s, -EDGE - 0.1) + 0.06) for s in joints(d, STAIR_S + 1.3, 2.97, 19.0)], 4))
    return out


def garden():
    """The low wall on the right, before the first house, and its corners."""
    out, name = [], numbered()
    out.append(run(name("wall"), "garden_wall",
                   [(*at(s, EDGE + 0.1), rise(s) + 0.10) for s in joints(EDGE + 0.1, -12.0, 2.97, 2.2)], 5))
    for s, d in ((-12.1, EDGE + 0.1),):
        out.append(part(name("corner"), "garden_corner", *at(s, d), rise(s) + 0.2, heading(s)))
    behind = [EDGE + 0.35 + 3.0 * i for i in range(4)]   # the wall turns in behind the garden's corner
    out.append(run(name("back"), "garden_wall", [(*at(-12.1, d), ground(-12.1, d) + 0.05) for d in behind], 6))
    return out


def planting():
    """Ivy on the walls, grass at their feet, bushes and trees."""
    out, name = [], numbered()
    tuft = lambda s, d, size=1.0: out.append(part(name("grass"), "grass_card", *at(s, d), ground(s, d) if abs(d) > 2.3 else rise(s), spread(0, 360, s * 31, d * 17), size=size))
    for i in range(46):   # the feet of the walls, and between kerb and wall
        s = -13.0 + 56.0 * (i + spread(0, 0.8, i, 1)) / 46
        tuft(s, 2.80 + spread(-0.12, 0.06, i, 2), spread(0.55, 1.05, i, 3))
        s = -13.0 + 56.0 * (i + spread(0, 0.8, i, 4)) / 46
        if abs(s - STAIR_S) > 1.0:
            tuft(s, -2.68 + spread(-0.05, 0.12, i, 5), spread(0.55, 1.05, i, 6))
    for i in range(60):   # the gardens
        s, d = spread(-12, 2, i, 7), spread(3.6, 9.0, i, 8)
        tuft(s, d, spread(0.8, 1.5, i, 9))
        s, d = spread(-12, 12, i, 10), spread(-3.9, -7.0, i, 11)
        tuft(s, d, spread(0.8, 1.5, i, 12))
    for s, d, top in ((-9.6, -EDGE, TIER[0][2]), (-8.5, -EDGE, TIER[0][2]), (0.4, -EDGE, TIER[1][2]), (6.2, -EDGE, TIER[2][2]), (7.2, -EDGE, TIER[2][2])):
        x, y = at(s, d + 0.10)
        out.append(part(name("ivy"), "ivy_card", x, y, top - 2.15, heading(s), size=1.0))
    for s, d, size in ((-7.5, 6.6, 0.95), (-10.5, -8.2, 1.1), (9.4, -7.6, 0.85), (15.5, -8.5, 1.05), (30.0, -7.5, 1.1), (21.0, 14.5, 1.2), (31.0, 13.5, 1.25),
                       (12.0, 13.5, 1.15), (-2.0, 13.0, 1.2), (41.5, -6.5, 1.2), (44.0, 9.5, 1.3), (36.0, -13.0, 1.3), (-4.0, -14.0, 1.25)):
        x, y = at(s, d)
        out.append(part(name("tree"), "tree", x, y, ground(s, d), spread(0, 360, s * 7, d * 3), size=size))
    for s, d, size in ((2.0, 5.2, 1.0), (1.2, 6.6, 1.25), (-4.4, 4.4, 0.8), (-5.0, -5.0, 1.0), (8.8, -5.2, 0.9), (13.6, -5.0, 1.1), (17.6, -5.4, 1.2), (28.6, -4.6, 1.1)):
        x, y = at(s, d)
        out.append(part(name("bush"), "bush", x, y, ground(s, d), spread(0, 360, s * 9, 1), size=size))
    for i in range(26):   # a hedge where the gardens end
        s = -13.0 + 1.25 * i
        if s < 1.0 or s > 21.0:
            x, y = at(s, 14.6 + spread(-0.4, 0.4, i, 40))
            out.append(part(name("hedge"), "bush", x, y, ground(s, 14.6) - 0.05, spread(0, 360, i, 41), size=spread(1.0, 1.35, i, 42)))
        x, y = at(s * 0.95 + 1.0, -15.2 + spread(-0.4, 0.4, i, 43))
        out.append(part(name("hedge"), "bush", x, y, ground(s * 0.95 + 1.0, -15.2) - 0.05, spread(0, 360, i, 44), size=spread(1.0, 1.35, i, 45)))
    for i in range(70):   # woods on the hills
        a, r = spread(20, 175, i, 30), spread(48, 130, i, 31)
        x, y = r * math.cos(math.radians(a)), 20 + r * math.sin(math.radians(a))
        if math.hypot(x - PLACED["house-g"][0], y - PLACED["house-g"][1]) > 12:
            out.append(part(name("wood"), "tree", x, y, plan.hills(x, y) - 0.4, spread(0, 360, i, 32), size=spread(1.3, 2.1, i, 33)))
    return out


def yard():
    """Barrels by the door, planks against a wall, the cart."""
    out = []
    a = PLACED["house-a"]
    lx = lambda s, d, z=0.0: (*at(s, d), ground(s, d) + z)
    out.append(part("barrel-1", "barrel", *lx(4.55, 2.62), 12.0))
    out.append(part("barrel-2", "barrel", *lx(3.85, 2.58), 77.0, size=0.9))
    out.append(part("barrel-3", "barrel", *lx(16.9, 2.72), 40.0))
    out.append(part("cart", "cart", *at(0.2, 1.05), rise(0.2) + 0.06, heading(0.2) + 196.0, on_slope=0.2))
    for i in range(4):
        s = 18.2 + 0.28 * i
        x, y = at(s, 2.86)
        out.append(ent(f"plank-{i + 1}", f"transform: (pos: ({n(x)}, {n(ground(s, 2.8) + 1.02)}, {n(y)}), rot: (0.0, {n(-(heading(s) + 90))}, {n(78 + 3 * i)}), scale: (1.0, 1.0, 1.0))",
                       'model: Some((path: "models/street_plank"))'))
    out.append(part("barrel-4", "barrel", *lx(21.6, -2.72), 10.0))
    out.append(part("barrel-5", "barrel", *lx(-11.0, 3.9), 50.0))
    return out


def camera(name, eye, target, fov):
    """An entity that looks along its +Z at a target. Places are the plan's."""
    dx, dy, dz = target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]
    yaw = math.degrees(math.atan2(dx, dy))
    pitch = -math.degrees(math.atan2(dz, math.hypot(dx, dy)))
    return f'(name: "{name}", transform: (pos: ({n(eye[0])}, {n(eye[2])}, {n(eye[1])}), rot: ({n(pitch)}, {n(yaw)}, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: {n(fov)}, near: 0.1, far: Some(500.0))))'


def on(s, d, up):
    return (*at(s, d), rise(s) + up)


def in_house(h, x, y, z):
    px, py, pz, deg = PLACED[h]
    a = math.radians(deg)
    return (px + x * math.cos(a) - y * math.sin(a), py + x * math.sin(a) + y * math.cos(a), pz + z)


def cameras():
    a = "house-a"
    return [
        camera("street", on(-9.0, -0.9, 1.65), on(12.0, 0.6, 2.6), 52.0),
        camera("wall", in_house(a, 2.55, -5.6, 1.55), in_house(a, 0.75, -4.5, 1.35), 50.0),
        camera("roof", in_house(a, 8.2, -7.0, 6.2), in_house(a, 1.2, -2.0, 7.9), 46.0),
        camera("threshold", in_house(a, -1.1, -7.4, 1.35), in_house(a, -1.0, 0.0, 1.05), 50.0),
        camera("inside", in_house(a, 2.35, -0.2, 1.6), in_house(a, -1.6, -3.9, 1.1), 62.0),
        camera("birdseye", (-26.0, -20.0, 30.0), (4.0, 15.0, 3.0), 44.0),
    ]


# ---- the marks on the walls (issue #373) ----

# One material, so that the bake joins them all into one mesh: a strip of the starter sheet
# (assets/trims/decals.trim.ron) each. The fallen leaves are a sheet of their own.
MARKS, LITTER = "materials/old-street/marks", "materials/old-street/litter"
STRIP = {"leak": (0.0, 0.25), "damp": (0.25, 0.4375), "soot": (0.4375, 0.625), "crack": (0.625, 0.75), "moss": (0.75, 0.875), "wear": (0.875, 1.0)}


def unit(v):
    k = math.sqrt(sum(a * a for a in v))
    return tuple(a / k for a in v)


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def euler(x, y, z):
    """The scene's `rot` (about X, then Y, then Z) of the turn whose axes are x, y and z."""
    return (math.degrees(math.atan2(y[2], z[2])), math.degrees(math.asin(max(-1.0, min(1.0, -x[2])))), math.degrees(math.atan2(x[1], x[0])))


def street_of(x, y):
    """Where a plan point is on the street: (s, d)."""
    s = min((i * 0.05 for i in range(-400, 1000)), key=lambda s: (plan.at(s)[0] - x) ** 2 + (plan.at(s)[1] - y) ** 2)
    h = math.radians(plan.heading(s))
    px, py = plan.at(s)
    return s, (x - px) * math.sin(h) - (y - py) * math.cos(h)


def foot(x, y):
    """The ground's height at a plan point."""
    s, d = street_of(x, y)
    return rise(s) if abs(d) <= plan.ROAD + 0.2 else ground(s, d)


def projector(name, at, axes, size, material, u=(0.0, 1.0), v=(0.0, 1.0)):
    """A decal's box: `at` and `axes` in the scene's coordinates (x, up, z)."""
    rot = ", ".join(n(a) for a in euler(*axes))
    # (The marks one order over the fallen leaves: sorted by distance among them, the
    # leaves' triangles cut the marks into a draw at every change of sheet, 113 draws.)
    order = "order: 1, " if material == MARKS else ""
    return ent(name, f"transform: (pos: ({n(at[0])}, {n(at[1])}, {n(at[2])}), rot: ({rot}), scale: (1.0, 1.0, 1.0))",
               f'decal: Some((material: "{material}", size: ({n(size[0])}, {n(size[1])}, {n(size[2])}), angle: 65.0, fade: 0.08, {order}'
               f'rect: ({n(u[0])}, {n(v[0])}, {n(u[1])}, {n(v[1])})))')


def on_wall(name, strip, x, y, out, w, h, up=None, lift=-0.06, u=(0.0, 1.0), deep=0.5):
    """A mark on a wall that stands at the plan point (x, y) and faces `out`: its bottom `lift`
    over the ground under it and leaned as the ground is, or its middle at the height `up`."""
    z = unit((out[0], 0.0, out[1]))
    along = unit(cross((0.0, 1.0, 0.0), z))
    slope = 0.0
    if up is None:
        ends = [foot(x + along[0] * k * w / 2 + z[0] * 0.15, y + along[2] * k * w / 2 + z[2] * 0.15) for k in (-1, 1)]
        slope, up = (ends[1] - ends[0]) / w, (ends[0] + ends[1]) / 2 + lift + h / 2
    ax = unit((along[0], slope, along[2]))
    return projector(name, (x, up, y), (ax, cross(z, ax), z), (w, h, deep), MARKS, u, STRIP[strip])


def on_ground(name, x, y, wall, w, h, u=(0.0, 1.0)):
    """Fallen leaves at the plan point (x, y), heaped towards the plan direction `wall`."""
    to = unit((wall[0], 0.0, wall[1]))
    along = unit(cross(to, (0.0, 1.0, 0.0)))
    ends = [foot(x + along[0] * k * w / 2, y + along[2] * k * w / 2) for k in (-1, 1)]
    ax = unit((along[0], (ends[1] - ends[0]) / w, along[2]))
    up = cross(ax, to)
    return projector(name, (x, foot(x, y) + 0.02, y), (ax, cross(up, ax), up), (w, h, 0.4), LITTER, u)


def marks():
    """Damp, soot, cracks, moss and leaves: where walls meet the ground, and around door A."""
    a = HOUSES[0]
    x0, y0, floor, deg = PLACED[a["name"]]
    turn = math.radians(deg)
    local = lambda x, y: (x0 + x * math.cos(turn) - y * math.sin(turn), y0 + x * math.sin(turn) + y * math.cos(turn))
    toward = lambda x, y: (x * math.cos(turn) - y * math.sin(turn), x * math.sin(turn) + y * math.cos(turn))
    hw, front, up_front = a["w"] * HALF, -a["d"] * HALF, -a["d"] * HALF - a["jetty"]
    side = toward(1, 0)                 # the side wall that looks down the street
    ahead = toward(0, -1)               # the front
    out = []
    # The front's foot, both sides of the door.
    out.append(on_wall("damp-a1", "damp", *local(0.45, front), ahead, 1.9, 0.72))
    out.append(on_wall("damp-a2", "damp", *local(2.35, front), ahead, 1.3, 0.62, u=(0.35, 1.0)))
    # The side wall the walker comes up to.
    out.append(on_wall("damp-a4", "damp", *local(hw, front + 1.0), side, 1.9, 0.75))
    out.append(on_wall("damp-a5", "damp", *local(hw, front + 2.7), side, 1.4, 0.6, u=(0.0, 0.7)))
    # Soot over the door's lantern, a crack and a leak in the plaster above, paint come off the corner.
    out.append(on_wall("soot", "soot", *local(-0.48, front), ahead, 0.9, 0.7, up=floor + 2.62, u=(0.27, 0.73)))
    out.append(on_wall("crack-a", "crack", *local(-1.75, up_front), ahead, 1.5, 0.38, up=floor + 4.55))
    out.append(on_wall("leak", "leak", *local(1.5, up_front), ahead, 1.1, 0.8, up=floor + 3.95, u=(0.2, 0.75)))
    out.append(on_wall("wear", "wear", *local(-2.45, up_front), ahead, 1.0, 0.3, up=floor + 3.62, u=(0.1, 0.6)))
    # The side wall stands over the low garden wall: it is what the street camera sees of the house.
    out.append(on_wall("leak-side", "leak", *local(hw, 0.0), side, 0.95, 0.85, up=floor + 0.65, u=(0.2, 0.75)))
    out.append(on_wall("leak-side-up", "leak", *local(hw, front - a["jetty"] + 1.5), side, 1.2, 0.9, up=floor + 3.95, u=(0.35, 0.95)))
    # Two long leaks from the side wall's eaves, over the plaster: the marks the street camera
    # reads. Both on the plain wall behind the middle one, whose timbers would cut each into
    # more than a decal's 256 triangles.
    for i, (y, w, h, u) in enumerate(((3.75, 0.85, 1.5, (0.15, 0.7)), (2.35, 0.9, 1.35, (0.45, 0.9)))):
        out.append(on_wall(f"leak-eave-{i + 1}", "leak", *local(hw, y), side, w, h, up=floor + 6.05 - h / 2, u=u))
    out.append(on_wall("crack-side", "crack", *local(hw, 0.9), side, 1.1, 0.28, up=floor + 4.9))
    out.append(on_wall("wear-side", "wear", *local(hw, front + 0.6), side, 1.4, 0.4, up=floor + 3.6))
    # Moss at the foot of the retaining wall and of the garden's.
    for i, (s, w, u) in enumerate(((-8.6, 2.2, (0.0, 1.0)), (-4.9, 1.6, (0.2, 0.9)), (-0.4, 2.4, (0.0, 1.0)), (3.2, 1.3, (0.4, 1.0)), (7.4, 2.0, (0.0, 0.85)))):
        h = math.radians(plan.heading(s))
        out.append(on_wall(f"moss-{i + 1}", "moss", *plan.at(s, -EDGE), (math.sin(h), -math.cos(h)), w, 0.5, u=u))
    for i, (s, w, u) in enumerate(((-9.4, 2.0, (0.0, 1.0)), (-5.2, 1.5, (0.3, 1.0)), (-1.0, 1.8, (0.0, 0.8)))):
        h = math.radians(plan.heading(s))
        out.append(on_wall(f"moss-r{i + 1}", "moss", *plan.at(s, EDGE - 0.08), (-math.sin(h), math.cos(h)), w, 0.42, u=u))
    # Leaves: by the door, along house A's front, under the two garden walls.
    back = toward(0, 1)
    for i, (x, w, u) in enumerate(((-2.75, 0.8, (0.1, 0.7)), (-0.35, 0.9, (0.3, 0.95)), (1.9, 1.5, (0.0, 1.0)))):
        out.append(on_ground(f"leaves-a{i + 1}", *local(x, front - 0.28), back, w, 0.5, u))
    for i, (s, d, w) in enumerate(((-7.5, -2.74, 1.6), (-2.6, -2.72, 1.2), (5.6, -2.75, 1.4), (-6.3, 2.80, 1.3))):
        h = math.radians(plan.heading(s))
        to = (math.sin(h), -math.cos(h)) if d > 0 else (-math.sin(h), math.cos(h))
        out.append(on_ground(f"leaves-{i + 1}", *plan.at(s, d), to, w, 0.52, (0.0, 1.0) if i % 2 == 0 else (0.15, 0.85)))
    return ent("marks", pose(0, 0, 0), NO_CONSOLE, children=out)


def scene():
    az, el = (math.radians(v) for v in plan.SUN)
    ray = (-math.cos(el) * math.cos(az), -math.sin(el), -math.cos(el) * math.sin(az))   # the way the light goes: (x, up, y)
    worlds = []
    # The ground and the far ring are drawn after the other opaque meshes, as the sky is
    # (`order: 1`): little of them shows past the houses, and a hidden pixel is not shaded.
    for m in ("ground", "cobbles", "far"):
        last = "" if m == "cobbles" else ', material: Some("materials/old-street/surroundings")'
        worlds.append(ent(m, pose(0, 0, 0), f'model: Some((path: "models/street_{m}"{last}))', "" if m == "far" else STILL, NO_CONSOLE))
    # What a walker stands on, on every platform: a light mesh of its own, drawn nowhere.
    worlds.append(ent("walk-ground", pose(0, 0, 0), 'tags: ["ground"]', 'collider: Some((shape: Mesh("models/street_walk")))'))
    worlds.append(ent("sky", pose(0, 0, 0), 'model: Some((path: "models/street_sky", material: Some("materials/old-street/sky")))', NO_CONSOLE))
    for i in range(len(plan.STRETCHES)):
        worlds.append(ent(f"stretch-{i}", pose(0, 0, 0), f'model: Some((path: "models/street_low_{i}"))', ONLY_CONSOLE, MERGED))
    worlds.append(ent("far-light", pose(0, 0, 0), 'model: Some((path: "models/street_far_low"))', ONLY_CONSOLE, MERGED))
    homes = []
    for h in HOUSES:
        x, y, z, deg = PLACED[h["name"]]
        homes.append(ent(h["name"], pose(x, y, z, deg), f'prefab: Some((path: "prefabs/old-street/{h["name"]}"))'))
    sets = [ent(name, pose(0, 0, 0), f'prefab: Some((path: "prefabs/old-street/{name}"))', "" if name == "x" else NO_CONSOLE)
            for name in ("edges", "retaining", "garden", "planting", "yard")]
    stands = [house_ground(h) for h in HOUSES if not h.get("far")]
    # The street, the cell of all that stands in no room: seen from indoors only through a door.
    outdoors = [ent(STREET_CELL, pose(0, 0, 60.0), "vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))")]
    body = indented(outdoors + worlds + homes + stands + sets + [marks()] + cameras(), "        ")
    eye, target = on(-9.0, -0.9, 1.65), on(12.0, 0.6, 2.6)
    return f"""// A crooked street in an old town (issue #361, docs/OLD_STREET.md): the reference place of
// the environment art epic. Seven houses made of the parts in `tools/blender/old_street_kit.py`,
// on a 15 degree slope. Six cameras; their pictures: `cargo test -p xtask --test old_street_shots
// pictures -- --ignored`. The consoles draw a light copy of each house and of each stretch of
// the street. Written by `cargo xtask blender old-street --layout`, then a source like any other.
(
    version: 18,
    name: "old-street",
    requires: ["boot", "old_street", "decal_marks"],
    environment: (
        clear: (168, 192, 218),
        camera: (eye: ({n(eye[0])}, {n(eye[2])}, {n(eye[1])}), target: ({n(target[0])}, {n(target[2])}, {n(target[1])}), fov: 52.0),
        light: (dir: ({n(ray[0])}, {n(ray[1])}, {n(ray[2])}), color: (255, 232, 196), ambient: 0.86, ambient_color: (222, 226, 236)),
        fog: Some((color: (224, 204, 180), near: 24.0, far: 520.0)),
        ao: Some((radius: 0.55, intensity: 1.0, quality: Low)),
        linear_light: Some((sun: 2.6, ambient: Trilight(sky: (150, 178, 220), equator: (176, 166, 158), ground: (110, 92, 72), intensity: 0.62))),
        shadows: Some((distance: 60.0, map_size: 1024, cascades: 3)),
        post: Some((exposure: 1.05, tonemap: AgX, bloom: Some((intensity: 0.25)), precision: Bits32, grain: 0.1)),
    ),
    entities: [
{body},
    ],
)
"""


MATERIAL_FILES = {
    "glow": "(version: 1, tint: (255, 176, 84, 255), shading: Unlit, emissive: (60, 26, 4))",
    "leaf": "(version: 1, double_sided: true, alpha_cutoff: 0.4)",
    "sky": "(version: 1, shading: Unlit)",
}


def files():
    """Every text file, by its path in the repository."""
    out = {"scenes/old-street.scene.ron": scene()}
    for h in HOUSES:
        if h.get("far"):
            out[f"prefabs/old-street/{h['name']}.prefab.ron"] = prefab(h["name"], [
                ent("light", pose(0, 0, 0), f'model: Some((path: "models/street_{h["name"].replace("-", "_")}_low"))', MERGED)], "The house on the hill: always its light copy.")
            continue
        out[f"prefabs/old-street/{h['name']}.prefab.ron"] = prefab(h["name"], house(h), f"{h['w']} x {h['d']} cells, {len(h['upper']) + 1} storeys: the kit's parts, and a light copy for the consoles.")
    out.update(kit_prefabs())
    notes = {"edges": (edges, "The kerbs of the street."), "retaining": (retaining, "The wall that holds the gardens, its stair, and the garden wall after it."),
             "garden": (garden, "The low wall before the first house."), "planting": (planting, "Ivy, grass, bushes and trees."), "yard": (yard, "Barrels, planks and the cart.")}
    for name, (make, note) in notes.items():
        out[f"prefabs/old-street/{name}.prefab.ron"] = prefab(name, make(), note)
    for name, tint in plan.PLASTER.items():
        rgb = ", ".join(str(round(v * 255)) for v in tint)
        out[f"assets/materials/old-street/plaster-{name}.material.ron"] = f"(version: 1, tint: ({rgb}, 255), {PLASTER_MAPS})\n"
    for name, text in MATERIAL_FILES.items():
        out[f"assets/materials/old-street/{name}.material.ron"] = text + "\n"
    return out


def write(root):
    for path, text in files().items():
        path = os.path.join(root, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    return sorted(files())
