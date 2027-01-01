# The old town kit (issue #370): the original modular parts of `kits/old_town.kit.ron`,
# built from code and finished with the building helpers of arch_tools.py (#371).
#
#   blender --background --factory-startup --python tools/blender/old_town_kit.py -- [--only a,b] [--no-render]
#   (or: cargo xtask blender old-town [--only a,b] [--no-render])
#
# Writes assets/shared/models/old_town/<part>.glb, gates each with the engine's bake
# (`cargo xtask model inspect`) against a triangle budget, and renders QA sheets into
# target/blender_old_town/. Prints one `TRINO_BLENDER_MODELS {...}` JSON line. Original
# work of this project, CC0-1.0.
#
# How a part is built (the rules `cargo xtask kit check` holds it to):
#   - its origin is the middle of its footprint's floor, cells of 3 x 3 x 3 m;
#   - a wall is a plan (seen from above) pushed up, so every end that meets a neighbor
#     has one and the same outline;
#   - faces nobody can see are not built, and no two faces lie in one plane and overlap;
#   - `snap.<type>` empties sit on the 0.75 m grid and face out (the empty's -Y).
import bmesh, bpy, json, math, os, sys, traceback
from mathutils import Matrix, Vector

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
OUT = os.path.join(REPO, "assets", "shared", "models", "old_town")

PLASTER = (214, 198, 164)
STONE, STONE_DARK, STONE_LIGHT = (132, 124, 112), (98, 92, 84), (158, 150, 136)
TIMBER, TIMBER_DARK = (104, 70, 44), (72, 48, 30)
TILE, TILE_DARK = (156, 66, 50), (124, 50, 40)
GLASS, DOOR, FLOOR = (62, 82, 104), (112, 74, 42), (142, 112, 82)

PITCH = math.tan(math.radians(35.0))
ROOF_THICK = 0.12
PLINTH, BODY, FOOT = 0.25, 0.2, 0.4  # a wall's half thicknesses and its plinth's height
ROOF_LIFT = BODY * PITCH


def T(p):
    """Trino (Y-up, +Z front) -> Blender (Z-up, front = -Y)."""
    return (p[0], -p[2], p[1])


def _lin(c):
    c = c / 255.0
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def _newell(pts):
    n = [0.0, 0.0, 0.0]
    for a, b in zip(pts, pts[1:] + pts[:1]):
        n[0] += (a[1] - b[1]) * (a[2] + b[2])
        n[1] += (a[2] - b[2]) * (a[0] + b[0])
        n[2] += (a[0] - b[0]) * (a[1] + b[1])
    return n


class Model:
    """Faces in Trino coordinates, each wound to face `out`, one color each."""

    def __init__(self):
        self.faces = []

    def poly(self, pts, rgb, out):
        pts = list(pts)
        n = _newell(pts)
        if n[0] * out[0] + n[1] * out[1] + n[2] * out[2] < 0:
            pts.reverse()
        self.faces.append((pts, rgb))

    def plan(self, outline, y0, y1, rgb, top=True, bottom=False, skip=()):
        """A plan (x, z corners, going round) pushed up from y0 to y1. `skip`: the
        edges (by index of their first corner) that get no side face."""
        area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(outline, outline[1:] + outline[:1]))
        turn = 1.0 if area > 0 else -1.0
        for i, (a, b) in enumerate(zip(outline, outline[1:] + outline[:1])):
            if i in skip:
                continue
            out = ((b[1] - a[1]) * turn, 0.0, -(b[0] - a[0]) * turn)
            self.poly([(a[0], y0, a[1]), (b[0], y0, b[1]), (b[0], y1, b[1]), (a[0], y1, a[1])], rgb, out)
        if top:
            self.poly([(x, y1, z) for x, z in outline], rgb, (0, 1, 0))
        if bottom:
            self.poly([(x, y0, z) for x, z in outline], rgb, (0, -1, 0))

    def box(self, x0, x1, y0, y1, z0, z1, rgb, top=True, bottom=False, skip=()):
        """`skip` names sides: '-z' (0), '+x' (1), '+z' (2), '-x' (3)."""
        at = {"-z": 0, "+x": 1, "+z": 2, "-x": 3}
        self.plan([(x0, z0), (x1, z0), (x1, z1), (x0, z1)], y0, y1, rgb, top, bottom,
                  tuple(at[s] for s in skip))

    def build(self, name):
        me = bpy.data.meshes.new(name)
        bm = bmesh.new()
        col = bm.loops.layers.float_color.new("Col")
        for pts, rgb in self.faces:
            f = bm.faces.new([bm.verts.new(T(p)) for p in pts])
            lin = tuple(_lin(v) for v in rgb) + (1.0,)
            for loop in f.loops:
                loop[col] = lin
        bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=1e-4)
        for f in bm.faces:
            f.smooth = False
        bm.to_mesh(me)
        bm.free()
        me.color_attributes.active_color = me.color_attributes["Col"]
        me.color_attributes.render_color_index = me.color_attributes.active_color_index
        o = bpy.data.objects.new(name, me)
        bpy.context.scene.collection.objects.link(o)
        return o


# The turn (an empty's rotation) that points its -Y along a Trino direction.
FACING = {
    "+x": ('Z', 90.0), "-x": ('Z', -90.0), "+y": ('X', -90.0), "-y": ('X', 90.0),
    "+z": ('Z', 0.0), "-z": ('Z', 180.0),
}


def sockets(o, places):
    """`places`: (socket type, Trino position, facing). A type used twice gets a number."""
    used = {}
    for kind, pos, facing in places:
        n = used.get(kind, 0)
        used[kind] = n + 1
        e = bpy.data.objects.new(f"snap.{kind}" if n == 0 else f"snap.{kind}.{n:03d}", None)
        bpy.context.scene.collection.objects.link(e)
        e.empty_display_size = 0.2
        e.parent = o
        axis, degrees = FACING[facing]
        e.matrix_basis = Matrix.Translation(T(pos)) @ Matrix.Rotation(math.radians(degrees), 4, axis)
    bpy.context.view_layer.update()


# ---- walls -------------------------------------------------------------------
def wall_piece(m, x0, x1, rgb, plinth=True):
    """The wall from x0 to x1 over the ground: plinth and body, with both ends."""
    if plinth:
        m.box(x0, x1, 0.0, FOOT, -PLINTH, PLINTH, STONE)
    m.box(x0, x1, FOOT, 3.0, -BODY, BODY, rgb)


def lintel(m, x0, x1, y, rgb):
    """Over an opening: its ends are inside the wall beside it, its underside shows."""
    m.box(x0, x1, y, 3.0, -BODY, BODY, rgb, bottom=True, skip=("-x", "+x"))


def wall_sockets(o):
    sockets(o, [("side", (1.5, 0.0, 0.0), "+x"), ("side", (-1.5, 0.0, 0.0), "-x"),
                ("top", (0.0, 3.0, 0.0), "+y"), ("bottom", (0.0, 0.0, 0.0), "-y"),
                ("face", (0.0, 2.25, 0.0), "+z")])


def wall_a(name):
    m = Model()
    wall_piece(m, -1.5, 1.5, PLASTER)
    o = m.build(name)
    wall_sockets(o)
    return o


def wall_b(name):
    m = Model()
    wall_piece(m, -1.5, 1.5, PLASTER)
    # Timber on the front: posts, and a rail between them (no two overlap).
    for x in (-1.35, -0.075, 1.2):
        m.box(x, x + 0.15, FOOT, 3.0, BODY, 0.24, TIMBER, skip=("-z",))
    for x0, x1 in ((-1.2, -0.075), (0.075, 1.2)):
        m.box(x0, x1, 1.5, 1.65, BODY, 0.24, TIMBER, bottom=True, skip=("-z", "-x", "+x"))
    o = m.build(name)
    wall_sockets(o)
    # Old timber is not straight. The ends stay where the neighbors meet them.
    ns["loops"](o, max_len=0.75, axes="z")
    ns["age"](o, amount=0.012, scale=1.1, seed=7, lock=("borders", "sockets", "x"))
    return o


def window_glass(m, x0, x1, y0, y1):
    for z, out in ((0.03, (0, 0, 1)), (-0.03, (0, 0, -1))):
        m.poly([(x0, y0, z), (x1, y0, z), (x1, y1, z), (x0, y1, z)], GLASS, out)
    for z0, z1, skip in ((0.03, 0.07, "-z"), (-0.07, -0.03, "+z")):
        m.box(-0.04, 0.04, y0, y1, z0, z1, TIMBER_DARK, top=False, skip=(skip,))


def wall_window(name):
    m = Model()
    wall_piece(m, -1.5, -0.5, PLASTER)
    wall_piece(m, 0.5, 1.5, PLASTER)
    m.box(-0.5, 0.5, 0.0, FOOT, -PLINTH, PLINTH, STONE, skip=("-x", "+x"))
    m.box(-0.5, 0.5, FOOT, 1.0, -BODY, BODY, PLASTER, skip=("-x", "+x"))
    lintel(m, -0.5, 0.5, 2.2, PLASTER)
    # The sill board proud of the wall, both sides.
    for z0, z1, skip in ((BODY, 0.28, "-z"), (-0.28, -BODY, "+z")):
        m.box(-0.62, 0.62, 0.92, 1.04, z0, z1, STONE_LIGHT, bottom=True, skip=(skip,))
    window_glass(m, -0.5, 0.5, 1.0, 2.2)
    o = m.build(name)
    wall_sockets(o)
    return o


def wall_door(name):
    m = Model()
    wall_piece(m, -1.5, -0.6, PLASTER)
    wall_piece(m, 0.6, 1.5, PLASTER)
    lintel(m, -0.6, 0.6, 2.2, PLASTER)
    # The leaf, closed and set back in the wall.
    m.poly([(-0.6, 0.0, 0.06), (0.6, 0.0, 0.06), (0.6, 2.2, 0.06), (-0.6, 2.2, 0.06)], DOOR, (0, 0, 1))
    m.poly([(-0.6, 0.0, -0.06), (0.6, 0.0, -0.06), (0.6, 2.2, -0.06), (-0.6, 2.2, -0.06)], DOOR, (0, 0, -1))
    m.box(0.34, 0.44, 1.0, 1.1, 0.06, 0.12, TIMBER_DARK, bottom=True, skip=("-z",))
    o = m.build(name)
    wall_sockets(o)
    return o


def wall_shop(name):
    m = Model()
    wall_piece(m, -1.5, -1.2, PLASTER)
    wall_piece(m, 1.2, 1.5, PLASTER)
    lintel(m, -1.2, 1.2, 2.3, PLASTER)
    m.box(-1.2, 1.2, 0.0, FOOT, -PLINTH, PLINTH, STONE, skip=("-x", "+x"))
    m.box(-1.2, 1.2, FOOT, 0.9, -BODY, BODY, TIMBER, skip=("-x", "+x"))
    m.box(-1.28, 1.28, 0.9, 1.0, -0.3, 0.42, TIMBER_DARK, bottom=True)
    # The shutter raised as an awning.
    m.box(-1.28, 1.28, 2.3, 2.38, BODY, 0.7, TIMBER, bottom=True, skip=("-z",))
    window_glass(m, -1.2, 1.2, 1.0, 2.3)
    o = m.build(name)
    wall_sockets(o)
    return o


def corner_outline(half):
    """The L of a corner in plan: one arm to -x, one to +z, `half` thick each way."""
    return [(-1.5, -half), (half, -half), (half, 1.5), (-half, 1.5), (-half, half), (-1.5, half)]


def corner(name):
    m = Model()
    m.plan(corner_outline(PLINTH), 0.0, FOOT, STONE)
    m.plan(corner_outline(BODY), FOOT, 3.0, PLASTER)
    o = m.build(name)
    sockets(o, [("side", (-1.5, 0.0, 0.0), "-x"), ("side", (0.0, 0.0, 1.5), "+z"),
                ("top", (0.0, 3.0, 0.0), "+y"), ("bottom", (0.0, 0.0, 0.0), "-y")])
    return o


def pillar(name):
    m = Model()
    m.box(-0.18, 0.18, 0.0, 0.25, -0.18, 0.18, STONE_DARK)
    m.box(-0.12, 0.12, 0.25, 2.8, -0.12, 0.12, TIMBER, top=False)
    m.box(-0.2, 0.2, 2.8, 3.0, -0.2, 0.2, TIMBER_DARK, bottom=True)
    o = m.build(name)
    sockets(o, [("bottom", (0.0, 0.0, 0.0), "-y")])
    ns["soft_edges"](o, width=0.015)
    return o


# ---- roofs -------------------------------------------------------------------
def gable(name, high):
    """Half a gable end, 3 m along x, its tall end at +x (`high` 1) or -x (-1)."""
    m = Model()
    h = 3.0 * PITCH + ROOF_LIFT
    face = [(-1.5 * high, 0.0), (1.5 * high, 0.0), (1.5 * high, h), (-1.5 * high, ROOF_LIFT)]
    for z, out in ((BODY, (0, 0, 1)), (-BODY, (0, 0, -1))):
        m.poly([(x, y, z) for x, y in face], PLASTER, out)
    # A king post under the ridge, on the face.
    x0, x1 = sorted((1.35 * high, 1.5 * high))
    m.box(x0, x1, 0.0, h - 0.16, BODY, 0.24, TIMBER, skip=("-z",))
    o = m.build(name)
    sockets(o, [("bottom", (0.0, 0.0, 0.0), "-y")])
    return o


def roof_under(z):
    """The underside of the roof over the footprint. It rests on the front edge of the
    wall under it (at z = 1.5 + BODY), so no end of the slab lies along a wall's end."""
    return (1.5 - z) * PITCH + ROOF_LIFT


def roof_slab(m, x0, x1, eave, ridge):
    def at(x, z, lift):
        return (x, roof_under(z) + lift, z)

    m.poly([at(x0, eave, ROOF_THICK), at(x1, eave, ROOF_THICK), at(x1, ridge, ROOF_THICK),
            at(x0, ridge, ROOF_THICK)], TILE, (0, 1, 0))
    m.poly([at(x0, eave, 0.0), at(x1, eave, 0.0), at(x1, ridge, 0.0), at(x0, ridge, 0.0)],
           TIMBER, (0, -1, 0))
    m.poly([at(x0, eave, 0.0), at(x1, eave, 0.0), at(x1, eave, ROOF_THICK), at(x0, eave, ROOF_THICK)],
           TIMBER_DARK, (0, 0, 1))
    m.poly([at(x0, ridge, 0.0), at(x1, ridge, 0.0), at(x1, ridge, ROOF_THICK), at(x0, ridge, ROOF_THICK)],
           TIMBER_DARK, (0, 0, -1))
    for x, out in ((x0, (-1, 0, 0)), (x1, (1, 0, 0))):
        m.poly([at(x, eave, 0.0), at(x, ridge, 0.0), at(x, ridge, ROOF_THICK), at(x, eave, ROOF_THICK)],
               TIMBER_DARK, out)


def roof_tile(name):
    """One tile for `roof_edges`: width along x, up the slope along Blender's y."""
    me = bpy.data.meshes.new(name)
    bm = bmesh.new()
    col = bm.loops.layers.float_color.new("Col")
    w, length, thick = 0.175, 0.3, 0.03
    v = [bm.verts.new((x, y, z)) for z in (0.0, thick) for y in (0.0, length) for x in (-w, w)]
    lin = tuple(_lin(c) for c in TILE_DARK) + (1.0,)
    for ids in ((4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)):
        f = bm.faces.new([v[i] for i in ids])
        for loop in f.loops:
            loop[col] = lin
    bm.to_mesh(me)
    bm.free()
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    return o


def lay_tiles(roof, x0, x1, verges):
    """`roof_edges` on a slab a little narrower than the part, so that no tile reaches
    into the neighbor's, then the tiles joined into `roof`. `verges`: the x sides whose
    verge tiles are kept."""
    guide_model = Model()
    roof_slab(guide_model, x0 + 0.02, x1 - 0.02, 1.95, -1.5)
    guide = guide_model.build("guide")
    tile = roof_tile("tile")
    ns["roof_edges"](guide, tile, rows=2, seed=11)
    bpy.context.view_layer.update()
    mid = (x0 + x1) / 2.0
    bm = bmesh.new()
    bm.from_mesh(roof.data)
    for c in sorted(guide.children, key=lambda c: c.name):
        kind = c.get("arch_roof_edge")
        place = c.matrix_basis
        side = "+x" if place.translation.x > mid else "-x"
        if kind == "eave" or (kind == "verge" and side in verges):
            # A little smaller than the step, so that two tiles never overlap, and
            # the verge over the eave rows, so that no two tops lie in one plane.
            one = c.data.copy()
            if kind == "verge":
                one.transform(Matrix.Translation((0.0, 0.0, 0.036)) @ place
                              @ Matrix.Diagonal((0.86, 0.75, 1.0, 1.0)))
            else:
                one.transform(place @ Matrix.Diagonal((0.86, 1.0, 1.0, 1.0)))
            bm.from_mesh(one)
            bpy.data.meshes.remove(one)
    bm.to_mesh(roof.data)
    bm.free()
    for c in list(guide.children):
        bpy.data.objects.remove(c, do_unlink=True)
    bpy.data.objects.remove(guide, do_unlink=True)
    bpy.data.objects.remove(tile, do_unlink=True)


def roof_part(name, x0, x1, verges, ends):
    m = Model()
    roof_slab(m, x0, x1, 1.95, -1.5)
    o = m.build(name)
    lay_tiles(o, x0, x1, verges)
    places = [("eave", (0.0, 0.0, 1.5), "-y")]
    # A slope is not the same seen from either end: left only meets right.
    if "-x" in ends:
        places.append(("left", (-1.5, 0.0, 0.0), "-x"))
    if "+x" in ends:
        places.append(("right", (1.5, 0.0, 0.0), "+x"))
    sockets(o, places)
    return o


def ridge(name):
    m = Model()
    front, top, back = (-0.16, 0.22), (0.08, 0.0), (-0.16, -0.22)  # (y, z)
    for (ay, az), (by, bz) in ((front, top), (top, back)):
        m.poly([(-1.5, ay, az), (1.5, ay, az), (1.5, by, bz), (-1.5, by, bz)], TILE_DARK, (0, 1, 0))
    for x, out in ((-1.5, (-1, 0, 0)), (1.5, (1, 0, 0))):
        m.poly([(x, front[0], front[1]), (x, top[0], top[1]), (x, back[0], back[1])], TILE_DARK, out)
    o = m.build(name)
    sockets(o, [("side", (-1.5, 0.0, 0.0), "-x"), ("side", (1.5, 0.0, 0.0), "+x"),
                ("top", (0.0, 0.0, 0.0), "+y")])
    return o


def chimney(name):
    m = Model()
    m.box(-0.3, 0.3, -0.5, 1.1, -0.3, 0.3, STONE, top=False)
    m.box(-0.36, 0.36, 1.1, 1.24, -0.36, 0.36, STONE_DARK, bottom=True)
    for x in (-0.16, 0.16):
        m.box(x - 0.09, x + 0.09, 1.24, 1.44, -0.09, 0.09, TILE_DARK)
    o = m.build(name)
    sockets(o, [("bottom", (0.0, 0.0, 0.0), "-y")])
    ns["soft_edges"](o, width=0.02)
    return o


# ---- floor, footings, stair, balcony -------------------------------------------
def floor(name):
    m = Model()
    # Boards along x: strips of one plane that only touch.
    for i in range(6):
        z0, z1 = -1.5 + i * 0.5, -1.0 + i * 0.5
        m.box(-1.5, 1.5, 0.0, 0.05, z0, z1, FLOOR if i % 2 == 0 else TIMBER,
              skip=tuple(s for s, inner in (("-z", i > 0), ("+z", i < 5)) if inner))
    o = m.build(name)
    sockets(o, [("side", (1.5, 0.0, 0.0), "+x"), ("side", (-1.5, 0.0, 0.0), "-x"),
                ("side", (0.0, 0.0, 1.5), "+z"), ("side", (0.0, 0.0, -1.5), "-z"),
                ("top", (0.0, 0.0, 0.0), "+y")])
    return o


def footing(name):
    m = Model()
    m.box(-1.5, 1.5, -0.4, 0.0, -0.3, 0.3, STONE_DARK)
    o = m.build(name)
    ns["foundation"](o, depth=2.6)
    sockets(o, [("side", (1.5, 0.0, 0.0), "+x"), ("side", (-1.5, 0.0, 0.0), "-x"),
                ("top", (0.0, 0.0, 0.0), "+y")])
    return o


def footing_corner(name):
    m = Model()
    m.plan(corner_outline(0.3), -0.4, 0.0, STONE_DARK)
    o = m.build(name)
    ns["foundation"](o, depth=2.6)
    sockets(o, [("side", (-1.5, 0.0, 0.0), "-x"), ("side", (0.0, 0.0, 1.5), "+z"),
                ("top", (0.0, 0.0, 0.0), "+y")])
    return o


def stair(name):
    m = Model()
    # Two steps up toward -z.
    m.plan([(-0.75, -0.5), (0.75, -0.5), (0.75, 0.5), (-0.75, 0.5)], 0.0, 0.175, STONE)
    m.box(-0.75, 0.75, 0.175, 0.35, -0.5, 0.0, STONE_LIGHT)
    o = m.build(name)
    sockets(o, [("bottom", (0.0, 0.0, 0.0), "-y")])
    ns["soft_edges"](o, width=0.02)
    return o


def balcony(name):
    m = Model()
    m.box(-1.2, 1.2, 0.0, 0.12, 0.2, 1.1, TIMBER, bottom=True)
    for x in (-1.16, -0.58, -0.04, 0.5, 1.08):
        m.box(x, x + 0.08, 0.12, 0.98, 1.0, 1.08, TIMBER_DARK, top=False)
    m.box(-1.2, 1.2, 0.98, 1.08, 0.98, 1.1, TIMBER_DARK, bottom=True)
    o = m.build(name)
    sockets(o, [("back", (0.0, 0.0, 0.0), "-z")])
    return o


# ---- the garden wall (a run) --------------------------------------------------
def garden_segment(name, rgb):
    m = Model()
    m.box(-1.5, 1.5, -0.3, 1.1, -0.2, 0.2, rgb, top=False)
    o = m.build(name)
    return o


def garden_cap(name):
    m = Model()
    m.box(-1.5, 1.5, 1.1, 1.25, -0.27, 0.27, STONE_LIGHT, bottom=True)
    return m.build(name)


def garden_end(name):
    m = Model()
    m.box(0.0, 0.4, -0.3, 1.4, -0.3, 0.3, STONE_DARK)
    m.box(-0.02, 0.42, 1.4, 1.52, -0.32, 0.32, STONE_LIGHT, bottom=True)
    o = m.build(name)
    return o


MODELS = {
    # name: (builder, triangle budget, (QA target in Blender space, ortho size))
    "wall_a": (wall_a, 60, ((0, 0, 1.5), 4.2)),
    "wall_b": (wall_b, 220, ((0, 0, 1.5), 4.2)),
    "wall_window": (wall_window, 130, ((0, 0, 1.5), 4.2)),
    "wall_door": (wall_door, 100, ((0, 0, 1.5), 4.2)),
    "wall_shop": (wall_shop, 150, ((0, 0, 1.5), 4.2)),
    "corner": (corner, 60, ((-0.5, -0.5, 1.5), 4.6)),
    "pillar": (pillar, 300, ((0, 0, 1.5), 4.0)),
    "gable_l": (lambda n: gable(n, 1), 30, ((0, 0, 1.0), 4.0)),
    "gable_r": (lambda n: gable(n, -1), 30, ((0, 0, 1.0), 4.0)),
    "roof": (lambda n: roof_part(n, -1.5, 1.5, (), ("-x", "+x")), 260, ((0, 0, 1.0), 5.0)),
    "roof_left": (lambda n: roof_part(n, -1.8, 1.5, ("-x",), ("+x",)), 420, ((0, 0, 1.0), 5.0)),
    "roof_right": (lambda n: roof_part(n, -1.5, 1.8, ("+x",), ("-x",)), 420, ((0, 0, 1.0), 5.0)),
    "ridge": (ridge, 10, ((0, 0, 0), 3.6)),
    "chimney": (chimney, 500, ((0, 0, 0.6), 2.4)),
    "floor": (floor, 70, ((0, 0, 0), 4.4)),
    "footing": (footing, 30, ((0, 0, -1.5), 4.4)),
    "footing_corner": (footing_corner, 40, ((-0.5, -0.5, -1.5), 4.6)),
    "stair": (stair, 250, ((0, 0, 0.2), 2.2)),
    "balcony": (balcony, 100, ((0, -0.6, 0.6), 3.0)),
    "garden_a": (lambda n: garden_segment(n, STONE), 10, ((0, 0, 0.5), 3.6)),
    "garden_b": (lambda n: garden_segment(n, STONE_DARK), 10, ((0, 0, 0.5), 3.6)),
    "garden_cap": (garden_cap, 12, ((0, 0, 1.2), 3.6)),
    "garden_end": (garden_end, 24, ((0, 0, 0.7), 2.4)),
}


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    only = None
    if "--only" in argv:
        only = set(argv[argv.index("--only") + 1].split(","))
    render = "--no-render" not in argv
    qa = os.path.join(REPO, "target", "blender_old_town")
    os.makedirs(qa, exist_ok=True)
    os.makedirs(OUT, exist_ok=True)
    global ns
    ns = {"__name__": "trino_tools", "SCRATCH": qa, "REPO": REPO}
    for f in ("qa_render.py", "ref_tools.py", "trino_export.py", "arch_tools.py"):
        exec(open(os.path.join(REPO, "tools", "blender", f), encoding="utf-8").read(), ns)

    report = {"blender": bpy.app.version_string, "models": {}}
    ok = True
    for name, (build, budget, (target, ortho)) in MODELS.items():
        if only and name not in only:
            continue
        for block in (bpy.data.objects, bpy.data.meshes):
            for item in list(block):
                block.remove(item)
        try:
            o = build(name)
            path = os.path.join(OUT, name + ".glb")
            ns["export_glb"]([o.name], path, animations=False)
            ins = ns["inspect"](path)
            tris = ins.get("triangles", 1 << 30)
            good = bool(ins.get("ok")) and tris <= budget
            report["models"][name] = {"ok": good, "triangles": tris, "budget": budget}
            if not good:
                report["models"][name]["error"] = (
                    f"{tris} tris (budget {budget}); {ins.get('error') or ins.get('warnings')}")
            ok &= good
            if render:
                ns["vertex_color_mode"](True)
                tiles = [ns["shot"](os.path.join(qa, f"{name}_{az}_{el}.png"), az, el, target, ortho, res=240)
                         for az, el in ((0, 10), (45, 25), (180, 25))]
                ns["sheet"](os.path.join(qa, f"{name}.png"), tiles, 3)
        except Exception:
            ok = False
            report["models"][name] = {"ok": False, "error": traceback.format_exc()}
    report["ok"] = ok
    print("TRINO_BLENDER_MODELS " + json.dumps(report))
    sys.stdout.flush()
    if not ok:
        sys.exit(1)


main()
