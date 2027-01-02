# ADR 0129: Projected decals, cut into meshes at the bake

Status: accepted (January 2027). Issue #373, part of #381. Builds on the scene products of
the environment epic and on the decal bias of [ADR 0066](0066-texture-scroll-decals-and-wrap.md).

## Context

Tileable walls look alike until something breaks them: a leak under a sill, damp at the
foot of a wall, a crack across two kit pieces. `decal: true` already draws a quad lying in
a surface's plane over it. A screen-space decal needs passes the consoles and WebGL2 pay
dearly for. The other kind costs a draw and no pass: the box is cut against the triangles
under it when the scene is resolved, and the result is an ordinary mesh.

## Decisions

### 1. A projector component

```ron
decal: Some((material: "materials/leak", size: (0.6, 1.8, 0.4), angle: 60.0, fade: 0.1,
             order: 0, on: ["world"], rect: (0.0, 0.0, 1.0, 0.25))),
```

The entity's transform is the projector: it projects along its local -Z, `size` is the
whole box, depth last. `angle` leaves out faces turned further away. `fade` is the part of
the depth at either end over which the vertex alpha goes to nothing; a face that crosses
where that band starts is cut there too, since alpha is a vertex's. `on` names tags or
collision layers; empty is everything. `rect` is the part of the texture it shows, so one
sheet of marks laid out as a trim serves many decals in one draw. The entity has no model.

### 2. The cut

`trino_asset_pipeline::products::decals`, host only. The triangles of the static receivers
in the box are clipped against its six sides (Sutherland-Hodgman, every edge cut from its
inside vertex, so two triangles that share an edge get the same points), welded at 1/1024 m
through a `BTreeMap`, and given UVs from the projection. Normals and vertex colors are the
receiver's. Points are placed with `world::place`, as every product places them, so a decal
and its receiver coincide bit for bit and the depth bias works. No offset is added.

A receiver is `static`, opaque, not water and not a decal. A door's leaf (a `leaf:<portal>`
tag) is never `static`, nor is anything it holds, whatever it or its house says: it moves, and
a mark cut from it would stay in the doorway. Only originals are cut, never a cluster, a proxy or foliage. What is not static is skipped, and `scene check` warns; a
decal with nothing else under it is refused. Boxes smaller than a quarter unit (a world
drawn at 1/64) weld and drop slivers in proportion.

### 3. One mesh per order, material and cell

Decals of one `order`, material and cell are one mesh and one node, drawn with
`DrawFlags::DECAL | BLEND | CLAMP`. `products::apply` moves a door's item index with the
items it drops. The cell is the receiver's, not the projector's: a
decal is culled and loaded with what it lies on, wherever the entity sits (the editor
drops it at the root). A projector inside one cell that cuts a surface of another gets a
warning.

A baked scene keeps the blend and the order: TSCN node flag bits 20 to 25 hold the
`DrawFlags` past the two it had. No version moved: an older reader takes them as unset.
One mark there existed before this ADR: an entity with `shadow: (unshadowed: true)` now
keeps `NO_SHADOW_RECEIVE` (bit 20) in the bake, which dropped it before, so such a scene
bakes other bytes and, under linear light, the baked game leaves the sun's shadow off it
as the scene player did. No scene of the repository sets it. The node's name hashes the material, the cell's name and the
order, so adding a decal renames no other product. The projector leaves the export: consoles
load a mesh and no component.

A decal may cut 256 triangles, 64 on the N64, whose decals are CPU draws.

### 4. Burn

`platforms: (n64: Some((decal: Some(Burn))))` makes no mesh on that console: the decal's
texel at each receiver vertex in the box, times the tint, alpha and fade, is multiplied
into the receiver's colors, and a painted copy of the receiver is written. It costs no draw
and no texture, and its detail is the receiver's vertices: a wall of four corners shows
nothing. `scene check` says so when no vertex changes. A receiver's levels of detail keep
their own colors, so the burn goes at a lighter level: `scene check` warns.
Painted masks ([ADR 0128](0128-painted-masks-per-instance.md)) go over the burn, in the same
copy. A receiver whose vertex colors weigh surface layers (`vertex_weights`: the PC and the
Web) is not burned, and `scene check` warns.

### 5. What `scene check` says

Refused: a decal that touches nothing; one with nothing under it but what is not `static`;
one that cuts more than the limit; a water or liquid material; a `Burn` that colors no
vertex or cannot read the texture. Warned: a part of it over something not `static`; a
receiver with levels of detail; a receiver in another cell than the projector's; a receiver
whose parallax the decal does not march (§8). Each is judged per platform, from that
platform's own meshes.

The textures a decal samples count among a scene's assets: one in a group the scene does not
require (or stream by a cell) is an error of `scene check` and `assets check`, since the mark
would draw white. A projector that only burns samples none, and a model's material textures
are not counted, as before.

### 6. The editor

A material with `decal: true` dropped from Assets on a surface makes a projector there,
facing it. A surface that is not `static` becomes it in the same undo step, and the view
says so before the drop; one that cannot (it is animated, or the game's) refuses. With
Shift the material goes on the model, as any other. The drop also adds the group of the
material's texture to the scene's `requires`, in the same undo step. With a decal in the
scene the platform budgets come from a thread, since each platform cuts its own meshes, and
the manifest they read is read again when a master changes. Add component has **Decal**, and the Inspector edits every field. The products
are made off the UI thread; while only a projector moves, the last cut stays drawn until
the next one is ready, so a drag is followed a job behind. The job keeps its copy of the
resolved scene and the next one copies into it only the items that changed: a whole copy
of 10,000 was what the UI thread paid for each job (see Measured). The design's other way,
`cut_one` of the dragged projector against a kept `World`, was not taken: that `World`
borrows a copy of the scene too, and one projector's cut cannot replace its triangles in a
mesh it shares with the rest of its sheet. `cut_one` is public and the editor does not use
it.

### 7. The starter marks

Six marks, each its own drawing, one strip each of the trim `assets/trims/decals.trim.ron`:
leak, damp foot, soot, crack, moss and paint wear, 1024 × 2048 at 512 px/m, color with soft
alpha, with one normal map for the crack, the moss and the paint wear (PC and Web; `BC7` and
`UASTC`). `tools/decal_marks.py` writes them: the leak and the damp foot start from ambientCG's
CC0 leaking sets, the moss from its moss scan, the paint wear's under-coat from its plaster
scan; the soot and the crack are drawn by the script. Each has a material,
`materials/decal-<strip>`; dropped on a wall, the editor gives the decal the strip's rect and
its shape (2 × 1 m for the leak, 2 × 0.75 for the damp foot and the soot, 2 × 0.5 the rest).

The consoles have small copies in the same arrangement, so one rect means one mark
everywhere: 64 × 128 on the 3DS (`RGBA4`) and 32 × 64 on the N64 (`CI4`). A textured draw on
the N64 is alpha tested, not blended, so the marks have hard dithered edges there.

`sprites/decals` (64 × 64, `tools/decal_sheet.py`, material `materials/grime`) stays as the
self-test's sheet. Its step (`decals`, every target) draws the corner of two walls and a
sill with one mark over all three (`scenes/selftest-decals`) and probes each face; ares,
Azahar and the browsers keep the frame as a golden, `decals_corner`. No flicker over small camera moves
at 1, 10 and 50 m is `crates/platform-pc/tests/decal_corner.rs`.

### 8. Over a parallax (issue #366)

On the PC and the Web a decal over a receiver that marches one height map (`maps.height`
with a `parallax`, no layers, no palette, lit) marches it too, when the decal's material is
lit and has no layers or palette of its own. The receiver must be opaque or have an
`alpha_cutoff`: its submesh's tint, blend mode and texture (a mask without a cutoff blends
on the CPU path). The decal takes the receiver's height, depth, steps, fade, self shadow and
`write_depth`, and stays on the stones as the camera moves.

- **Data.** The decal's mesh carries the receiver's coordinates as well as its own (TMDL
  section `UV2 `, two `f32` a vertex, parsed on the PC and the Web), and its node a surface
  whose height map is the receiver's and whose parallax has `Parallax::UNDER`. Neither the
  surface's packed bytes, TSCN nor the scene codegen changed. Decals over different marched
  surfaces, or over none, are different meshes, so a decal over no parallax is the same
  bytes under the same name as before (`PRODUCTS_VERSION` 8 rebakes them).
- **No vertex attribute was free** on the GPU path: a still mesh's joint bytes hold the
  second coordinate (12 fraction bits, ±2048 repeats), the color slot and the flutter
  byte staying 0. The CPU path carries it in the triangle's layer weights (4.12 over the
  triangle's whole tile, 1/4096 of a repeat), since a decal has no layers to weigh. In both
  the vertex stage puts it in the `weights` varying.
- **The shader** is a fill of its own (`Fill::Under`, `surface_under.wgsl` over
  `surface.wgsl`), so no other draw's code moved: the receiver's march at its coordinate,
  the offset in it turned into an offset of the decal's by the two coordinates' change
  from pixel to pixel, and the height's tilt of the light read where the ray ended. It
  reads the height through the layers' repeating sampler, since the decal's own is
  clamped, so it needs no binding and no sampler of its own (WebGL2). The GPU path's
  coordinate is sign extended by shifts: `extractBits` translates to a function GLSL ES 3.00
  lacks, so the translation test refuses every later built-in.
- **Long marks.** The CPU path's vertex holds sixteen repeats from the whole repeat under a
  triangle's least coordinate, so the bake cuts a mark's triangles that span more than
  fifteen. A triangle over more than 240 repeats is not marched.
- **Depth.** With `write_depth` the decal's blended pipelines give the depth of the point
  they show too, so the decal is tested where the receiver is, with its bias in front.
- **Draw order.** A marched mark is another pipeline with other maps than the marks beside
  it, and in depth order among them the CPU path's stream would take a draw call at each
  switch (the old street went from 286 to 560 calls in its widest view). So within one
  `order` the marked marks are drawn first, grouped by surface and texture, and the rest of
  that order after them by depth, on both T&L paths: `order` always wins. A marked mark lies
  on an opaque surface, so what blends in front of it still comes over it. Two overlapping
  marks of the same `order`, one marched and one not, show the unmarched one over.
- **Pipelines.** The first marched mark's are asked as a new fill's: warm-ups asked before
  it build them for what frames draw with. A mark takes none of the shortcuts a surface's
  own march may take far away (a relief without layers or self shadow, the flat pipeline
  past the fade): it marches in full, to its fade.
- **Quality.** `surface` off: the decal is a plain flat draw, as its receiver is. Low to
  High: the receiver's level.
- **In the browsers** the self-test draws a tinted mark over its marched `parallax` card and
  probes the card's cells under it, on WebGL2 and WebGPU.
- **Consoles** march nothing: no `UV2 `, no surface, the same bytes and pipelines. The
  base N64 takes no code (everything is compiled for the PC and the Web alone).

Not marched, and `scene check` says so: a see-through receiver, one whose height is layers'
or a palette's (their height is a blend of up to four pictures by a mask and vertex weights,
which the decal's draw can't bind or carry), and a decal with an unlit, layered or palette
material.
Not carried: `relief_edges`' strip (the decal marches it whole), the receiver's normal map,
and a receiver's `uv_scroll`. A decal's picture shifts inside its mesh, so one that is
opaque at its `rect`'s edge shows some centimetres of the sheet beside it at a grazing
angle: marks need a clear border, as the starter's have.

## What doesn't work

- **Order between decals that overlap** is their `order`, on the PC's native picture and
  the Web (marched marks of one `order`: §8). The consoles and the PC's console profiles
  sort blended triangles by their farthest corner, so two overlapping decals can come out the other way there.
- **A receiver with LODs**: the decal is cut from the base mesh, so it floats or sinks at
  a lighter level and stays when the receiver is culled. `scene check` says so.
- **Dynamic, skinned and moving receivers** get nothing.
- **Soft edges on the N64**: `fade` and a translucent tint don't blend there.
- **The receiver's surface maps** (#365): the decal's mesh carries its own material's maps and
  layers (PC, Web), not the receiver's, so a normal map under a decal is not seen through it.
- **Parallax** (#366): only a single height map is marched under a decal (§8). Over layers
  or a palette a decal floats by up to the depth, and `scene check` says so.
- **Burn** needs vertices where the mark is.
- Decals born at run time are not part of this.
- **A project's own game on a scene its manifest does not list** (Play from the editor,
  ADR 0100) shows no decals and no plants: that scene is baked from its entities alone, and
  the run says so on the terminal, and `scene check` warns of such a scene. List it in the
  manifest. Play here shows both.

## Measured

**In a browser** (WebGL2 at 1080p on the Renoir iGPU, GPU time;
[how](0118-old-street.md#a-features-time-in-a-browser)): the old street without its decals is 0.7 ms
cheaper at the street camera (rounds 0.5 to 1.0) and 0.1 ms at a house's wall, at Medium.

A GitHub runner (4 CPUs, 16 GB), release build, 2027-01-01
(`tests/decals.rs::cut_time_on_ten_thousand_entities`): 10,000 entities, 100 of them decals
on 9,900 static posts.

| What | Time |
|---|---|
| resolve of the scene | 17 ms |
| the decals stage, first run and three more | 22.3, 21.4, 21.3, 21.2 ms |
| the world the stage cuts against | 0.76 ms |
| the 100 cuts (1,682 triangles, one mesh) | 3.9 ms |

What the editor's UI thread does while a projector is dragged, medians of nine on the same
runner (`the_ui_threads_share_of_a_drag`, 10,001 items):

| What | Time |
|---|---|
| copying the resolved scene for a job (what it did) | 4.4 ms |
| bringing the job's own copy up to date, one item moved (what it does) | 1.9 ms |
| the hash that says the overlay's indices still hold | 0.27 ms |

So the frame that starts a job pays about 2.2 ms, still a little over the 2 ms aimed at.
The rest of it is the comparison of 10,000 items; taking the changed ranges from the
editor's kept resolve would remove it, but an open prefab instance renames owners outside
that record. The figure was accepted as it is (2027-01-01).

`cargo xtask scene check` on the whole repository, five runs each, alternating: 0.84 s on
`main` before the products stage, and on the epic's work without projected decals and with
them; the differences are within the runs' spread.

The base N64's image grows by 600 bytes (320 of `.text`, 280 of `.rodata`) over the build
without projected decals: the self-test step and the two flag bits a baked node now reads. The
self-test's slack there with the corner step is 65,536 bytes against a gate of 32,768
(ares, on a GitHub runner).

What one decal costs the N64's CPU, in ares (`TRINO_DECAL_COST`): the corner's frame takes
2.60 ms without its mark and 4.65 ms with it, 13 blended triangles. ares does not time the
RDP, and no 3DS time was measured.

100 decals on the ground of the old street (1,102 draw items against 1,002, about 1,250 more
triangles, one more draw), on a laptop, 1920 × 1080, the native profile at High, 300
frames, three runs of each alternating:

| Old street | without | with 100 decals |
|---|---|---|
| frame, average | 15.4 to 15.5 ms | 16.0 to 16.1 ms |
| `gpu_us`, median (spread) | 11.9 ms (11.6 to 12.0) | 12.3 ms (11.1 to 13.6) |
| `pipes=` | 17 | 21 |

The GPU's spread between runs is wider than the difference, so no GPU cost is claimed.

A drag of one of the decals in the editor (the kittest harness, release build, medians of
the dragged frames, two runs alternating): 321 and 333 ms before the budgets kept their
manifest by its own key, 324 and 324 ms after. At 1,102 items the budgets were already
made by a thread, so the change shows only in scenes of 200 items or fewer and in the
manifest's reread. The same street with no decal drags at 301 ms a frame. The thread's
budgets take 1.1 s with the 100 decals and 0.1 s without.

**A decal over a marched wall (§8)**, 2027-01-02, on a laptop (AMD Radeon integrated, RADV
RENOIR, Vulkan), release build, 1920 × 1080, 4× MSAA, the mark covering 37% of the frame
(`tests/parallax.rs::cost_of_a_decal_over_parallax_at_1080p`, 24 alternated pairs of the
same frame with the mark flat and marched, over a marched wall both times). The card's
clock read between blocks was 400 MHz, its lowest step.

| Level | flat mark | marched mark | difference |
|---|---|---|---|
| one shift (Low) | 3.18 ms | 3.56 ms | 0.45 ms |
| march (Medium) | 3.83 ms | 4.37 ms | 0.66 ms |
| march and shadow (High) | 4.69 ms | 5.55 ms | 0.90 ms |

(The difference is the median of the pairs' differences.) On the same machine, at a 360 ×
240 picture, a marched mark differs from its wall alone in at most 376 of about 60,000
pixels by more than 2/255 and in at most 8 by more than 24/255, over three camera moves,
three levels, both tiers and both T&L paths, with and without `write_depth`
(`a_decal_over_a_marched_wall_stays_on_its_stones`). The corner's mark loses no pixel to
its wall at 1, 10 and 50 m, native and the N64 and 3DS profiles; without the decal's bias
it loses 64,306, 94,804 and 95,062 pixel samples over the same moves (`decal_corner.rs`).
