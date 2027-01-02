# ADR 0130: Foliage — rules, a scatter that does not move, `TFOL` patches and wind

Status: accepted (January 2027). Issue #374. Formats: `assets/foliage/<name>.foliage.ron` v1,
`TFOL` v1, the scene's `foliage` field (scene v18, prefab v15), the `FOLI` chunk (TSCN v26).
The editor's brush, impostors far away and the overdraw view (issue #362) are open.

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

The flutter's mask is the height above the root. The issue asks for a vertex mask: the `SURF`
section (lane `palette`, not landed) keeps bits for it, and reading them is a change of one
factor on both paths.

### 5. The engine's plants are a script

`tools/blender/foliage_models.py` makes a grass tuft (24 triangles), a fern (60), a patch of
ivy (36) and a bush (72): flat vertex colors, no textures, roots at the origin, normals leaning
up so both sides of a blade are lit alike. Origin `original`, CC0-1.0. They are in the
manifest in their own group, on the PC and the Web only: no console bake changes until the
console patches exist.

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
blob ids (`trino_scene::foliage::foli_chunk`, `trino_core::foliage::foli_ids`). A game reads
the chunk and draws each blob with `Foliage::draw`; no engine host does it for a game yet. A
scene without plants keeps its bytes; a console's patches are ordinary nodes. Exported Rust
code (`scene export`) has no chunks, so no plants on the PC.

### 10. No wind in the scene file

A game sets the wind. The scene player and the editor draw the plants still: a scene has no
`environment.wind` yet.

## Limits

- A turned house blocks the box that encloses its room: a house at 45 degrees leaves four
  bare corners.
- Only a surface 2 cm to 1 m above a mesh area counts as cover: a lawn grows through a rug or
  a road laid 1 cm over it unless that is tagged.
- A casting species (`shadow: true`) is sent plant by plant, out of view too, up to `far`.
- A patch is culled whole: a patch partly in view sends all its plants.
- A game host draws no baked scene's plants yet (the `FOLI` chunk names the blobs).
- The PC and Web rows of `scene budget` do not count the plants' triangles.

## The 3 ms budget is not met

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
