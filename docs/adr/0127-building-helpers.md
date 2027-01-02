# ADR 0127: Building helpers in Blender

Status: accepted (January 2027). Issue #371. Tools: `tools/blender/arch_tools.py`.

## Context

An agent that models a house from boxes repeats the same work each time and gets the same
things wrong: a wall that floats on a slope, ruler-straight timber, edges that catch no
light, roofs that end in a flat quad, a texture that breaks at every corner. Issue #371 asks
for helpers that do those moves, and the epic (#381) calls them by name. The surface palette
(#367), the kits (#370) and the density work (#363) read what these helpers write.

## Decisions

### 1. Helpers that edit the mesh, not modifiers or add-ons

One file of plain functions, loaded like the other Blender tools. Each takes `dry_run` and
answers a report; each is deterministic by seed.

- Noise and hemisphere directions are the file's own (an integer hash and Hammersley), not
  `random` or `mathutils.noise`.
- After a topology change the mesh is rebuilt with its vertices, faces and loops in an order
  that depends only on geometry, so two runs export the same bytes. `arch-smoke` runs twice
  and compares every file (`xtask/tests/arch_tools.rs::arch_smoke_passes_with_the_same_bytes_twice`,
  a gate run by hand: `#[ignore]`, since CI has no Blender; verified on 2027-01-01 on Linux
  with Blender 5.2.3, 22 output files byte-identical across the two runs).
- A helper that changes topology removes the vertex masks; `masks` runs last.

### 2. Masks travel as `_ENTRY`, `_DIRT`, `_OCCL`, `_WET`

Four float corner attributes, each 0..1 except the entry (0..15): the names #367's TMDL
`SURF` section reads. `_OCCL` is 1 where nothing occludes. A single color attribute was
measured and rejected: Blender 5.2.3 also writes a color attribute as `COLOR_0`, which is
the tint.

### 3. Underground faces are known in Blender only

`foundation` marks them with the face attribute `arch_under`: `density`, `masks`, `loops`
and `variant` skip them. The engine has no such flag. A tool on the engine side can take
faces below `y = 0` as underground.

A door no wider than 2.5 m is closed underground, or a slope shows a slot under the step.
In a single sheet the border goes on across an opening that is straight with the walls on
both sides. In a wall with a thickness the lower border runs through the reveals, so a sill
face on the ground line joins them and the inner and outer rings go down on their own. Only
reveals that a lintel joins above get one (a walk over the faces between their planes):
two columns in one object also face each other, and a sill there shows as a slab.

### 4. Chamfer normals

`soft_edges` cuts one segment and gives each vertex the area-weighted normal of its real
faces; the chamfer strips count only where no real face touches. The big faces stay flat.
Counting the strips too tilted the flat faces by 5 degrees.

Against a six-segment bevel with the exact normals of the rounded box (radius 0.06 on a
1 m box, two lights, mean over the covered pixels): 1.6 and 1.0 of 255, and 30 and 20
with Blender's plain smooth normals on the same 44 triangles. The custom normals go through the engine's bake
unchanged.

The chamfer costs 32 triangles per box. Consoles drop it (`variant`). Where each chamfer
vertex came from is taken from the nearest original vertex after the bevel: the bevel mixes
the custom attributes of several vertices.

### 5. Baked maps

`bake_maps` rasterizes the low mesh's UVs and casts one ray per texel from a cage:

- `_n`: tangent space, green up, the frame the shader derives from the UVs (no stored
  tangent).
- `_orm`: occlusion (rays against the high mesh), roughness and metal from its materials.
- `_h`: height over the low surface, white highest; the range in meters is in the report.
- Edge padding, and a count of rays that hit nothing.

It is written in Python, not with Cycles: the same bytes on every run and no device setup.
It is meant for ornaments at a few hundred pixels; a 1024 map with 32 rays takes long.

A 128 px bake of a dome on a plate, lit from two directions, is 0.65 and 0.72 of 255 from
the high mesh (12.1 and 13.0 without the map).

### 6. Consoles

`variant(obj, tier="n64")` drops underground faces, chamfers and roof edges and bakes the
masks into vertex colors. For a model with a surface palette, `colors=False` only strips the
geometry: the engine's console bake makes the colors from the masks and keeps the tint slots.

### 7. Corner unwrap

U is solved over the whole run as a least-squares fit (edge by edge, the error weighted by
the edge's length), not carried face by face: a bent wall has no exact unwrap, and walking
it accumulates error into a visible break. Cuts follow corner lines edge by edge, chosen
over the flat panels so that each way round the walls is opened once. A cut is made a whole
number of texture repeats when that stretches the run by a quarter at most. A thick wall
with a door has three ways round; the third is geometry (twice the wall's thickness minus
the door's width), so one reveal edge keeps a fractional break, which the report names.

A way round that disagrees by a quarter of its own length or less (25 cm at most) is only a
bend and is not cut. A fixed 25 cm took a 5 cm post's whole way round for a bend and left
its U at zero.

### 8. What a helper keeps

Vertex groups are recreated on the rebuilt mesh. Meshes with shape keys are refused. A mesh
shared between objects is copied before it is written.

## Consequences

- `model inspect` lists the masks of an exported file, with or without a palette
  (`xtask/tests/model_masks.rs`). The smoke test reads the exported `.glb` itself.
- `kit check` (#370, ADR 0126) joins two pieces `age` bent with their borders locked and
  refuses them aged with nothing locked (`xtask/tests/kit.rs`, and the smoke test on its own
  exports).
- The engine reads the helpers' output as they meant it (`crates/platform-pc/tests/blender_bake.rs`,
  over small exports of the smoke test): `soft_edges`' normals survive the bake, and a square with
  `bake_maps`' normal map is lit like the relief it was baked from.
- Vertex masks need vertices: `loops` first, or the dirt at the foot of a tall wall is a
  straight gradient.
