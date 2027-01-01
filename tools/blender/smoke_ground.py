# Smoke test of ground_tools.py (`cargo xtask blender smoke` runs it with the others).
#
#   blender --background --factory-startup --python tools/blender/smoke_ground.py -- <out_dir> [--no-render]
#
# The ground is judged with Blender's own ray casts and with distances written here, not with
# the helper's numbers: a turned house with thick walls on a slope, a ground with paint,
# groups and shape keys, scaled and mirrored, split at its seams, and a road over bumps.
#
# Prints one JSON line `TRINO_BLENDER_SMOKE {...}` and exits non-zero on any failed gate.
import os

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())

# The heights the conform and the road below give, to 0.1 mm. A change here is a change of
# what the helpers do to everybody's ground.
EXPECTED = "e1a039d534875539"

TURN = math.radians(30.0)
AT = (1.0, -0.5, 1.2)


def grid(name, size, cells, z, split=False, matrix=None, colors=False):
    """A ground of `cells` x `cells` quads over `size` metres. `split`: no shared vertices."""
    step = size / cells
    at = lambda i, j: (-size / 2 + i * step, -size / 2 + j * step)
    verts, faces, places = [], [], {}
    for i in range(cells):
        for j in range(cells):
            face = []
            for a, b in ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)):
                if split or (a, b) not in places:
                    places[(a, b)] = len(verts)
                    x, y = at(a, b)
                    verts.append(Vector((x, y, z(x, y))))
                face.append(places[(a, b)])
            faces.append(face)
    m = matrix or Matrix.Identity(4)
    inv = m.inverted()
    if m.determinant() < 0:   # an artist's mirrored ground still looks up in Blender
        faces = [f[:1] + f[:0:-1] for f in faces]   # (the same diagonal of each quad)
    me = bpy.data.meshes.new(name)
    me.from_pydata([inv @ v for v in verts], [], faces)
    o = bpy.data.objects.new(name, me)
    o.matrix_world = m
    bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    return o


def house(name="house"):
    """A 6 x 4 m house turned 30 degrees: walls 0.4 m thick and hollow, a foundation 4 m deep
    and wider than the walls, a roof with eaves. Its origin is its base."""
    root = bpy.data.objects.new(name, None)
    bpy.context.scene.collection.objects.link(root)
    root.location, root.rotation_euler = AT, (0.0, 0.0, TURN)
    for part, size, center in (("front", (6.0, 0.4, 3.0), (0, -1.8, 1.5)), ("back", (6.0, 0.4, 3.0), (0, 1.8, 1.5)),
                               ("left", (0.4, 3.2, 3.0), (-2.8, 0, 1.5)), ("right", (0.4, 3.2, 3.0), (2.8, 0, 1.5)),
                               ("foundation", (6.4, 4.4, 4.0), (0, 0, -2.0)), ("roof", (7.6, 5.4, 0.2), (0, 0, 3.2))):
        add_box(f"{name}_{part}", size, center).parent = root
    bpy.context.view_layer.update()
    return root


def outside(x, y):
    """How far (x, y) is from the house's walls, 0 inside."""
    c, s = math.cos(-TURN), math.sin(-TURN)
    dx, dy = x - AT[0], y - AT[1]
    lx, ly = dx * c - dy * s, dx * s + dy * c
    return math.hypot(max(0.0, abs(lx) - 3.0), max(0.0, abs(ly) - 2.0))


def cast(o, x, y):
    """Blender's own ray, straight down: the height of `o` there, or None."""
    inv = o.matrix_world.inverted()
    start, end = inv @ Vector((x, y, 100.0)), inv @ Vector((x, y, -100.0))
    hit, place, _, _ = o.ray_cast(start, (end - start).normalized())
    return (o.matrix_world @ place).z if hit else None


def world(o):
    return [o.matrix_world @ v.co for v in o.data.vertices]


def coords(o):
    return [tuple(v.co) for v in o.data.vertices]


def slope(x, y):
    return 0.15 * x


def bumps(x, y):
    i, j = int(round(x * 4)), int(round(y * 4))
    return 0.08 * y + 0.012 * x * x + ((i * 7 + j * 13) % 5) * 0.025


LINE = [(-6.0, -12.0, 0.0), (-6.0, -4.0, 0.0), (-5.0, -1.0, 0.0), (-2.5, 1.5, 0.0), (1.0, 3.0, 0.0), (11.0, 3.0, 0.0)]


def digest(*objects):
    h = hashlib.sha256()
    for o in objects:
        for v in world(o):
            h.update(("%.4f,%.4f,%.4f;" % (v.x + 0.0, v.y + 0.0, v.z + 0.0)).encode())
    return h.hexdigest()[:16]


def refused(call, says):
    try:
        call()
    except (ValueError, RuntimeError) as e:
        return says in str(e), str(e)
    return False, "accepted"


def conform_gates(ns, report):
    conform, restore = ns["conform"], ns["restore"]
    clear_scene()
    g, h = grid("ground", 24.0, 48, slope), house()
    before = coords(g)
    untouched = scene_hash()
    dry = conform(g, h, margin=0.5, falloff=2.0, dry_run=True)
    report.gate("conform_dry_run_changes_nothing", scene_hash() == untouched and dry["moved"] > 0, dry["moved"])
    r = conform("ground", "house", margin=0.5, falloff=2.0)
    c, s = math.cos(TURN), math.sin(TURN)
    wanted = sorted((round(AT[0] + x * c - y * s, 2), round(AT[1] + x * s + y * c, 2)) for x in (-3, 3) for y in (-2, 2))
    got = sorted((round(x, 2), round(y, 2)) for x, y in r["outline"])
    report.gate("conform_outline_is_the_walls", got == wanted, {"got": got, "wanted": wanted})
    flat, far, probes = 0.0, 0, 0
    for i in range(91):
        for j in range(91):
            x, y = -8 + i * 0.2, -8 + j * 0.17
            if outside(x, y) <= 0.5:
                probes += 1
                flat = max(flat, abs(cast(g, x, y) - AT[2]))
    for (x, y, z), now in zip(before, coords(g)):
        far += outside(x, y) > 0.5 + 2.0 + 0.75 and now != (x, y, z)
    # No step: no edge steeper than the ground was plus the ease's steepest (smoothstep, 1.5 x).
    steep = max(abs(g.data.vertices[a].co.z - g.data.vertices[b].co.z) /
                math.dist(g.data.vertices[a].co[:2], g.data.vertices[b].co[:2]) for a, b in (e.vertices for e in g.data.edges))
    worst = max(abs(now[2] - was[2]) for was, now in zip(before, coords(g)))
    report.data["slope"] = {"steepest_edge": round(steep, 3), "largest_move": round(worst, 3), "deg": r["slope_deg"]}
    report.checks("conform_turned_house_on_a_slope", {
        "ground under the walls and the margin, Blender's ray": (flat, 0.0, 1e-4),
        "probes": (probes > 500, True, None),
        "vertices moved past margin + falloff": (far, 0, None),
        "reported height": (r["height"], AT[2], 1e-4),
        "reported gap": (r["gap"], 0.0, 1e-4),
        "reported uncovered": (r["uncovered"], 0.0, 0),
        "reported crushed": (r["crushed_faces"], 0, None),
        "steepest edge, rise over run": (steep <= 0.15 + 1.5 * worst / 2.0, True, None),
        "the steepest is a ramp, not a wall": (r["slope_deg"] < 60.0, True, None),
        "nothing moved sideways": (max(abs(a[0] - b[0]) + abs(a[1] - b[1]) for a, b in zip(before, coords(g))), 0.0, 0.0),
    })
    once = coords(g)
    again = conform(g, h, margin=0.5, falloff=2.0)
    report.gate("conform_twice_is_once", again["changed"] == 0 and coords(g) == once, again["changed"])
    back = restore(g)
    off = max(abs(a[2] - b[2]) for a, b in zip(before, coords(g)))
    report.gate("restore_gives_the_ground_back", off < 1e-5 and "trino_moved" not in g.data.attributes
                and back["restored"] == r["moved"], {"off": off, **back})

    report.gate("restore_forgets_the_operations", "trino_ground" not in g.data and "trino_moved" not in g.data.attributes,
                [list(g.data.keys()), list(g.data.attributes.keys())])

    # Only down, only up.
    low = conform(g, h, height=0.2, mode="lower", dry_run=True)
    up = conform(g, h, height=0.2, mode="raise", dry_run=True)
    report.checks("conform_raise_and_lower", {
        "lower raises": (low["max_raise"], 0.0, 0), "lower cuts": (low["max_cut"] > 0.1, True, None),
        "raise cuts": (up["max_cut"], 0.0, 0), "raise raises": (up["max_raise"] > 0.1, True, None),
    })

    # A footprint as points, concave, and a garden bed above the ground.
    ell = [(-6.0, -6.0), (-2.0, -6.0), (-2.0, -4.0), (-4.0, -4.0), (-4.0, -2.0), (-6.0, -2.0)]
    conform(g, ell, height=2.0, margin=0.0, falloff=1.0, name="bed")
    inside = [cast(g, x, y) for x, y in ((-5.9, -5.9), (-2.2, -5.0), (-5.0, -2.2), (-3.0, -4.2))]
    notch = cast(g, -2.2, -2.2)
    report.checks("conform_points_concave", {
        "in the L": (max(abs(v - 2.0) for v in inside), 0.0, 1e-4),
        "the notch is not filled flat": (notch < 1.9, True, None),
    })


def kept_gates(ns, report):
    conform = ns["conform"]
    clear_scene()
    g, h = grid("ground", 12.0, 24, slope), house()
    me = g.data
    uv = me.uv_layers.new(name="UVMap")
    uv.data.foreach_set("uv", [c for l in me.loops for c in (me.vertices[l.vertex_index].co.x, me.vertices[l.vertex_index].co.y)])
    paint = me.color_attributes.new("Color", 'FLOAT_COLOR', 'CORNER')
    paint.data.foreach_set("color", [((i * 37) % 97) / 97 for i in range(len(me.loops) * 4)])
    group = g.vertex_groups.new(name="grass")
    for v in me.vertices:
        group.add([v.index], (v.index % 7) / 7, 'REPLACE')
    g.shape_key_add(name="Basis")
    swell = g.shape_key_add(name="swell")
    for v in me.vertices:
        swell.data[v.index].co.z += (v.index % 3) * 0.1
    bpy.context.view_layer.update()

    def state():
        flat = [0.0] * (len(me.loops) * 2)
        me.uv_layers[0].data.foreach_get("uv", flat)
        col = [0.0] * (len(me.loops) * 4)
        me.color_attributes["Color"].data.foreach_get("color", col)
        keys = me.shape_keys.key_blocks
        return (flat, col, [[(w.group, w.weight) for w in v.groups] for v in me.vertices],
                [[tuple(k.data[i].co - keys[0].data[i].co) for i in range(len(me.vertices))] for k in keys[1:]],
                [k.name for k in keys], len(me.polygons), me.color_attributes.active_color.name)

    was, basis = state(), [tuple(d.co) for d in me.shape_keys.key_blocks[0].data]
    r = conform(g, h)
    now = state()
    shifted = sum(1 for a, k in zip(basis, me.shape_keys.key_blocks[0].data) if abs(a[2] - k.co.z) > 1e-3)
    offsets = max(abs(a - b) for x, y in zip(was[3][0], now[3][0]) for a, b in zip(x, y))
    report.checks("conform_keeps_paint_uvs_groups_and_keys", {
        "uvs": (now[0] == was[0], True, None), "colors": (now[1] == was[1], True, None),
        "groups": (now[2] == was[2], True, None), "shape key offsets": (offsets, 0.0, 1e-5),
        "keys and faces": (now[4:] == was[4:], True, None),
        "the basis shape moved with the ground": (shifted > 0 and r["moved"] > 0, True, None),
    })

    # The same ground, as objects placed in every way, gives the same places.
    clear_scene()
    plain, h = grid("plain", 12.0, 24, slope), house()
    conform(plain, h)
    wanted = world(plain)
    ways = {
        "scaled": Matrix.Diagonal((2.0, 0.5, 3.0, 1.0)),
        "turned and moved": Matrix.Translation((3, -2, 1)) @ Matrix.Rotation(math.radians(90), 4, 'Z'),
        "mirrored": Matrix.Diagonal((-1.0, 1.0, 1.0, 1.0)),
        "mirrored and leaning": Matrix.Rotation(0.3, 4, 'X') @ Matrix.Diagonal((1.0, -2.0, 1.0, 1.0)),
    }
    table = {}
    for name, m in ways.items():
        g = grid(name, 12.0, 24, slope, matrix=m)
        conform(g, h)
        table[name] = (max((a - b).length for a, b in zip(world(g), wanted)), 0.0, 1e-4)
    report.checks("conform_through_any_transform", table)

    # Split at every face, as an imported file is at its seams.
    g = grid("split", 12.0, 24, slope, split=True)
    conform(g, h)
    at = {}
    for v in world(g):
        at.setdefault((round(v.x, 4), round(v.y, 4)), []).append(v.z)
    crack = max(max(z) - min(z) for z in at.values())
    same = max(abs(at[(round(v.x, 4), round(v.y, 4))][0] - v.z) for v in wanted)
    report.checks("conform_split_seams_do_not_crack", {"crack": (crack, 0.0, 1e-6), "same as welded": (same, 0.0, 1e-5)})


def selection_and_refusals(ns, report):
    conform = ns["conform"]
    clear_scene()
    g = grid("ground", 12.0, 24, slope)
    for p in g.data.polygons:
        p.select = abs(p.center.x) < 2 and abs(p.center.y) < 2
    picked = sorted({v for p in g.data.polygons if p.select for v in p.vertices})
    mean = sum(g.data.vertices[i].co.z for i in picked) / len(picked)
    r = conform(g, margin=0.0, falloff=1.0, height=1.0, name="patch", dry_run=True)
    r2 = conform(g, margin=0.0, falloff=1.0, name="patch")
    level = max(abs(g.data.vertices[i].co.z - mean) for i in picked)
    report.checks("conform_the_selected_faces", {"to their mean": (level, 0.0, 1e-4), "reported": (r2["height"], mean, 1e-4),
                                                 "to a height": (r["height"], 1.0, 0), "no outline": (r2["outline"], None, None)})
    # Where a person selects them: in edit mode, which it stays in.
    ns["restore"](g)
    for v in g.data.vertices:
        v.select = v.index in picked
    for e in g.data.edges:
        e.select = all(i in picked for i in e.vertices)
    bpy.context.view_layer.objects.active = g
    bpy.ops.object.mode_set(mode='EDIT')
    r3 = conform(g, margin=0.0, falloff=1.0, height=1.0, name="patch")
    again = conform(g, margin=0.0, falloff=1.0, height=1.0, name="patch")
    beside = ns["road"](g, [(-5.0, -5.0, 0.0), (5.0, -5.0, 0.0)], width=1.0, heights="path", falloff=0.5, name="edit_road")
    mode = g.mode
    bpy.ops.object.mode_set(mode='OBJECT')
    level = max(abs(g.data.vertices[i].co.z - 1.0) for i in picked)
    report.checks("the_helpers_work_on_a_ground_in_edit_mode", {
        "level": (level, 0.0, 1e-4), "still in edit mode": (mode, "EDIT", None),
        "moved": (r3["moved"] > 0, True, None), "twice is once": (again["changed"], 0, None),
        "and a road": (beside["moved"] > 0 and "edit_road" in bpy.data.objects, True, None),
    })
    bpy.ops.object.mode_set(mode='EDIT')
    back = ns["restore"](g)
    mode = g.mode
    bpy.ops.object.mode_set(mode='OBJECT')
    report.gate("restore_in_edit_mode", back["restored"] > 0 and mode == "EDIT"
                and "trino_moved" not in g.data.attributes, back)

    h = house()
    table = {}
    for name, call, says in (
            ("a floating house", lambda: conform(g, h, height=20.0), "no wall crosses"),
            ("points without a height", lambda: conform(g, [(0, 0), (1, 0), (1, 1)]), "height="),
            ("itself", lambda: conform(g, g), "own footprint"),
            ("a wrong mode", lambda: conform(g, h, mode="up"), "both, raise or lower"),
            ("points without a name", lambda: conform(g, [(0, 0), (1, 0), (1, 1)], height=1.0), "name="),
            ("nothing of that name", lambda: ns["restore"](g, "barn"), "no operation named")):
        ok, msg = refused(call, says)
        table[name] = (ok or msg, True, None)
    g.modifiers.new("m", 'MIRROR')
    ok, msg = refused(lambda: conform(g, h), "modifiers")
    table["a mirror modifier"] = (ok or msg, True, None)
    report.checks("conform_refuses_with_the_reason", table)


def road_gates(ns, report):
    road, conform, restore = ns["road"], ns["conform"], ns["restore"]
    clear_scene()
    g = grid("ground", 30.0, 40, bumps)
    before = coords(g)
    untouched = scene_hash()
    dry = road(g, LINE, width=3.0, layer="Layers", dry_run=True)
    report.gate("road_dry_run_changes_nothing", scene_hash() == untouched and dry["moved"] > 0 and dry["weighted"] > 0,
                {k: dry[k] for k in ("moved", "weighted")})
    r = road(g, LINE, width=3.0, strip=(0.25, 0.5), repeat=2.0, border=1.0)
    ribbon = bpy.data.objects["road"]
    level = [cast(g, x, -8.0) for x in (-7.5, -6.75, -6.0, -5.25, -4.5)]
    least, most = math.inf, -math.inf
    for i in range(121):
        for j in range(151):
            x, y = -10 + i * 0.176, -13 + j * 0.121
            top = cast(ribbon, x, y)
            if top is not None:
                d = top - cast(g, x, y)
                least, most = min(least, d), max(most, d)
    up = min(p.normal.z for p in ribbon.data.polygons)
    uvs = [d.uv for d in ribbon.data.uv_layers[0].data]
    report.checks("road_lies_on_a_level_ground", {
        "level across, Blender's ray": (max(level) - min(level), 0.0, 1e-4),
        "ground under the ribbon at least half the lift": (least >= 0.01 - 1e-4, True, None),
        "ribbon floats at most": (most < 0.25, True, None),
        "reported clearance": (r["clearance"] >= 0.01 - 1e-4, True, None),
        "faces up": (up > 0.9, True, None),
        "v is the strip": ((min(u.y for u in uvs), max(u.y for u in uvs)), (0.25, 0.5), 1e-6),
        "u runs about the length": (abs(max(u.x for u in uvs) - r["length"] / 2.0) < 0.05 * r["length"], True, None),
        "triangles": (len(ribbon.data.polygons), r["triangles"], None),
    })
    a = g.data.color_attributes["Layers"]
    at = {l.vertex_index: a.data[i].color[0] for i, l in enumerate(g.data.loops)}
    near = [at[v.index] for v in g.data.vertices if abs(v.co.y + 8) < 0.4 and abs(abs(v.co.x + 6) - 1.5) < 0.01]
    far = [at[v.index] for v in g.data.vertices if v.co.x < -10 and v.co.y < 0]
    white = g.data.color_attributes["Color"]
    report.checks("road_weighs_the_layer_at_its_borders", {
        "at the edge": (bool(near) and min(near) > 0.999, True, None), "far": (max(far), 0.0, 0),
        "a ground without colors stays white": (min(white.data[i].color[0] for i in range(len(white.data))), 1.0, 0),
        "and it is what is exported": (g.data.color_attributes.active_color.name, "Color", None),
        "counted": (r["weighted"] > 0, True, None),
    })
    report.data["road"] = r
    report.data["pipeline"] = digest(g, ribbon)
    once, made = coords(g), ns["_ground_digest"](ribbon)
    again = road(g, LINE, width=3.0, strip=(0.25, 0.5), repeat=2.0, border=1.0)
    report.checks("road_twice_is_once", {
        "ground": (coords(g) == once, True, None), "changed": (again["changed"], 0, None),
        "weighted": (again["weighted"], r["weighted"], None),
        "ribbon": (ns["_ground_digest"](bpy.data.objects["road"]) == made, True, None),
        "one object": (sum(o.name.startswith("road") for o in bpy.data.objects), 1, None),
    })

    # Hand work on the ribbon is not thrown away.
    ribbon = bpy.data.objects["road"]
    ribbon.data.color_attributes.new("grime", 'FLOAT_COLOR', 'POINT')
    ok, msg = refused(lambda: road(g, LINE, width=3.0), "edited by hand")
    table = {"painted ribbon": (ok or msg, True, None)}
    road(g, LINE, width=3.0, strip=(0.25, 0.5), repeat=2.0, border=1.0, replace=True)
    table["replace=True"] = (len(bpy.data.objects["road"].data.color_attributes), 0, None)
    ok, msg = refused(lambda: road(g, LINE, width=3.0, name="ground"), "is not a road this made")
    table["another object's name"] = (ok or msg, True, None)
    report.checks("road_keeps_hand_work", table)

    restore(g)
    off = max(abs(a[2] - b[2]) for a, b in zip(before, coords(g)))
    report.gate("restore_after_a_road", off < 1e-5, off)

    # Paint that was there stays, and the ground may be left alone.
    clear_scene()
    g = grid("ground", 30.0, 40, bumps)
    paint = g.data.color_attributes.new("Layers", 'BYTE_COLOR', 'POINT')
    paint.data.foreach_set("color", [0.5] * (len(g.data.vertices) * 4))
    held = [tuple(d.color) for d in paint.data]
    before = coords(g)
    r = road(g, LINE, width=3.0, flatten=0.0, channel=1, across=6)
    now = [tuple(d.color) for d in g.data.color_attributes["Layers"].data]
    ribbon = bpy.data.objects["road"]
    least = min(cast(ribbon, x, y) - cast(g, x, y) for x, y in ((-6 + i * 0.07, -11 + j * 0.31) for i in range(-20, 21) for j in range(20)))
    report.checks("road_follows_and_keeps_paint", {
        "ground": (coords(g) == before, True, None),
        "never under the ground": (least >= 0.01 - 1e-4, True, None),
        "raised where it would be": (r["raised_to_clear"] > 0, True, None),
        "other channels": (all(a[0] == b[0] and a[2] == b[2] for a, b in zip(held, now)), True, None),
        "never lowered": (all(b[1] >= a[1] for a, b in zip(held, now)), True, None),
        "raised at the border": (max(b[1] for b in now), 1.0, 0),
        "attribute kept its kind": ((paint := g.data.color_attributes["Layers"]) and (paint.data_type, paint.domain), ("BYTE_COLOR", "POINT"), None),
    })

    again = road(g, LINE, width=3.0, flatten=0.0, channel=1, across=6)
    report.gate("road_twice_on_byte_colors", again["changed"] == 0
                and now == [tuple(d.color) for d in g.data.color_attributes["Layers"].data], again["changed"])
    ns["restore"](g)
    report.gate("restore_takes_the_paint_back", held == [tuple(d.color) for d in g.data.color_attributes["Layers"].data],
                sum(a != tuple(d.color) for a, d in zip(held, g.data.color_attributes["Layers"].data)))

    loop = [(-8, -8, 0), (8, -8, 0), (10, -6, 0), (10, 6, 0), (8, 8, 0), (-8, 8, 0), (-10, 6, 0), (-10, -6, 0)]
    r = road(g, loop, width=2.0, closed=True, repeat=3.0, name="ring", layer=None)
    ring = bpy.data.objects["ring"]
    end = max(d.uv.x for d in ring.data.uv_layers[0].data)
    report.checks("road_closed", {
        "u ends on a whole repeat": (end, round(end), 1e-4),
        "about a repeat each 3 m": (abs(end - r["length"] / 3.0) <= 1.0, True, None),
        "a face for every place": (r["triangles"], r["places"] * 4 * 2, None),
        "nothing painted": ("weighted" in r, False, None),
    })

    # Across a hole in the ground, and what cannot be a road.
    for p in g.data.polygons:
        p.select = abs(p.center.y + 8) < 2 and abs(p.center.x + 6) < 3
    bm = bmesh.new()
    bm.from_mesh(g.data)
    bmesh.ops.delete(bm, geom=[f for f in bm.faces if f.select], context='FACES')
    bm.to_mesh(g.data)
    bm.free()
    ok, msg = refused(lambda: road(g, LINE, width=3.0, name="b"), "heights='path'")
    r = road(g, [(x, y, 1.5) for x, y, _ in LINE], width=3.0, heights="path", name="b")
    table = {"a hole in the ground": (ok or msg, True, None), "the line's heights cross it": (r["off_ground"] > 0, True, None),
             "a road laid before does not stop it, and says it lost its ground":
                 (any("'ring'" in w and "any more" in w for w in r["warnings"]), True, None)}
    for name, line, says in (("a hairpin", [(0, 0, 0), (8, 0, 0), (0, 0.5, 0)], "turns back"),
                             ("a tight bend", [(0, 0, 0), (4, 0, 0), (4.3, 0.3, 0), (4.3, 4, 0)], "tighter than half"),
                             ("one place", [(0, 0, 0), (0, 0, 5)], "two places")):
        ok, msg = refused(lambda: road(g, line, width=3.0, name="c"), says)
        table[name] = (ok or msg, True, None)
    table["nothing left behind"] = (bpy.data.objects.get("c") is None, True, None)
    report.checks("road_refuses_with_the_reason", table)


def road_through_any_transform(ns, report):
    """The same road on a ground placed every way, with paint, groups and a shape key."""
    def made(name, m):
        clear_scene()
        g = grid(name, 30.0, 40, bumps, matrix=m)
        group = g.vertex_groups.new(name="grass")
        group.add(list(range(0, len(g.data.vertices), 3)), 0.5, 'REPLACE')
        g.shape_key_add(name="Basis")
        swell = g.shape_key_add(name="swell")
        for v in g.data.vertices:
            swell.data[v.index].co.x += (v.index % 3) * 0.1
        bpy.context.view_layer.update()
        keys = g.data.shape_keys.key_blocks
        offsets = lambda: [tuple(b.co - a.co) for a, b in zip(keys[0].data, keys[1].data)]
        held = (offsets(), [[(w.group, w.weight) for w in v.groups] for v in g.data.vertices])
        ns["road"](g, LINE, width=3.0, border=1.0)
        kept = max(abs(a - b) for x, y in zip(held[0], offsets()) for a, b in zip(x, y)) < 1e-5 \
            and held[1] == [[(w.group, w.weight) for w in v.groups] for v in g.data.vertices]
        return world(g), world(bpy.data.objects["road"]), kept
    plain = made("plain", None)
    table = {"plain keeps keys and groups": (plain[2], True, None)}
    for name, m in (("scaled", Matrix.Diagonal((2.0, 0.5, 3.0, 1.0))),
                    ("turned and moved", Matrix.Translation((3, -2, 1)) @ Matrix.Rotation(math.radians(90), 4, 'Z')),
                    ("mirrored", Matrix.Diagonal((-1.0, 1.0, 1.0, 1.0)))):
        ground, ribbon, kept = made(name, m)
        table[name] = (max((a - b).length for a, b in zip(ground + ribbon, plain[0] + plain[1])), 0.0, 1e-4)
        table[name + " keeps keys and groups"] = (kept, True, None)
    report.checks("road_through_any_transform", table)


def walls(ns, report):
    """A retaining wall in the ground's own mesh: cut down when in reach, and said."""
    clear_scene()
    g = grid("ground", 12.0, 24, lambda x, y: 3.0 if x >= 3.0 else 0.0)
    line = [(0.0, -5.0, 0.0), (0.0, 5.0, 0.0)]
    near = ns["road"](g, line, width=2.0, heights="path", margin=0.3, falloff=3.0, dry_run=True)
    far = ns["road"](g, line, width=2.0, heights="path", margin=0.0, falloff=0.3, dry_run=True)
    report.checks("a_wall_in_reach_is_said", {
        "in reach": (near["walls_changed"] > 0 and any("retaining wall" in w for w in near["warnings"]), True, None),
        "cut": (near["max_cut"] > 0.5, True, None),
        "out of reach": (far["walls_changed"], 0, None),
        "not cut": (far["max_cut"], 0.0, 0),
    })


def pads_and_roads(ns, report):
    """A house and a road beside it, in either order: the floor stays level."""
    road, conform = ns["road"], ns["conform"]
    beside = [(-9.0, -7.0, 1.0), (9.0, 3.4, 1.0)]

    def under_house(g):
        worst = 0.0
        for i in range(121):
            for j in range(121):
                x, y = -8 + i * 0.15, -8 + j * 0.13
                if outside(x, y) == 0.0:
                    worst = max(worst, abs(cast(g, x, y) - AT[2]))
        return worst

    def clear_of(g):
        ribbon = bpy.data.objects["road"]
        gaps = (cast(ribbon, x, y) for x, y in ((-9 + i * 0.083, -7 + j * 0.083) for i in range(217) for j in range(126)))
        spots = ((-9 + i * 0.083, -7 + j * 0.083) for i in range(217) for j in range(126))
        return min(top - cast(g, x, y) for top, (x, y) in zip(gaps, spots) if top is not None)

    clear_scene()
    g, h = grid("ground", 24.0, 48, slope), house()
    conform(g, h)
    pad = [i for i, v in enumerate(g.data.vertices) if outside(v.co.x, v.co.y) <= 0.5]
    held = [g.data.vertices[i].co.z for i in pad]
    road(g, beside, width=3.0, heights="path", falloff=3.0)
    now = [g.data.vertices[i].co.z for i in pad]
    report.checks("road_after_conform_keeps_the_pad", {
        "pad vertices": (held == now and len(held) > 20, True, None),
        "floor": (under_house(g), 0.0, 1e-4),
        "ribbon over the pad": (clear_of(g) >= 0.01 - 1e-4, True, None),
    })

    clear_scene()
    g, h = grid("ground", 24.0, 48, slope), house()
    road(g, beside, width=3.0, heights="path", falloff=3.0)
    r = conform(g, h)
    report.checks("conform_after_road_lays_the_road_again", {
        "floor": (under_house(g), 0.0, 1e-4),
        "ribbon over the pad": (clear_of(g) >= 0.01 - 1e-4, True, None),
        "no earlier pad": (r["pads_moved"], 0, None),
    })

    # Two houses too close for the ground between them: the report says so.
    other = conform(g, [(3.0, -1.0), (7.0, -1.0), (7.0, 3.0), (3.0, 3.0)], height=2.5, name="shed")
    report.gate("conform_over_another_pad_warns", other["pads_moved"] > 0
                and any("earlier pad" in w for w in other["warnings"]), other["pads_moved"])


def state_of(*objects):
    """Where every vertex is, and every painted value."""
    out = []
    for o in objects:
        out.append([tuple(v) for v in world(o)])
        for a in sorted(o.data.color_attributes, key=lambda a: a.name):
            out.append([tuple(d.color) for d in a.data])
    return out


def apart(a, b):
    """The largest difference between two states; infinite when they are not alike."""
    if [len(x) for x in a] != [len(x) for x in b]:
        return math.inf
    return max((abs(p - q) for x, y in zip(a, b) for u, v in zip(x, y) for p, q in zip(u, v)), default=0.0)


def again_with_other_arguments(ns, report):
    """A house moved, lowered, given a smaller margin, removed; a road moved: each gives what a
    first run with those arguments gives on a fresh ground."""
    road, conform, restore = ns["road"], ns["conform"], ns["restore"]
    beside = [(-9.0, -7.0, 1.0), (9.0, 3.4, 1.0)]
    other = [(-9.0, 8.0, 0.5), (9.0, -2.0, 0.5)]
    square = [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)]

    def fresh(*steps, ground=slope):
        clear_scene()
        g = grid("ground", 24.0, 48, ground)
        for step in steps:
            step(g)
        return g

    def moved_house(g, to):
        h = bpy.data.objects.get("house") or house()
        h.location = to
        bpy.context.view_layer.update()
        conform(g, h)

    first, second = lambda g: moved_house(g, AT), lambda g: moved_house(g, (-4.0, 3.0, 0.4))
    r = lambda line: lambda g: road(g, line, width=3.0, heights="path", falloff=3.0)
    cases = {
        "the house moved": ([first, second], [second], slope),
        "lower": ([lambda g: conform(g, square, height=2.0, name="a"), lambda g: conform(g, square, height=0.5, name="a")],
                  [lambda g: conform(g, square, height=0.5, name="a")], lambda x, y: 0.0),
        "a smaller margin and falloff": ([lambda g: conform(g, square, height=2.0, margin=3.0, falloff=4.0, name="a"),
                                          lambda g: conform(g, square, height=2.0, margin=0.2, falloff=1.0, name="a")],
                                         [lambda g: conform(g, square, height=2.0, margin=0.2, falloff=1.0, name="a")], slope),
        "the house moved beside a road": ([first, r(beside), second], [second, r(beside)], slope),
        "the road moved": ([first, r(beside), r(other)], [first, r(other)], slope),
    }
    table = {}
    for name, (steps, wanted, ground) in cases.items():
        g = fresh(*wanted, ground=ground)
        want = state_of(g, *([bpy.data.objects["road"]] if "road" in bpy.data.objects else []))
        g = fresh(*steps, ground=ground)
        got = state_of(g, *([bpy.data.objects["road"]] if "road" in bpy.data.objects else []))
        table[name] = (apart(got, want), 0.0, 1e-4)
    g = fresh(r(beside))
    want = state_of(g, bpy.data.objects["road"])
    g = fresh(first, r(beside))
    gone = restore(g, "house")
    table["the house removed"] = (apart(state_of(g, bpy.data.objects["road"]), want), 0.0, 1e-4)
    table["and it says so"] = ((gone["removed"], gone["left"]), (["house"], ["road"]), None)
    report.checks("a_second_run_is_a_first_run_of_its_arguments", table)

    # What a person did by hand since, away from the house, stays through another run.
    g = fresh(first, ground=slope)
    far = max(range(len(g.data.vertices)), key=lambda i: g.data.vertices[i].co.x)
    g.data.vertices[far].co.z += 0.7
    held = g.data.vertices[far].co.z
    second(g)
    report.gate("hand_work_outside_stays", abs(g.data.vertices[far].co.z - held) < 1e-6, g.data.vertices[far].co.z - held)

    # A finer mesh, as the report asks for, is levelled again from the untouched ground.
    clear_scene()
    g = grid("ground", 24.0, 24, slope)
    conform(g, square, height=2.0, name="a")
    bm = bmesh.new()
    bm.from_mesh(g.data)
    bmesh.ops.subdivide_edges(bm, edges=bm.edges, cuts=1, use_grid_fill=True)
    bm.to_mesh(g.data)
    bm.free()
    conform(g, square, height=2.0, name="a")
    level = max(abs(cast(g, x, y) - 2.0) for x in (-2.4, -1.1, 0.3, 1.9) for y in (-2.4, 0.2, 2.4))
    restore(g)
    off = max(abs(v.z - slope(v.x, v.y)) for v in world(g))
    report.checks("a_subdivided_ground_is_replayed", {"level": (level, 0.0, 1e-4), "restored": (off, 0.0, 1e-4)})


def applied_transforms(ns, report):
    conform, restore = ns["conform"], ns["restore"]
    clear_scene()
    g = grid("ground", 24.0, 48, slope, matrix=Matrix.Rotation(0.4, 4, 'Z') @ Matrix.Diagonal((2.0, 0.5, 3.0, 1.0)))
    h = house()
    before = state_of(g)
    conform(g, h)
    done = state_of(g)
    for o in bpy.data.objects:
        o.select_set(o == g)
    bpy.context.view_layer.objects.active = g
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    again = conform(g, h)
    table = {"applied, and nothing to do": (again["changed"], 0, None), "the same places": (apart(state_of(g), done), 0.0, 1e-4)}
    restore(g)
    table["restored where it was"] = (apart(state_of(g), before), 0.0, 1e-4)
    # Only turned and scaled, not applied: the heights go with the object.
    conform(g, h)
    g.scale = (1.0, 1.0, 2.0)
    bpy.context.view_layer.update()
    restore(g)
    table["scaled after, and restored"] = (max(abs(v.co.z - slope(w[0], w[1])) for v, w in zip(g.data.vertices, before[0])), 0.0, 1e-3)
    report.checks("restore_after_the_transform_is_applied", table)


def quads(name, verts, faces):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    return o


def rect(xs, ys, z, start=0):
    verts = [(x, y, z(x, y)) for x in xs for y in ys]
    n = len(ys)
    faces = [[start + i * n + j, start + (i + 1) * n + j, start + (i + 1) * n + j + 1, start + i * n + j + 1]
             for i in range(len(xs) - 1) for j in range(n - 1)]
    return verts, faces


def overhangs(ns, report):
    """A bridge deck 5 m over the ground stays; a bank 5 m high with nothing under it is cut."""
    ticks = [-8.0 + 0.5 * i for i in range(33)]
    low, faces = rect(ticks, ticks, lambda x, y: 0.0)
    deck, more = rect([-6.0 + i for i in range(13)], [-1.0, 0.0, 1.0], lambda x, y: 5.0, start=len(low))
    clear_scene()
    g = quads("ground", low + deck, faces + more)
    held = [tuple(v.co) for v in g.data.vertices][len(low):]
    r = ns["road"](g, [(0.0, -7.0, 0.3), (0.0, 7.0, 0.3)], width=3.0, heights="path")
    under = [cast_low(g, x, y) for x in (-1.0, 0.0, 1.0) for y in (-3.0, 0.0, 3.0)]
    c = ns["conform"](g, [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)], height=-0.4, name="pit")
    floor = cast_low(g, 0.5, 0.5)
    report.checks("a_deck_over_the_ground_stays", {
        "the road's ground": (max(abs(h - 0.3) for h in under), 0.0, 1e-4),
        "the floor under it": (floor, -0.4, 1e-4),
        "the deck": ([tuple(v.co) for v in g.data.vertices][len(low):] == held, True, None),
        "counted": ((r["overhangs"] > 0, c["overhangs"] > 0), (True, True), None),
        "said": (any("bridge" in w for w in c["warnings"]), True, None),
    })
    clear_scene()
    bank = quads("ground", *rect(ticks, ticks, lambda x, y: 5.0 if x >= 2.0 else 0.0))
    r = ns["road"](bank, [(4.0, -7.0, 0.0), (4.0, 7.0, 0.0)], width=2.0, heights="path")
    report.checks("a_bank_with_nothing_under_it_is_cut", {"cut": (r["max_cut"], 5.0, 1e-4), "no overhang": (r["overhangs"], 0, None)})


def cast_low(o, x, y):
    """The lowest ground at (x, y): a ray from under the deck."""
    inv = o.matrix_world.inverted()
    start, end = inv @ Vector((x, y, 3.0)), inv @ Vector((x, y, -100.0))
    hit, place, _, _ = o.ray_cast(start, (end - start).normalized())
    return (o.matrix_world @ place).z if hit else None


def tiles(ns, report):
    """A ground in two objects, and a house near their border."""
    conform, road = ns["conform"], ns["road"]
    ys = [-12.0 + 0.5 * i for i in range(49)]
    left, right = ys[:25], ys[24:]
    near = [(-4.0, -2.0), (-0.3, -2.0), (-0.3, 2.0), (-4.0, 2.0)]
    line = [(-9.0, -7.0, 1.0), (9.0, 3.4, 1.0)]

    def both(*steps):
        clear_scene()
        pair = [quads("west", *rect(left, ys, slope)), quads("east", *rect(right, ys, slope))]
        for step in steps:
            step(pair)
        return pair

    def whole(*steps):
        clear_scene()
        g = quads("whole", *rect(ys, ys, slope))
        for step in steps:
            step(g)
        return {(round(v.x, 4), round(v.y, 4)): v.z for v in world(g)}

    steps = (lambda g: conform(g, near, height=2.0, name="a"), lambda g: road(g, line, width=3.0, heights="path"))
    want = whole(*steps)
    pair = both(*steps)
    got = [((round(v.x, 4), round(v.y, 4)), v.z) for o in pair for v in world(o)]
    seam = {}
    for at, z in got:
        seam.setdefault(at, []).append(z)
    r = conform(pair, near, height=2.5, name="a", dry_run=True)
    ok, msg = refused(lambda: conform(pair[0], near, height=2.0, name="a"), "pass them all")
    report.checks("a_ground_in_two_objects", {
        "as one ground": (max(abs(want[at] - z) for at, z in got), 0.0, 1e-4),
        "no crack": (max(max(v) - min(v) for v in seam.values()), 0.0, 1e-5),
        "the report names both": (r["ground"], ["west", "east"], None),
        "no open border inside": (any("open border" in w for w in r["warnings"]), False, None),
        "one of the two is refused": (ok or msg, True, None),
    })
    pair = both()
    alone = conform(pair[0], near, height=2.0, name="a")
    report.gate("a_moved_open_border_is_said", any("open border" in w for w in alone["warnings"]), alone["warnings"])


def exported(ns, report, out_dir):
    """The layer's weights reach the file: the .glb is read back."""
    clear_scene()
    g = grid("ground", 12.0, 24, slope)
    g.data.materials.append(bpy.data.materials.new("soil"))
    ns["road"](g, [(-5.0, 0.0, 0.0), (5.0, 0.0, 0.0)], width=2.0, heights="path")
    table = {}
    for label, extra, wanted in (("as it is", {}, True), ("the active color only", {"all_colors": False}, False)):
        path = os.path.join(out_dir, "ground_export.glb")
        ns["export_glb"](["ground"], path, animations=False, nla=False, **extra)
        data = open(path, "rb").read()
        n = int.from_bytes(data[12:16], "little")
        doc = json.loads(data[20:20 + n])
        attributes = doc["meshes"][0]["primitives"][0]["attributes"]
        table[label + ": a second color"] = ("COLOR_1" in attributes, wanted, None)
        if wanted and "COLOR_1" in attributes:
            a = doc["accessors"][attributes["COLOR_1"]]
            view = doc["bufferViews"][a["bufferView"]]
            kind = {5121: (np.uint8, 255.0), 5123: (np.uint16, 65535.0), 5126: (np.float32, 1.0)}[a["componentType"]]
            start = 20 + n + 8 + view.get("byteOffset", 0) + a.get("byteOffset", 0)
            values = np.frombuffer(data, dtype=kind[0], count=a["count"] * 4, offset=start).reshape(-1, 4) / kind[1]
            table["weights in its first channel"] = ((float(values[:, 0].max()), float(values[:, 0].min())), (1.0, 0.0), 1e-3)
        os.remove(path)
    report.checks("the_weights_are_exported", table)


def corners_and_crossings(ns, report):
    road = ns["road"]
    clear_scene()
    g = grid("ground", 30.0, 60, bumps)
    corner = [(-8.0, -6.0, 0.0), (2.0, -6.0, 0.0), (2.0, 8.0, 0.0)]
    r = road(g, corner, width=4.0, layer=None)
    ribbon = bpy.data.objects["road"]
    inner = [v.co for v in ribbon.data.vertices if abs(v.co.x - 0.0) < 1e-4 and abs(v.co.y + 4.0) < 1e-4]
    report.checks("a_square_corner_is_a_road", {
        "no face folds over": (min(p.normal.z for p in ribbon.data.polygons) > 0.8, True, None),
        "one inner corner": (len(inner), 1, None),
        "triangles": (len(ribbon.data.polygons), r["triangles"], None),
        "never under the ground": (r["clearance"] >= 0.01 - 1e-4, True, None),
        "nothing crossed": ((r["self_overlap_at"], r["crosses"]), (None, []), None),
    })
    second = road(g, [(-8.0, 2.0, 0.0), (10.0, 2.0, 0.0)], width=2.0, name="side", layer=None)
    eight = road(g, [(-8.0, -12.0, 0.0), (8.0, -8.0, 0.0), (8.0, -12.0, 0.0), (-8.0, -8.0, 0.0)],
                 width=1.0, name="knot", layer=None, heights="path")
    report.checks("crossings_are_said", {
        "over another road": ((second["crosses"], any("crossings" in w for w in second["warnings"])), (["road"], True), None),
        "over itself": (eight["self_overlap_at"] is not None and any("over itself" in w for w in eight["warnings"]), True, None),
    })


def long_faces_and_big_cells(ns, report):
    """Faces far longer than the rest are levelled whole, and do not fill the grid."""
    clear_scene()
    ys = [-6.0 + 0.5 * i for i in range(25)]
    g = quads("ground", *rect([-400.0, 0.25, 400.0], ys, lambda x, y: 0.05 * y))
    ns["conform"](g, [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)], height=1.0, margin=0.0, falloff=1.0, name="a")
    ends = [v.z for v in world(g) if abs(v.x) > 300 and abs(v.y) <= 1.0]
    grid_ = ns["_GroundGrid"]([(0.0, 0.0, 1000.0, 1000.0), (0.0, 0.0, 1.0, 1.0)], 0.5)
    report.checks("long_faces", {
        "level to their far ends": (max(abs(z - 1.0) for z in ends), 0.0, 1e-4),
        "a wide one is looked at everywhere": ((grid_.wide, len(grid_.cells) < 20), ([0], True), None),
        "and found": ((0 in grid_.at(700.0, 700.0), 0 in grid_.within(5.0, 5.0, 6.0, 6.0)), (True, True), None),
    })


def pipeline(ns):
    """A house, then a road past it: the heights, as a digest."""
    clear_scene()
    g, h = grid("ground", 30.0, 40, bumps), house()
    ns["conform"](g, h, offset=-0.05)
    ns["road"](g, LINE, width=3.0, border=1.0)
    return digest(g, bpy.data.objects["road"])


def main(out_dir, render, report):
    ns = load_tools(out_dir, "ground_tools.py", "trino_export.py")
    conform_gates(ns, report)
    kept_gates(ns, report)
    selection_and_refusals(ns, report)
    road_gates(ns, report)
    road_through_any_transform(ns, report)
    walls(ns, report)
    pads_and_roads(ns, report)
    again_with_other_arguments(ns, report)
    applied_transforms(ns, report)
    overhangs(ns, report)
    tiles(ns, report)
    exported(ns, report, out_dir)
    corners_and_crossings(ns, report)
    long_faces_and_big_cells(ns, report)
    first, second = pipeline(ns), pipeline(ns)
    report.gate("same_ground_same_bytes", first == second, [first, second])
    report.gate("the_stored_heights", first == EXPECTED, {"got": first, "stored": EXPECTED})


smoke_main(main)
