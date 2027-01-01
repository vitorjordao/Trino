# Trim sheets in Blender (issue #369, ADR 0125): map faces onto a strip by its
# name, and see which strip each face is on. The layout is read from
# `assets/trims/<layout>.trim.ron`, the file the engine checks against.
#
# Load:
#   exec(open(r"<repo>/tools/blender/trim_tools.py", encoding="utf-8").read(), ns)
#   layout = ns["load_layout"]("street")                  # a name (needs ns["REPO"]) or a path
#   ns["map_faces"](obj, [0, 1, 2], "cornice", along="x", layout=layout)
#   ns["trim_report"](obj, layout)
#
# The gate stays `cargo xtask model inspect models/<name>`.
import math
import os

import bpy
from mathutils import Vector

REPO = globals().get("REPO")


# ---- the layout file ----

class _Ron:
    """The part of RON a layout is written in: structs and tuples in (), lists,
    strings, numbers, bare words and comments."""

    def __init__(self, text):
        self.t, self.i = text, 0

    def fail(self, why):
        line = self.t.count("\n", 0, self.i) + 1
        raise ValueError(f"line {line}: {why}")

    def skip(self):
        while self.i < len(self.t):
            if self.t[self.i] in " \t\r\n":
                self.i += 1
            elif self.t.startswith("//", self.i):
                end = self.t.find("\n", self.i)
                self.i = len(self.t) if end < 0 else end
            elif self.t.startswith("/*", self.i):
                end = self.t.find("*/", self.i)
                self.i = len(self.t) if end < 0 else end + 2
            else:
                return

    def peek(self):
        self.skip()
        return self.t[self.i] if self.i < len(self.t) else ""

    def eat(self, c):
        if self.peek() != c:
            self.fail(f"expected `{c}`")
        self.i += 1

    def word(self):
        self.skip()
        start = self.i
        while self.i < len(self.t) and (self.t[self.i].isalnum() or self.t[self.i] == "_"):
            self.i += 1
        return self.t[start:self.i]

    def value(self):
        c = self.peek()
        if c == '"':
            return self.string()
        if c == "[":
            self.i += 1
            out = []
            while self.peek() != "]":
                out.append(self.value())
                if self.peek() == ",":
                    self.i += 1
                elif self.peek() != "]":
                    self.fail("expected `,` or `]`")
            self.i += 1
            return out
        if c == "(":
            return self.group()
        if c and (c.isdigit() or c in "+-."):
            start = self.i
            self.i += 1
            while self.i < len(self.t) and (self.t[self.i].isalnum() or self.t[self.i] in "._+-"):
                self.i += 1
            text = self.t[start:self.i].replace("_", "")
            return float(text) if any(k in text for k in ".eE") else int(text)
        w = self.word()
        if not w:
            self.fail("expected a value")
        if w in ("true", "false"):
            return w == "true"
        if self.peek() == "(":
            return self.group()
        return w

    def string(self):
        self.i += 1
        out = []
        while self.i < len(self.t) and self.t[self.i] != '"':
            if self.t[self.i] == "\\" and self.i + 1 < len(self.t):
                self.i += 1
                out.append({"n": "\n", "t": "\t"}.get(self.t[self.i], self.t[self.i]))
            else:
                out.append(self.t[self.i])
            self.i += 1
        self.eat('"')
        return "".join(out)

    def group(self):
        self.eat("(")
        fields, items = {}, []
        while self.peek() != ")":
            start = self.i
            name = self.word()
            if name and self.peek() == ":":
                self.i += 1
                fields[name] = self.value()
            else:
                self.i = start
                items.append(self.value())
            if self.peek() == ",":
                self.i += 1
            elif self.peek() != ")":
                self.fail("expected `,` or `)`")
        self.i += 1
        return fields if fields else tuple(items)


def load_layout(name_or_path, repo=None):
    """A layout as a dict: size, density, maps, strips (by name too), sheets."""
    path = name_or_path
    if not path.endswith(".trim.ron"):
        root = repo or REPO or "."
        path = os.path.join(root, "assets", "trims", f"{name_or_path}.trim.ron")
    with open(path, encoding="utf-8") as f:
        text = f.read()
    try:
        parser = _Ron(text)
        if parser.peek() != "(":
            parser.word()  # a struct name, which RON allows
        data = parser.group()
        strips = {}
        for s in data["strips"]:
            strips[s["name"]] = {
                "name": s["name"], "y": int(s["y"]), "h": int(s["h"]),
                "pad": int(s.get("pad", 0)), "use": s.get("use", "Flat"),
            }
        sheets = [{"color": s} if isinstance(s, str) else dict(s) for s in data["sheets"]]
        return {
            "name": os.path.basename(path)[: -len(".trim.ron")], "path": path,
            "size": (int(data["size"][0]), int(data["size"][1])),
            "density": float(data["density"]), "maps": list(data.get("maps", [])),
            "strips": strips, "sheets": sheets,
        }
    except (KeyError, ValueError, IndexError, TypeError) as e:
        raise ValueError(f"{path}: {e}") from e


def _layout_of(layout):
    if isinstance(layout, dict):
        return layout
    if layout:
        return load_layout(layout)
    folder = os.path.join(REPO or ".", "assets", "trims")
    found = sorted(f for f in os.listdir(folder) if f.endswith(".trim.ron")) if os.path.isdir(folder) else []
    if len(found) != 1:
        raise ValueError(f"name the layout: {folder} has {len(found)}")
    return load_layout(os.path.join(folder, found[0]))


# ---- unfolding an island of faces into a strip ----

def _trim_islands(mesh, faces):
    by_edge = {}
    for f in faces:
        for key in mesh.polygons[f].edge_keys:
            by_edge.setdefault(key, []).append(f)
    near = {f: [] for f in faces}
    for key, fs in by_edge.items():
        if len(fs) == 2:
            a, b = fs
            near[a].append((b, key))
            near[b].append((a, key))
    seen, out = set(), []
    for f in faces:
        if f in seen:
            continue
        stack, island = [f], []
        seen.add(f)
        while stack:
            cur = stack.pop()
            island.append(cur)
            for nxt, _ in near[cur]:
                if nxt not in seen:
                    seen.add(nxt)
                    stack.append(nxt)
        out.append(sorted(island))
    return out, near


def _chain(mesh, island, near):
    """The island as a row of quads, each joined to the next across opposite
    edges: `(faces, rungs)` with one rung (two vertex indices) more than faces.
    `None` when it is not one (a closed ring is cut at its first face)."""
    if len(island) < 2 or any(len(mesh.polygons[f].vertices) != 4 for f in island):
        return None
    inside = set(island)
    degree = {f: sum(1 for n, _ in near[f] if n in inside) for f in island}
    if any(d > 2 for d in degree.values()):
        return None
    ends = [f for f in island if degree[f] == 1]
    start = ends[0] if ends else island[0]
    order, edges, prev, cur = [start], [], None, start
    while True:
        step = [(n, k) for n, k in near[cur] if n in inside and n != prev and n not in order]
        if not step:
            break
        nxt, key = step[0]
        edges.append(key)
        order.append(nxt)
        prev, cur = cur, nxt
    if len(order) != len(island):
        return None

    def opposite(face, key):
        rest = [v for v in mesh.polygons[face].vertices if v not in key]
        return tuple(rest) if len(rest) == 2 else None

    first = opposite(order[0], edges[0])
    last = opposite(order[-1], edges[-1])
    if first is None or last is None:
        return None
    rungs = [first, *edges, last]
    # Consecutive rungs of a quad share no vertex.
    if any(set(a) & set(b) for a, b in zip(rungs, rungs[1:])):
        return None
    return order, rungs


def _axis(along):
    return {"x": Vector((1, 0, 0)), "y": Vector((0, 1, 0)), "z": Vector((0, 0, 1))}[along.lstrip("-")] * (
        -1.0 if along.startswith("-") else 1.0)


def _runs_along(world, chain, direction):
    """Whether a row of quads runs the way `direction` points, rather than
    across it (two quads stacked up a wall, the sides of a pillar). An arch and
    a door surround run from one end towards the other; a ring has no ends and
    is judged by its steps."""
    mids = [(world[a] + world[b]) * 0.5 for a, b in chain[1]]
    steps = [b - a for a, b in zip(mids, mids[1:])]
    length = sum(s.length for s in steps)
    if length <= 0:
        return False
    along = sum(abs(s.dot(direction)) for s in steps) / length
    net = mids[-1] - mids[0]
    if net.length <= 1e-4 * length:
        return along >= 0.25
    return along >= 0.5 or abs(net.normalized().dot(direction)) >= 0.7


# The limits `model inspect` warns past (`trino_scene::trim`).
STRETCH_LIMIT = 1.25
DENSITY_LIMIT = 4.0 / 3.0


def _texels_per_metre(p, uv):
    """The two singular values, largest first, of the map from a triangle's
    plane in metres to its texels; `None` for a triangle with no area."""
    e1, e2 = p[1] - p[0], p[2] - p[0]
    l1 = e1.length
    if l1 < 1e-6:
        return None
    along = e2.dot(e1) / l1
    across = math.sqrt(max(e2.length_squared - along * along, 0.0))
    if across < 1e-6:
        return None
    t1, t2 = uv[1] - uv[0], uv[2] - uv[0]
    a, c = t1.x / l1, t1.y / l1
    b, d = (t2.x - a * along) / across, (t2.y - c * along) / across
    q = a * a + b * b + c * c + d * d
    det = a * d - b * c
    root = math.sqrt(max(q * q - 4.0 * det * det, 0.0))
    return math.sqrt((q + root) * 0.5), math.sqrt(max((q - root) * 0.5, 0.0))


def _judge(mesh, world, layer, island, strip, layout):
    """What `model inspect` will say of these faces' stretch and density."""
    if strip["use"] == "Bevel":
        return []
    width, height = layout["size"]
    stretched, off = [], []
    for f in island:
        loops = list(mesh.polygons[f].loop_indices)
        p = [world[mesh.loops[i].vertex_index] for i in loops]
        uv = [Vector((layer.data[i].uv.x * width, layer.data[i].uv.y * height)) for i in loops]
        for k in range(1, len(loops) - 1):
            found = _texels_per_metre((p[0], p[k], p[k + 1]), (uv[0], uv[k], uv[k + 1]))
            if not found:
                continue
            long, short = found
            if short <= 0 or long / short > STRETCH_LIMIT:
                stretched.append((long / short if short > 0 else 999.0, f))
            density = math.sqrt(long * short)
            want = layout["density"]
            if density > want * DENSITY_LIMIT or density * DENSITY_LIMIT < want:
                off.append((density, f))
    out = []
    if stretched:
        worst, f = max(stretched)
        out.append(f"{len({f for _, f in stretched})} faces of `{strip['name']}` are stretched"
                   f" (face {f} by {worst:.2f}, the limit is {STRETCH_LIMIT}): cut the curve finer")
    if off:
        worst, f = max(off, key=lambda d: abs(math.log(max(d[0], 1e-6) / layout['density'])))
        out.append(f"{len({f for _, f in off})} faces of `{strip['name']}` are off the layout's"
                   f" density (face {f} at {worst:.0f} px/m, the layout's is {layout['density']:.0f}):"
                   " pick a strip near the face's height, or cut the face")
    return out


def _straighten(mesh, world, normals, chain, direction):
    """A row of quads as a straight band: u the length along its middle line,
    v each rung's own half length either side. Curves and arches come out
    straight."""
    faces, rungs = chain
    mids = [(world[a] + world[b]) * 0.5 for a, b in rungs]
    if (mids[-1] - mids[0]).dot(direction) < 0:
        faces, rungs, mids = faces[::-1], rungs[::-1], mids[::-1]
    # A picture has a top: where the strip's top would point down (a face
    # turned the other way, a ring walked the other way), run the row back.
    tilt = length = 0.0
    for k, face in enumerate(faces):
        step = mids[k + 1] - mids[k]
        tilt += normals[face].cross(step).z
        length += step.length
    if tilt < -0.1 * length:
        faces, rungs, mids = faces[::-1], rungs[::-1], mids[::-1]
    at = [0.0]
    for a, b in zip(mids, mids[1:]):
        at.append(at[-1] + (b - a).length)
    uv = {}
    for k, face in enumerate(faces):
        normal = normals[face]
        tangent = (mids[k + 1] - mids[k]).normalized()
        up = normal.cross(tangent).normalized()
        for end in (k, k + 1):
            a, b = rungs[end]
            half = (world[a] - world[b]).length * 0.5
            top = a if (world[a] - mids[end]).dot(up) >= 0 else b
            for v in (a, b):
                uv[(face, v)] = Vector((at[end], half if v == top else -half))
    return uv


def _unfold(mesh, world, normals, island, near, direction):
    """Every face flat in one plane, lengths kept, joined along the edges it
    was walked through: u along `direction` on the first face, v up from it."""
    first = island[0]
    # The face the direction lies in best starts.
    first = max(island, key=lambda f: 1.0 - abs(normals[f].dot(direction)))
    normal = normals[first]
    u = direction - normal * direction.dot(normal)
    if u.length < 1e-6:
        raise ValueError(f"face {first} is square to the direction: pick another `along`")
    u.normalize()
    if normal.cross(u).z < -0.1:
        u = -u  # the picture stays upright: the strip runs backwards here
    v = normal.cross(u).normalized()
    uv = {}
    for i in mesh.polygons[first].vertices:
        uv[(first, i)] = Vector((world[i].dot(u), world[i].dot(v)))
    done, queue = {first}, [first]
    inside = set(island)
    while queue:
        cur = queue.pop(0)
        for nxt, key in near[cur]:
            if nxt not in inside or nxt in done:
                continue
            a, b = key
            ua, ub = uv[(cur, a)], uv[(cur, b)]
            n = normals[nxt]
            ex = (world[b] - world[a]).normalized()
            ey = n.cross(ex)
            gx = (ub - ua).normalized()
            # Counter-clockwise from the face's outside stays so on the plane.
            gy = Vector((-gx.y, gx.x))
            for i in mesh.polygons[nxt].vertices:
                d = world[i] - world[a]
                uv[(nxt, i)] = ua + gx * d.dot(ex) + gy * d.dot(ey)
            done.add(nxt)
            queue.append(nxt)
    return uv


def map_faces(obj, faces, strip, along="x", layout=None, fit="auto", align="center",
              offset=0.0, straighten=True):
    """Put `faces` (polygon indices) of `obj` on the strip `strip`.

    Each connected island is flattened, its length running along `along`
    ("x", "y", "z", "-x"...; world axes) and laid along the sheet. A row of
    quads that runs that way (a curve, an arch) comes out straight. One that
    runs across it is unfolded flat, or, when it bends and is too tall for the
    strip that way (the sides of a pillar with `along="z"`), face by face. The picture
    stays upright: on a face turned so that `along` would put the strip's top
    down (the back of a wall), it runs the other way. `fit`:
    "auto" maps at the layout's density, shrinking a face too tall for the
    strip without stretching it, and fills a `Bevel` strip whatever the face's
    width; "fill" takes the strip's whole height; "density" keeps the density
    and fails when it does not fit. `align` ("center", "top", "bottom") places
    a face shorter than the strip. `offset` is metres along the sheet.

    Returns what it did: pixels per metre along and across, per island, and
    under `warnings` what `model inspect` will warn about (also printed)."""
    layout = _layout_of(layout)
    if strip not in layout["strips"]:
        raise ValueError(f"no strip `{strip}` in `{layout['name']}` (there are: {', '.join(layout['strips'])})")
    s = layout["strips"][strip]
    width, height = layout["size"]
    density = layout["density"]
    top, bottom = s["y"] + s["pad"], s["y"] + s["h"] - s["pad"]
    if obj.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    mesh = obj.data
    faces = [f if isinstance(f, int) else f.index for f in faces]
    if not faces:
        return []
    layer = mesh.uv_layers.active or mesh.uv_layers.new(name="UVMap")
    # `matrix_world` of an object just moved or scaled is the old one until now.
    bpy.context.view_layer.update()
    matrix = obj.matrix_world
    world = [matrix @ v.co for v in mesh.vertices]
    turn = matrix.to_3x3().inverted_safe().transposed()
    # The inverse transpose keeps a normal pointing out, mirrored objects too.
    normals = {f: (turn @ mesh.polygons[f].normal).normalized() for f in faces}
    direction = _axis(along)
    islands, near = _trim_islands(mesh, faces)
    room = (bottom - top) / density

    def flatten(island):
        chain = _chain(mesh, island, near) if straighten else None
        if chain and _runs_along(world, chain, direction):
            return [(island, _straighten(mesh, world, normals, chain, direction), True)]
        uv = _unfold(mesh, world, normals, island, near, direction)
        tall = max(p.y for p in uv.values()) - min(p.y for p in uv.values())
        bent = any(normals[f].dot(normals[island[0]]) < 0.999 for f in island)
        if chain and bent and tall > room * DENSITY_LIMIT:
            return [([f], _unfold(mesh, world, normals, [f], near, direction), False)
                    for f in island]
        return [(island, uv, False)]

    done = []
    for island, uv, straightened in (part for i in islands for part in flatten(i)):
        lo_u = min(p.x for p in uv.values())
        lo_v = min(p.y for p in uv.values())
        hi_v = max(p.y for p in uv.values())
        tall = hi_v - lo_v
        if tall <= 0:
            raise ValueError(f"faces {island[:4]} have no height across `{along}`")
        fill = fit == "fill" or (fit == "auto" and s["use"] == "Bevel") or abs(tall - room) <= 0.02 * room
        if fill:
            du, dv = density, (bottom - top) / tall
        elif tall <= room:
            du = dv = density
        elif fit == "density":
            raise ValueError(f"faces {island[:4]} are {tall:.3f} m tall, strip `{strip}` holds {room:.3f} m")
        else:
            du = dv = density * room / tall
        rows = tall * dv
        spare = (bottom - top) - rows
        start = top + {"top": 0.0, "center": spare * 0.5, "bottom": spare}[align]
        for f in island:
            poly = mesh.polygons[f]
            for loop in poly.loop_indices:
                p = uv[(f, mesh.loops[loop].vertex_index)]
                px = (p.x - lo_u + offset) * du
                row = min(max(start + (hi_v - p.y) * dv, top), bottom)
                layer.data[loop].uv = (px / width, 1.0 - row / height)
        warnings = _judge(mesh, world, layer, island, s, layout)
        for w in warnings:
            print(f"warning: {obj.name}: {w}")
        done.append({"faces": island, "along_px_m": du, "across_px_m": dv,
                     "straightened": straightened, "warnings": warnings})
    mesh.update()
    return done


def trim_report(obj, layout=None):
    """The faces of `obj` by the strip their UVs are on, and those across two,
    in padding or on none. The same rules as `model inspect`."""
    layout = _layout_of(layout)
    height = layout["size"][1]
    mesh = obj.data
    layer = mesh.uv_layers.active
    if layer is None:
        raise ValueError(f"{obj.name} has no UVs")
    out = {"strips": {n: [] for n in layout["strips"]}, "across": [], "padding": [], "outside": []}
    for poly in mesh.polygons:
        rows = [(1.0 - layer.data[i].uv[1]) * height for i in poly.loop_indices]
        turns = math.floor(sum(rows) / len(rows) / height)
        rows = [r - turns * height for r in rows]
        lo, hi = min(rows), max(rows)
        touched = []
        for turn in (-height, 0, height):
            for s in layout["strips"].values():
                a, b = s["y"] + turn, s["y"] + s["h"] + turn
                if min(hi, b) - max(lo, a) > 0.5 and (s["name"], turn) not in touched:
                    touched.append((s["name"], turn))
        if not touched:
            out["outside"].append(poly.index)
            continue
        if len(touched) > 1:
            out["across"].append((poly.index, [t[0] for t in touched]))
            continue
        name, turn = touched[0]
        s = layout["strips"][name]
        if lo < s["y"] + s["pad"] + turn - 0.5 or hi > s["y"] + s["h"] - s["pad"] + turn + 0.5:
            out["padding"].append((poly.index, name))
            continue
        out["strips"][name].append(poly.index)
    lines = [f"{obj.name} on `{layout['name']}`"]
    lines += [f"  {n}: {len(f)} faces" for n, f in out["strips"].items() if f]
    lines += [f"  face {f} lies across {' and '.join(n)}" for f, n in out["across"]]
    lines += [f"  face {f} uses the padding of {n}" for f, n in out["padding"]]
    lines += [f"  face {f} is on no strip" for f in out["outside"]]
    print("\n".join(lines))
    return out


def sheet_material(sheet_png, name):
    """A material that shows a sheet in Blender and exports under `name`, which
    the manifest's `textures = { <name> = "sprites/x" }` maps to the sheet."""
    m = bpy.data.materials.get(name) or bpy.data.materials.new(name)
    m.use_nodes = True
    nodes = m.node_tree.nodes
    bsdf = next(n for n in nodes if n.type == "BSDF_PRINCIPLED")
    tex = next((n for n in nodes if n.type == "TEX_IMAGE"), None) or nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(os.path.abspath(sheet_png), check_existing=True)
    bsdf.inputs["Roughness"].default_value = 1.0
    m.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    return m
