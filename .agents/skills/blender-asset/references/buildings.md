# Buildings (issue #371, ADR 0127)

Houses, walls, roofs, stone work. `tools/blender/arch_tools.py` holds the moves that turn
boxes into a house. `cargo xtask blender arch-smoke` runs them all on a small house with no
display and holds each to planted defects.

## The rule: geometry where the outline is read, maps elsewhere

A triangle pays off where it changes what is seen against the sky or against another surface:
roof edges, a jetty, a sill that casts a shadow, a lintel, a chimney, a bent ridge. Inside an
outline, use maps and vertex masks: brick joints, wood grain, cracks, carving.

**On the consoles only**: they draw no normal or ORM map, so what a PC map carries must be in
the vertex colors (`masks` + `variant`), in the base color texture, or not be there. Chamfers,
roof edges and underground faces are left out of the console variant, and triangles are the
budget (`model inspect`). On the PC and the Web, prefer a map to geometry that the outline
never shows.

## Order of work

1. Block the part in meters, ground at `z = 0`, front to `-Y`, rotation and scale applied.
   One material per surface (`plaster`, `brick`, ...): its name is the palette entry.
2. `foundation` before anything that adds loops or moves vertices.
3. `loops`, then `age`. Give joining parts `snap.<type>` empties; `age` leaves them and the
   open borders still.
4. UVs: `stitch_corner` for walls, `density` to read and set px/m.
5. `soft_edges` (once, after the unwrap; `stitch_corner` may also run again after it).
6. `roof_edges`.
7. `masks` last: any topology change drops them.
8. `part_sheet`, export (`export_glb`), `model inspect`.
9. `variant` for the console file.

Every helper takes `dry_run=True` and answers a report without changing anything. The same
input and seed give the same mesh and the same exported bytes. Vertex groups survive the
helpers; a mesh with shape keys is refused (a rebuilt mesh would lose them).

## Each helper, with an example that runs

The blocks below run in order in one namespace; `arch-smoke` runs them as written. `REPO` is
the checkout and `OUT` a folder to write into.

Load the tools and make something to work on:

```python
import bmesh, bpy, math, os
from mathutils import Matrix, Vector

SCRATCH = OUT
for name in ("qa_render.py", "ref_tools.py", "trino_export.py", "arch_tools.py"):
    exec(open(os.path.join(REPO, "tools", "blender", name), encoding="utf-8").read())


def box(name, size, at, material="plaster"):
    bm = bmesh.new()
    bm.loops.layers.uv.new("UVMap")
    bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation(at) @ Matrix.Diagonal((*size, 1.0)),
                          calc_uvs=True)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    me.materials.append(bpy.data.materials.get(material) or bpy.data.materials.new(material))
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    return o


box("Wall", (4.0, 0.4, 3.0), (0, 0, 1.5))
box("Beam", (4.0, 0.2, 0.2), (0, -1, 2.6), "timber")
box("Step", (1.2, 0.4, 0.2), (0, -0.6, 0.1), "stone")
box("Roof", (4.4, 2.0, 0.05), (0, 0, 0), "roof")
bpy.data.objects["Roof"].data.transform(Matrix.Translation((0, 0, 3.6)) @ Matrix.Rotation(0.6, 4, 'X'))
box("Tile", (0.28, 0.34, 0.035), (0, 0.17, 0.0175), "roof")  # origin: the middle of its lower end
bpy.data.objects["Tile"].hide_render = True
```

`foundation(obj, depth=4.0)` extends the lower border straight down, so the house stands on
any slope. A door's opening (up to `gap`, 2.5 m) is closed underground; in a wall with a
thickness a sill on the ground line joins two reveals that have a lintel above, so the inner
and the outer wall each go down whole (free-standing columns get none). The UVs continue; the new faces below are `arch_under` (no density, no
console variant):

```python
report = foundation("Wall", depth=4.0)
assert report["faces_added"] == 4, report
```

`loops(obj, max_len)` adds only the loops that bending or vertex painting needs:

```python
report = loops("Beam", max_len=0.5)
assert report["cuts"] == {"x": 7}, report
```

`age(obj, amount, scale, seed, lock)` bends and leans a part a little, more at the foot,
never more than `amount` metres. `lock` takes `"borders"`, `"sockets"`, `"x"`/`"y"`/`"z"`
(the two ends) or vertex group names, so kit parts still join. A `snap.*` socket on an end
of a part locks that whole end face, so a solid wall part meets its neighbour after aging.
A socket more than 5 cm inside the outermost face is on no end face: the report names it
(`sockets_off_end`).

```python
report = age("Beam", amount=0.03, scale=1.2, seed=7, lock=("x",))
assert report["locked"] > 0 and report["max_move_m"] > 0, report
```

`stitch_corner(obj, edges=None)` unwraps walls so one U runs around their corners. One
repeat covers `texture_px / px_per_m` meters. A closed run is cut along a corner line (a
round wall along an upright line), and `fit` stretches the run by up to a quarter so each
cut is a whole number of repeats. A wall with a thickness is cut once for each way round it:
the outside, the inside and, with a door, one edge of the reveal, which can't be a whole
number and is named in `breaks`. `edges=[i]` unwraps only the walls that meet at that
corner edge:

```python
report = stitch_corner("Wall", px_per_m=512, texture_px=1024)
assert report["closed"] == 1 and report["max_break_uv"] < 1e-4, report
```

`density(obj, px_per_m)` reads the texel density of an unwrap and sets it:

```python
report = density("Step", px_per_m=512, texture_px=1024)
assert abs(report["after"]["median"] - 512) < 1, report
```

`soft_edges(obj, width)` cuts a one-segment chamfer and weights the normals by face area, so
a box of 44 triangles catches light like a rounded one. The normals export as glTF `NORMAL`:

```python
report = soft_edges("Step", width=0.02)
assert report["triangles_after"] == 44, report
```

`roof_edges(roof, tile, rows, seed)` puts modeled tiles (or plank ends) along the eaves,
verges and ridge, each a little off, as instances of one mesh:

```python
report = roof_edges("Roof", "Tile", rows=2, seed=3)
assert report["eaves"] > 0 and report["verge"] > 0, report
```

`masks(obj, dirt, ao, entries)` writes the four vertex masks of a surface palette, as the
float attributes the engine's bake reads: `_ENTRY` (the material's place in `entries`),
`_DIRT` (near the ground, in cavities, in shade), `_OCCL` (1 open) and `_WET` (free). The
tiles `roof_edges` put on a part get their entry too, with no dirt (they share one mesh):

```python
loops("Wall", max_len=0.5)  # masks are per vertex: give them vertices first
report = masks("Wall", entries=["plaster"], dirt={"height": 0.8}, ao={"rays": 32})
assert report["dirt_max"] > 0.5, report
```

`bake_maps(high, low, size, out)` writes `<out>_n.png` (green up), `<out>_orm.png` and
`<out>_h.png` (white is the highest; the report says the height range in meters). `missed`
counts texels whose ray hit nothing:

```python
box("Panel.low", (1.0, 0.02, 1.0), (6, 0, 1))
low = bpy.data.objects["Panel.low"]
bm = bmesh.new()
bm.loops.layers.uv.new("UVMap")
quad = [bm.verts.new(p) for p in ((5.5, 0, 0.5), (6.5, 0, 0.5), (6.5, 0, 1.5), (5.5, 0, 1.5))]
face = bm.faces.new(quad)
for loop, uv in zip(face.loops, ((0, 0), (1, 0), (1, 1), (0, 1))):
    loop[bm.loops.layers.uv.active].uv = uv
bm.to_mesh(low.data)
bm.free()
box("Panel.high", (0.6, 0.08, 0.6), (6, -0.01, 1))
box("Panel.back", (1.0, 0.02, 1.0), (6, 0.01, 1))
report = bake_maps(["Panel.high", "Panel.back"], "Panel.low", size=64, samples=8,
                   out=os.path.join(OUT, "panel"))
assert report["missed"] == 0 and len(report["files"]) == 3, report
```

`elevations(front, height_m, side)` puts drawings up as planes at true scale, with a 1.8 m
figure (one view at a time: `ref_tools.elevation`):

```python
import numpy as np

drawing = np.full((300, 200, 3), 255)
drawing[30:300, 20:180] = 80
_arch_write_png(os.path.join(OUT, "front.png"), drawing)
report = elevations(os.path.join(OUT, "front.png"), height_m=2.7)
assert report["views"]["front"]["px_per_m"] == 100.0, report
```

`variant(obj, tier="n64")` is the console copy: no underground faces, no chamfers, no roof
edges, the masks baked into vertex colors, shaded smooth or flat as it was modeled. A second
call replaces the copy. For a model with a surface palette pass
`colors=False`: the engine's bake makes the console colors from the masks itself:

```python
report = variant("Step", tier="n64", entry_colors={"stone": (140, 134, 120)})
assert report["triangles_after"] == 12, report
report = variant("Wall", tier="n64")
assert report["underground_dropped"] > 0, report
```

`part_sheet(path, obj)` (in `qa_render.py`) shows a part in wireframe, checker (underground
brown), its four masks and its black silhouette. Look at it:

```python
part_sheet(os.path.join(OUT, "wall_sheet.png"), "Wall", res=160)
```

## Reading the results

- `model inspect` takes the exported `.glb`. Of the custom attributes only the `_` ones
  leave Blender; the helpers' own (`arch_under`, `arch_chamfer`, ...) stay in the `.blend`.
- A part with a foundation gets the warning "origin is not at the base": expected, the
  origin stays on the ground line (`y = 0` in glTF) and the foundation is below it.
- The custom normals of `soft_edges` go through the engine's bake unchanged.
- Normal maps are green up (glTF). The height map's range is in the report: a material that
  uses it needs that number.
