# ADR 0130: Foliage — rules, a scatter that does not move, `TFOL` patches and wind

Status: accepted (January 2027). Issue #374. Formats: `assets/foliage/<name>.foliage.ron` v1,
`TFOL` v1, the scene's `foliage` field (scene v18, prefab v15), `<paint>.plants.ron` v1, the
`FOLI` chunk (TSCN v26), the scene's `environment.wind` (TSCN v29). Impostors far away were
measured and left out (§13).

## Context

A town needs grass, ferns, bushes and ivy in thousands, placed by rules rather than by hand,
the same on every machine, and moving in the wind. The budgets: PC and Web draw instances;
the consoles draw a few merged meshes; the base N64 draws none.

## Decisions

### 1. A rules file names the plants

`FoliageRules` (`trino_scene::foliage`): species (a model, plants per m², a scale and a slope
range, how far they tip to the surface, how much wind moves them, a tint range, whether they
cast shadows), the things
they keep off, a margin and a seed. Every problem is a `Problem { at, message }`, printed or
as JSON (`cargo xtask foliage check [--json]`).

### 2. The scatter is a function of the world, not a running generator

Candidate points come from a world grid, one cell of `1 / sqrt(per_m2)` metres per plant,
hashed by (seed, species, ix, iz). A cell's plant never depends on another's. So:

- moving a wall changes only the plants near it;
- a higher density only adds plants (whole layers, then a share of one more);
- a hand-erased part of a density map stays empty under any seed;
- the same input gives the same bytes on every host (integer hashes and the core's math, no
  `std` trigonometry).

What the world answers is a trait (`ScatterWorld`: the ground under a point, whether a point
touches a `keep_off` thing, whether it is in a room), which the products stage implements
(ADR 0129). A cap keeps the lowest ranks of each cell's hash, an even share of the whole.

### 3. `TFOL`: 8 m patches, 16 bytes a plant

Per patch its bounds and one run per species, ordered by rank, so that drawing the first `k`
of a run thins a distant patch evenly. A plant is a position quantized within the patch's
bounds, an octahedral up, a yaw, a scale, a tint and a rank. The reader
(`trino_core::foliage`) is `no_std`, allocates nothing and checks every range when it parses;
fuzz target `tfol`.

A species record also says how far its plants reach from their roots (the model's farthest
vertex at the largest scale, widened). `Foliage::draw` grows a patch's box of roots by it and
asks the renderer whether the box is in view (`Renderer::box_in_view`, which the PC and the Web
answer with the T&L's frustum grown by the frame's wind): a patch out of view is dropped before
any plant of it is read. A stereo frame, recorded once for two eyes, drops none.

### 4. Wind: a CPU reference and one draw state

`trino_core::wind::Wind` is a direction, a strength, a gust field (value noise over a lattice
scrolled by the wind, with an integer hash the GPU repeats) and a flutter. `WindFrame::sway`
says how far a vertex moves from its height above the draw's root: the plant leans along the
wind by `h² / (h + 0.5)`, keeping its length, and its upper parts shake.

A game sets the frame's wind with `Renderer::set_wind` and which draws move with
`Renderer::set_sway`. Both are defaults that do nothing, cleared at `begin_frame`, and gated
by `Caps::wind_sway` (PC native and Web).

- **Draw state, not a `ModelParams` field.** `ModelParams` is at its pinned size, and a state
  costs scene codegen, the N64's memo and its RSP rules nothing.
- **No new pipeline.** The GPU T&L reads the wind from its context uniform and the draw's
  response from four bits (27..30) of the instance's `misc.w`, which also holds the detail
  layer's scale and a level change's share (the layout is in `gpu_tnl.rs` and
  `shaders_tnl.wgsl`, beside each other's bits). Without wind or sway the picture is byte for
  byte what it was.
- **The CPU paths** (the fallback tessellator and the shadow casters) move the positions by
  the same function, so shadows bend with their plants.
- **What stands still:** skinned meshes (their pose is their movement), water and liquids (they
  have a swell), flat-shaded draws (their face normals are the rest pose's, and the GPU can't
  recompute them per vertex) and toon draws with a hull outline.

The flutter's mask is the height above the root, unless the model says (§12).

### 5. The engine's plants are a script

`tools/blender/foliage_models.py` makes a grass tuft (24 triangles), a fern (60), a patch of
ivy (36) and a bush (72): flat vertex colors, no textures, roots at the origin, normals leaning
up so both sides of a blade are lit alike. Origin `original`, CC0-1.0. They are in the
manifest in their own group, on the PC and the Web only: no console bake changes, and a console
scene that uses them grows nothing (§7).

### 6. The scene's `foliage` is a products stage

`foliage: (rules: "foliage/lawn", area: Box((8, 2, 8)) | Mesh("models/x") | Map(file, size),
density, seed)` on an entity, with `platforms.<p>.foliage` multiplying the density. The stage
(`trino_asset_pipeline::products`, ADR 0129) answers `ScatterWorld` from the scene: the ground
is the highest solid item's triangle under the point within the area's height, `keep_off`
matches tags and collider layers (colliders as their world boxes), a room is an interior cell
(not an exterior one: a lawn may be a child of the street's cell). A `keep_off` tag reaches
what is inside the tagged entity (children, a prefab's parts, a run's pieces); a door's or
gate's leaf (`leaf:<portal>`) is never ground and counts as `door`. A name that nothing
answers to is a `scene check` warning. A kept-off model's triangles block over the whole model's height, so
nothing grows inside a house with no floor; the same rule keeps plants from under the deck of
a kept-off bridge. A `Mesh` area takes its own surface, so it also asks what is over it: with
another surface within a metre above a floor-like triangle, nothing grows there (a house's
floor over the lawn it stands on).
A density map is the red channel of a PNG in `assets/foliage/`.

- **PC and Web:** one `TFOL` blob per area, in the scene's asset groups. The scene player,
  `scene shot` and the editor parse it and draw it with
  `trino_core::foliage::Foliage::draw`.
- **Consoles:** one merged mesh per 8 m patch (split at 65 535 vertices), vertex colors
  multiplied by each plant's tint, double sided, hidden past 60 m.

Plants grow outdoors alone, so they belong to the exterior cell (ADR 0133): the scene
player, the editor and `scene shot` draw them only when it is seen, and the consoles' merged
patches are in it. Without an exterior they are in no cell.

### 7. A console's plants are counted in triangles

`Caps::max_foliage_tris` is the most a scene's merged patches may hold: N64 0, N64 with the
Expansion Pak 1 000, 3DS 3 000, New 3DS 6 000, PC and Web no limit (they draw instances).
These are estimates, not measured on hardware. Past it the products report a problem, so
`scene check` and the bake fail and name the field to lower: a silent cap would leave a
garden half empty without a word. On the base N64 nothing grows and the report says so. The
design named it `max_foliage`; the unit is in the name because merged meshes cost triangles,
not plants. A merged patch holds positions, normals and vertex colors: a textured species is a problem
on a console, named, and not merged. A species whose model the manifest keeps off a target
(`platforms`) is not planted
there and the report says so; the engine's four plants are PC and Web only, so a console scene
using them grows nothing and no ROM changes.

### 8. A view thins with distance

`FoliageView { eye, density, near, far, thin }`: every plant up to `near` (12 m), then the
share falls to `thin` (a quarter) at `far` (60 m) while the rest widen by `1 / sqrt(share)`,
at most twice. The last sixth before `far` fades by shrinking. A plant's rank decides when it
goes, and it shrinks to nothing rather than popping. The quality preset's `foliage_density`
(Low 0.4, Medium 0.7, High and Ultra 1) and `lod_bias` scale it. The editor's Scene view
draws every plant; the Game view thins as the preset does.

The PC and the Web keep each patch's run of a species in an instance buffer of its own
(`Renderer::draw_plant_runs`), written once and dropped after 240 frames unused. A run's
plants are in the order they thin away, so a distance is a prefix: one instanced draw of
`0..n`, and presence, widening and the view matrix are the vertex shader's
(`shaders_tnl.wgsl`), measured from `FoliageView::eye`. A buffer is keyed by the run's plants
and by what the draw writes into every instance (light set, shadow receiving, palette): one
drawn into a render target and on the screen has two, each written once. Where a game gives
draws lights of their own (`set_light` per character, linear light), draw the garden before
them: each light state numbered ahead of it makes one more copy. The buffers count in the
video memory and in the mesh upload budget, of which they take at most half (a mesh has no
other way to be drawn), and they are written again after the GPU refused an allocation
(`forget_gpu_meshes`). Sent plant by plant: casting species, a species with a skeleton or
submeshes, the runs a per-pixel lamp reaches (the others stay kept), stereo, a debug view, a
painted mask set, a blob drawn under a matrix, and what the upload budget holds back.

**Shadows** are a species option, `shadow: true`, off by default:

| Tier | A casting species |
|---|---|
| Map (PC native, Web) | its shape in the shadow map, swaying; patches out of view are still drawn for it |
| Planar (a lower preset, the PC's 3DS look) | flat on the game's receivers, one shadow draw a plant: for a few bushes, not a lawn |
| Blob (N64) and the consoles' merged patches | nothing |

### 9. `FOLI`: a baked scene names its plants (TSCN v26)

A scene with plants on the PC or the Web is a v26 blob: v22's chunk directory (ADR 0133), the
8 bytes of v23 at the environment's end (zero) and the chunk `FOLI`, a `u32` count and the
blob ids (`trino_scene::foliage::foli_chunk`, `trino_core::foliage::foli_ids`). A game draws
them with one call, which allocates nothing:

```rust
let view = FoliageView::new(camera.eye);
baked.draw_plants(renderer, &view, visible, |id| platform.group_blob(id));
```

`visible` is the cell mask the scene's nodes are drawn with (`u64::MAX` without rooms): the
plants are the exterior cell's. A scene in an asset group has its blobs in the group:
`group_blob` answers those and boot's, while `blob` answers boot's alone and such a scene would
draw nothing. `render` has no platform, so a game takes the blobs in `update` once the group is
loaded (the showcase's `play.rs`, for the scene the editor has it play). On a console the
call does nothing and costs nothing: its plants are nodes. A scene without plants keeps its
bytes.

Exported Rust code has no chunks: `scene export` writes the same blob names and the exterior
cell as `pub static PLANTS: PlantList`, for a scene with plants alone (a scene without them
exports the same bytes). A game draws it after its nodes with
`trino_core::foliage::draw_plants(renderer, &view, &PLANTS, visible, blob)`, the function
`BakedScene::draw_plants` shares. The blobs come from the bake of the scene's `[scenes.*]`
entry (`blob = false` for a game that ships the code). The editor's export writes no
`PLANTS` (it runs no stage) and says so.

### 10. The wind is in the scene file (TSCN v29)

`environment.wind: Some((direction: (1, 0), strength: 0.25, gust: 0.6))`: where it blows on
the XZ plane, how far plants lean (0 to 4) and how much it gusts (0 to 1). The size and speed
of the gusts and the shake of the leaves are `Wind::BREEZE`'s: three numbers say what a level
designer sees, and twelve bytes hold them. The scene player, the editor's views and Play here,
`scene shot` and exported code (`WIND`) set it with `Renderer::set_wind`; a baked scene is a v29
blob whose environment is v23's with the wind after it (`BakedScene::wind`), and it holds all
that an earlier version may (the sun's `CASC` chunk of v28 too). Without `wind` nothing changes by a byte:
no field, no version, no exported constant, no call that draws otherwise. The consoles draw
their plants still. Which draws move is still the draw's own (`set_sway`; plants say theirs).

### 11. A person's paint survives a new scatter

A lawn's `paint: Some("paint/<scene>/<entity>")` names `<that>.plants.ron`, beside the scene
like ADR 0128's masks:

```ron
(version: 1, cell: 0.25, density: [(x: -4, z: 2, v: "0000ff80")],
 out: [(at: (1.5, 0.0, -2.0), r: 0.12)])
```

- `density` is a grid over the entity's own XZ, `cell` metres a side: each row is a run of
  cells from `(x, z)`, two hex digits a cell, the share of the rules' density that grows there
  (`00` bare, `ff` all; cells not named are all). It is read with bilinear blending.
- `out` is single plants taken out: nothing grows within `r` of the point (and within a metre
  above or below it). A click's radius is 0.6 of the way to the nearest neighbour, 15 cm at
  most, so it takes one plant.
- The scatter asks `ScatterWorld::painted(point)` and compares its share with the dice that
  already decide the density: painting only takes plants away and moves none. Since both are
  positions, another seed, another rule or a moved wall leave a bare patch bare.
- The file is in the entity's units, so a lawn that is moved, turned or scaled keeps its paint.
  Text, sorted and diffable; `scene check` names what is wrong in it, and a `paint:` line
  whose file is missing; fuzzed by the `ron` target.
- The editor's paint brush (ADR 0128) is the brush: with a lawn selected its panel has Density,
  Erase, Smooth and Take out, the same size, strength, falloff, Esc and one step of undo a
  stroke. The painted cells and the holes are drawn over the ground. `cargo xtask foliage
  paint|take|info` make the same strokes without the editor, in world x and z.
- Only a lawn written in the scene is painted: a prefab part's has no line to write.

### 12. A model may say what shakes (`FLUT`)

A glTF attribute `_FLUTTER` (a float, 0 stiff to 1 shaking fully, like `_SLOT`) bakes into the
TMDL section `FLUT`, one byte a vertex (0..=254). `WindFrame::sway_leaf` takes it in place of
the height's mask for the shake; the lean keeps the height's, so a mask says what shakes and
not what bends. A model without it is the same bytes and the same picture.

- **No new vertex stream.** Locations 0..14 are taken and 15 is the palette's. A mesh that
  sways never skins (§4), so its second-skin bytes are zero: the first of them holds the mask
  plus one, zero meaning none. The CPU paths and the shadow casters read the section itself.
- The consoles don't sway and don't read the section (no code, no RAM but the blob's bytes).
- The engine's four plants have no mask: theirs is the height's, as before.

### 13. No impostors for the far plants

Measured on the engine's lawn (60 x 60 m, 1920 x 1080 without MSAA, 11 205 plants drawn after
thinning, plants kept on the GPU, `xtask/tests/foliage_street.rs::the_cost_of_the_far_lawn`, three
rounds alone on the machine):

| Drawn | Triangles | Frame, median |
|---|---|---|
| The plants | 299 880 | 2.9–3.0 ms |
| The same copies as two triangles each | 22 410 | 2.2–2.6 ms |
| No plants | 0 | 1.3–1.4 ms |

The two-triangle copies are the least an impostor could cost: they have no atlas, no alpha
test and no overdraw of a square card. Thirteen times fewer triangles save 0.3 to 0.7 ms of
the plants' 1.6. An impostor would add textures, a second handover distance and an atlas per
species for that, so there are none. (Before plants were kept, each one cost its matrix, tint
and instance on the CPU: 6.9 ms, and the cards saved 1 ms of the 5.5.)

The same bench with the sun's map on: 4.0–4.6 ms with one post casting, 3.9–4.0 ms with
the lawn's bushes (`shadow: true`, 0.08 per m²) casting as well. The cost is the shadow
pass's; the casting bushes add nothing these timings can tell apart.

### 14. The walk back

`walking_back_from_a_lawn_changes_it_without_a_step` walks a camera from 8 to 65 m, zooming so
the lawn keeps its size: between neighbouring metres its coverage changes by at most 0.079 of
the full lawn's and its mean colour by 0.5/255 (limits 0.15 and 8/255). A metre before the
lawn's end 5 % of its cover is left (limit 10 %). With the fade by shrinking taken out of
`FoliageView::plant` that becomes 34 %, which pops at once, and the test fails. The step limit
alone did not see it (worst step 0.114 without the fade).

## Limits

- The base N64's image grew by 288 bytes, and its self-test's slack did not change.
- A turned house blocks the box that encloses its room: a house at 45 degrees leaves four
  bare corners.
- Only a surface 2 cm to 1 m above a mesh area counts as cover: a lawn grows through a rug or
  a road laid 1 cm over it unless that is tagged.
- A casting species (`shadow: true`) is sent plant by plant, out of view too, up to `far`.
- A patch is culled whole: a patch partly in view sends all its plants.
- The paint is a column over x and z: a lawn on a wall is painted by the metre across, not
  up, and a mesh area with two floors shares one map.
- The PC and Web rows of `scene budget` do not count the plants' triangles.

## The 3 ms budget is not met at High

**Issue #374 asks for a 60 x 60 m garden at High, 1080p, in 3 ms, and it is not met:** 6.98
and 5.72 ms measured, more than half of it MSAA. On a Renoir iGPU (RADV,
low-power adapter) the engine's lawn (23 318 plants) costs 6.98 ms seen from an edge (16 885
drawn) and 5.72 ms from the middle (12 362 drawn), the frame with plants less the frame without:

| Part | Edge ms | Middle ms |
|---|---|---|
| CPU: one draw call a patch and species | 0.91 | 0.61 |
| Vertex work (453 366 / 332 334 triangles) | 1.21 | 0.92 |
| Raster and shading at one sample | 0.96 | 0.86 |
| 4x MSAA on top | 3.91 | 3.34 |

(§13's 1.6 ms is the same lawn without MSAA from another camera, so the two agree: the plants
are cheap and the four samples are not.)

Overdraw is low (1.54 and 2.07 shaded fragments per covered pixel with the plants) and the
plants have no alpha test. `xtask --test foliage_bench` measures it.

What would meet it, or come near, is a choice for the project's owner, as each changes the
look. High's preset is left as it is.

| Choice | Edge / middle ms |
|---|---|
| High without MSAA | 3.04 / 2.33 |
| Half the plants, to 30 m, with MSAA | 3.31 / 2.85 |

The lever to pull first is the second row: fewer plants, and none past 30 m, which keeps the
edges smooth. It comes within 0.31 ms from the edge and meets 3 ms from the middle. Plants to
30 m alone give 5.26 / 5.04 and half the plants alone 4.40 / 3.34, so it takes both. MSAA is
the largest single part (3.91 of the 6.98 ms) but is a quality preset's choice for the whole
picture, not the foliage's.

**In a browser** (WebGL2 at 1080p on the Renoir iGPU, GPU time;
[how](0118-old-street.md#a-features-time-in-a-browser)): a lawn of 9,325 plants (144 draws) at
Medium adds 1.15 ms of GPU to the bare ground, and 1.07 ms with the wind: the wind is not measurable
apart (two rounds).

## Rejected

- **A random generator walked over the area:** one new wall would move every plant after it.
- **Bend in the model's own height:** it needs the mesh's bounds in the instance; the height
  above the root needs nothing and is the same for every species.
- **A separate wind pipeline:** double the pipelines of the GPU path for a branch.

## Consequences

- The self-test's `foliage` step draws a three-plant blob near, thinned and past its end on
  the PC and the Web.
- A dynamic mesh sways like any draw, its shadow triangles moved as they are kept.
- A sun map with swaying casters is drawn again every frame.
