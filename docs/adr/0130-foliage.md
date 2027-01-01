# ADR 0130: Foliage — rules, a scatter that does not move, `TFOL` patches and wind

Status: accepted (January 2027). Issue #374. Formats: `assets/foliage/<name>.foliage.ron` v1,
`TFOL` v1. The scene's `foliage` field (scene v18, prefab v15), the bake of patches into a
scene (TSCN v26), their drawing, the editor's brush and the console patches are the next
steps of the issue and are not in this record yet.

## Context

A town needs grass, ferns, bushes and ivy in thousands, placed by rules rather than by hand,
the same on every machine, and moving in the wind. The budgets: PC and Web draw instances;
the consoles draw a few merged meshes; the base N64 draws none.

## Decisions

### 1. A rules file names the plants

`FoliageRules` (`trino_scene::foliage`): species (a model, plants per m², a scale and a slope
range, how far they tip to the surface, how much wind moves them, a tint range), the things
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
  response from four free bits of the instance (ADR 0016 §13's detail word). Without wind or
  sway the picture is byte for byte what it was.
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
up so both sides of a blade are lit alike. Origin `generated`, CC0-1.0. They are in the
manifest in their own group, on the PC and the Web only: no console bake changes until the
console patches exist.

## Rejected

- **A random generator walked over the area:** one new wall would move every plant after it.
- **Bend in the model's own height:** it needs the mesh's bounds in the instance; the height
  above the root needs nothing and is the same for every species.
- **A separate wind pipeline:** double the pipelines of the GPU path for a branch.

## Consequences

- `ScatterWorld` is the contract the products stage has to meet.
- A dynamic mesh sways like any draw, its shadow triangles moved as they are kept.
- A sun map with swaying casters is drawn again every frame.
