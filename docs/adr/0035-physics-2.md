# ADR 0035 — Physics 2.0: a broadphase, shape casts, triggers, a character controller, ramps and mesh colliders, a fixed-point mode

- Status: accepted (2026-10-25); extended by Physics 2.1 (2026-11-02, GitHub #115, §10–§15)
  and by Physics 2.2 (2026-12-21, GitHub #181, §16–§24: decided, the measurements of §23
  come with the implementing PR)
- Issue: GitHub #66
- Supersedes: nothing. `trino_core::physics` keeps `Aabb`, `move_aabb`, `raycast` and
  `overlapping` unchanged; this adds to it.

## Context

`trino_core::physics` was the N64-era minimum: boxes, an axis-resolved mover
(`move_aabb`), a slab raycast and an overlap scan, every query a linear pass over a
slice. Each game rewrote the rest:

- castle64 had its own controller loop (gravity, substeps, moving platforms);
- slopes were boxes;
- Solid Eleven ran its own Q16.16 ball;
- a stadium or a Plan & Party venue paid O(n) per query;
- nothing gave triggers, shape casts, one-way platforms or steps.

## Decision

### 1. Broadphase: a static XZ grid in caller buffers (`StaticWorld`)

- **Shape.** Levels are wide and flat, so the grid is 2D (XZ) and a column of solids
  shares a cell list.
- **Memory.** `StaticWorld::build` writes two `u16` buffers the caller owns:
  - the sizes come from `StaticWorld::size`;
  - nothing is allocated, so a console keeps the buffers in its level state;
  - the limit is 65 535 solids and references.
- **Order.** Cells list their solids in ascending order.
- **Overlaps.** A query reports each solid once, in the first cell it shares with the
  query box. The results are sorted, and a short buffer keeps the lowest indices.
- **Rays** walk the grid with Amanatides–Woo. They stop once the next cell starts past
  the best hit. Ties go to the lowest index.
- **The contract.** Every grid query returns what a scan of the same slice returns, bit
  for bit:
  - the references are `overlap_solids` and `raycast_solids`;
  - `crates/core/tests/physics_world.rs` checks them on 500 solids, short buffers
    included.
- **Dynamic solids.** `World` pairs the grid with a small dynamic slice, scanned
  linearly. Dynamic solid `k` has index `statics.len() + k` in every result.
- **Layers.** A `Solid` has `layer` bits and every query a `mask`; a solid takes part
  when `layer & mask != 0`.

Not chosen:
- **A BVH for boxes:** more code, and on the N64 the uniform grid's cell walk is cheaper
  for axis-aligned content.
- **Rapier:** `std`/alloc-heavy, too large for 4 MB, and different results per
  target.

### 2. Shape casts and triggers

- **`CastShape::{Sphere, Capsule, Box}` swept from a point to another.**
  - A sphere against a box is exact: the earliest contact over three face slabs, twelve
    edge cylinders and eight corner spheres.
  - A Y-aligned capsule is a sphere against the box grown along Y by its half segment.
  - A box against a box is a ray against the Minkowski sum.
  - A shape that starts inside reports `inside` and the way out.
    (Superseded in part by §19 and §18: that normal is a hint without a depth; for a box
    it is the nearest face's, the direction `penetration` takes, and it is zero only for
    a round shape whose centre is on the surface; the depth is `penetration`.)
  - Ramps and one-way boxes are cast against as their box. A ray hits a ramp's slope
    (Cyrus–Beck over the wedge's seven planes).
- **`TriggerTracker<N>`** records (body, trigger) pairs per frame:
  - `end_frame` emits Enter / Stay / Exit by a sorted merge, ordered by (body, trigger),
    so every platform gets the same list;
  - a full tracker counts what it dropped.

### 3. The character controller (`CharacterController<S>`)

- **The body is a box on every target.** `ControllerConfig::capsule` maps a capsule to
  its box. This is the N64-era cost model, and it is deterministic: no target collides
  differently.
- **The move is `move_aabb`'s.** It goes one axis at a time (X, Z, then Y) with the same
  contact skin, over a slice of `Surface`s visited in index order.
- **With every option off, it is `move_aabb` bit for bit.** The operations are the same
  and in the same order:
  - `with_options_off_the_controller_is_move_aabb_bit_for_bit` replays castle64's own
    loop on 39 random worlds × 900 frames;
  - that is why castle64 moved onto the controller with every golden, perf counter and
    bot run unchanged.
- **The options, all data:**
  - **Steps:** a ledge within `step_height` is climbed if the body fits on top.
  - **Snapping:** a grounded body follows the ground down by up to `snap_down` per
    substep.
  - **Slopes:** see §4.
  - **One-way platforms:** a `SurfaceKind::OneWay` box is solid only to a body whose feet
    were at or above its top before the move.
  - **Moving platforms:** `carry(delta)` before `step`, while `standing_on` is the
    platform. `step_world` keeps `standing_on` in world indices between frames.
  - **Coyote time and jump buffering:** `jump(pressed, speed)`. With both off it is
    `pressed && on_ground`.
- **`step_world`** gathers the surfaces near the frame's move from a `World`, at most
  `STEP_WORLD_CANDIDATES` (64), and reports `truncated`.

### 4. Ramps and mesh colliders

- **Ramps (`Shape::Ramp { half, dir }`).** A box whose top slopes from its bottom on one
  side to its top toward `RampDir`:
  - **Height.** The body's footprint takes the slope's height at its highest point.
  - **Walkable ramps.** The walk lifts the body within the slope's rise, plus the skin.
  - **Steep ramps** (past the body's `max_slope_tan`) are walls. A body landed on one
    slides downhill and is not grounded.
  - **Turning.** (Still true after §17: only boxes turn exactly.) A ramp turned with
    its entity picks the nearest world direction (exact
    for quarter turns).
- **Mesh colliders (`Shape::Mesh { mesh, half }`).** `mesh` is the blob
  `collision/<model>`, a `TCOL`:
  - **Contents:** vertices, triangles and a BVH. The core's `write_tcol` writes it into
    a caller buffer (median split over centroids, four triangles per leaf) and
    `MeshCollider::parse` validates it in place:
    - every index and range is checked;
    - children come after their parent, so the tree is acyclic;
    - its depth is bounded.
  - **Placement.** A `MeshInstance` places a mesh under its entity's matrix. Queries
    transform the query box into the mesh's space and the visited triangles out, so a
    rotated mesh works.
  - **Ground.** Walkable triangles (`normal.y >= min_normal_y`) hold a body up at the
    plane's highest point over its footprint, clamped to the triangle's height range.
  - **Walls.** Steep triangles block a body that overlaps them (Akenine-Möller
    triangle–box test).
  - **Rays** hit meshes too (Möller–Trumbore).
- **The manifest's `collision` key:**
  - a master path (a simplified mesh);
  - `"visual"` (the visual mesh's triangles, welded, degenerate ones dropped);
  - `"auto-hull"` (the convex hull: incremental, f64, deterministic).
  It bakes `collision/<name>` on every target. Neither a model's `platforms` (a proxy
  kept out of a console's picture still holds a body there: what the Unity importer
  writes) nor its per-platform variants change it: collision is gameplay.
  On the N64 and the 3DS the blob rides its model's asset groups, as an animation graph
  does, so that a level's mesh is not resident in every ROM of the project: a grouped
  model's is read with `Platform::group_blob` once the group is loaded.
- **The budget.** `Caps::max_collision_tris` is 4096 on the N64, 16 384 on the 3DS and
  10⁶ on the PC and the Web. `physics check` and the editor's HUD hold a scene to it.

### 5. A fixed-point mode (`Scalar`)

- **The scalar.** The controller, its surfaces and its options are generic over `Scalar`:
  - `f32`, the default, which castle64 runs;
  - `Fx`, Q16.16 in an `i32`:
    - products go through `i64` and an arithmetic shift;
    - quotients truncate toward zero and saturate at ±`i32::MAX`;
    - `sqrt` is an exact integer floor.
- **Code size.** Only the instantiations a game uses are compiled.
- **Meshes.** Triangle meshes are `f32` only. `MeshQuery` is implemented for `f32`, so a
  fixed-point controller cannot be handed a mesh. `NoMesh` is the empty type for a level
  without any.
- **Range.** Q16.16 holds ±32 767, and products of two coordinates must fit, so a
  fixed-point level stays within ~150 units or is scaled down (Solid Eleven draws at
  1/64).

### 6. Formats

- **Scene RON:** no version bump; every new field is optional and defaulted.
  - `collider` gains `layer` (a name, written bare), `one_way`, and the shapes
    `Ramp(size, dir)` and `Mesh("models/x")`.
  - Entities gain `character: (height, radius, max_slope_deg, step_height)`.
- **`assets/physics.ron`** (v1): up to 16 layer names, bit 0 the default, and the
  `ignore` pairs that pass through each other.
  - The editor's Project › Physics page and `cargo xtask physics layers` write it.
  - The bake writes it as `physics/layers` (`TPHY`: a mask per layer,
    `LayerMatrix`).
- **TSCN v7:** each node ends with a 24-byte physics block:
  - the collider's layer, one-way, ramp direction and mesh blob;
  - the character (flag bit 16);
  - shapes 4 (ramp) and 5 (mesh).
  v6 blobs are refused, like every older version: rebake (ADR 0005 §3).
- **`SceneNode::character`**, `Collider::{layer, one_way}` and the codegen template all
  gained fields. `examples/showcase/src/showcase_gen*.rs` were regenerated (only the new
  fields moved).

### 7. Tools and the editor

- **`cargo xtask physics check [scene..] [--json]`** reports:
  - counts, the grid's size and the budget per platform;
  - problems: overlapping static solids, mesh colliders without a baked collision,
    triggers without a name of their own, unknown layers, ramps no character can walk.
- **`physics query <scene>`** answers what the engine's queries answer, for an agent
  without a GUI: `--ray`, `--cast`, `--overlap`, `--drop` (a character settles).
- **`physics layers`** prints and edits the matrix.
- **The editor:**
  - **Scene view gizmos per shape:**
    - boxes;
    - rings for round shapes;
    - one-way boxes with an up arrow;
    - ramps as their wedge;
    - mesh colliders as their triangles;
    - triggers filled;
    - character bodies with their step height.
  - **The Inspector:** Ramp and Mesh shapes, a layer from the project's list, one-way, a
    Character component.
  - **Project › Physics:** the layers and their matrix (`TRINO_EDITOR_PROJECT_PAGE=physics`).
  - **Simulate controller** (`TRINO_EDITOR_PHYSICS=sim`): Play here walks the `player`
    on the engine's controller (any scene's `character` body does it on its own) and
    draws the overlay:
    - its body;
    - the ground normal;
    - the step probe;
    - a status line.
  - **The budget HUD's collision line:** solids, one-way, ramps, triggers, mesh
    triangles against the console's limit, and an N64 estimate per body.

### 7a. The castle64 migration

- **What moved.** castle64's player jumps and moves through `CharacterController<f32>`
  with every option off.
- **What stayed.** Its `pos`/`vel`/`on_ground` fields stay the game's, because the bot,
  the HUD and the tests read them. The game hands them to the controller around the
  step. Its mover carry stays its own, applied before the step as before.
- **Why not more.** A nonzero `step_height` would change how its bot takes short box
  edges, so steps, slopes and snapping are shown in the physics playground, not in
  castle64's levels.

### 8. Measurements (emulated time, the self-test's `physics` step)

The 500-solid venue (400 × 400 m, four layers, a floor), and castle64's hub frame:

| Query | N64 scan | N64 grid | New 3DS scan | New 3DS grid |
|---|---|---|---|---|
| 64 rays | 116 021 µs | 6 024 µs (19.3×) | 20 375 µs | 1 089 µs (18.7×) |
| 16 controller steps | 11 984 µs | 2 445 µs (4.9×) | 1 112 µs | 389 µs (2.9×) |
| hub frame (17 solids: camera ray + player step) | 169 µs | 183 µs | 30 µs | 25 µs |

- **The venue.** The grid pays for itself on dense levels.
- **The hub.** Its 17 solids don't need it (on the N64 the grid is even slower there):
  the scan is what castle64 still does.
- **Scope.** One build, with the physics code `optimize(size)` on the consoles (§9).
  Both tiers of each console measure within 1 %. The ratios are far beyond the ~20 %
  that code layout moves.

### 9. The base N64's RAM

- **The problem.** The self-test ROM grew ~100 KB of `.text`, which lives in RDRAM, and
  main's base-N64 self-test had ~29 KB of slack over its 128 KB heap gate. The growth
  also brought out GitHub #110's fragmentation.
- **What fixed it:**
  - console `optimize(size)` on the physics code;
  - one compiled controller `step` per scalar (`Scalar::controller_step`), where a
    generic copy per crate and mesh type had cost 8 KB each;
  - meshes as `&[&dyn MeshQuery]`;
  - an insertion sort for the query buffers;
  - `ShowcaseGame::write_blank` / `EntityStore::write_new` instead of a 44 KB `static`
    blank;
  - `N64Renderer::trim_buffers` and the micro scenes' flat copy cached first (#110).
- **The result.** The base self-test ends with 166 KB free (main: 157 KB).
- **`N64_COST`** gains `us_per_collision_solid` (9.9 µs) and `us_per_grid_ray`
  (94 µs). The editor's estimate reads them.

## Consequences

- **Every target collides alike.** The course hash of the `physics` step is pinned to the
  PC's (`0xba581be1` f32, `0xffa322c7` fixed point) and reproduced bit for bit in ares
  and Azahar.
- **Rigid-body dynamics stay out of the core.** Games that need it, like Solid Eleven's
  ball, keep their sims on top of the queries. Solid Eleven evaluated the fixed-point
  mode: its `Fx` matches the engine's bit for bit over 20 000 random operations, so the
  sim could take the engine's controller and queries without its match hash moving. It
  keeps its own sim: the pitch has nothing to collide with but the goal frame, which its
  ball physics models in detail.
- **Not done in #66, done in #115 (§10–§15):**
  - shape casts against triangle meshes;
  - the capsule decision (§11: the body stays a box on every tier, declared in `Caps`);
  - grid buffers baked into TSCN;
  - per-cell physics for scene streaming (BACKLOG P2 #11).
- **Unmeasured:** real hardware (as with every number here).
- **Superseded by Physics 2.2 (§16–§24):** a box turned about Y no longer collides as
  its bounding box in rays, casts, overlaps and triggers (§17, §18); an overlap has a
  depth and a direction (§19); the baked section is TSCN v10's (§20).

## Physics 2.1 (GitHub #115)

### 10. Shape casts and overlaps, exact against meshes, ramps and one-way boxes

- **A small convex polytope** (`physics/convex.rs`): a triangle, the triangle extruded by
  ±`seg` along Y, a ramp's wedge, the wedge extruded. The constructors compute the face
  normals (Newell), the scale and the volume test once.
  - **Spheres:** a ray against the polytope grown by the radius. Its boundary is the
    faces moved out by `r` (both sides), a cylinder round each edge and a sphere round
    each vertex. Each piece lies on or inside the grown solid and together they cover its
    boundary, so the earliest hit among them is the exact first contact. Degenerate
    pieces are skipped.
  - **Y-capsules:** a sphere against the polytope extruded by the half segment (the
    Minkowski sum with the segment). This is not the box trick of §2: a capsule passing
    beside a box's top edge with its cap clears it (tested).
  - **Boxes:** the swept separating-axis test over the box's axes, the face normals and
    the box axes crossed with the edges; the contact is the latest entry.
- **Meshes:** `MeshInstance::shape_cast` / `overlap_shape` walk the BVH with the swept
  bounds in mesh space (grown by 1e-3 so the inverse transform's rounding drops nothing)
  and test each triangle's world corners. `shape_cast_mesh_scan` /
  `overlap_shape_mesh_scan`, the brute force, run the same per-triangle test on every
  triangle: the BVH path equals them bit for bit, hit and triangle (ties: the lowest).
  A triangle outside the swept bounds is skipped before the exact test (both paths).
  `shape_cast_meshes` picks the earliest over several meshes.
- **Ramps** are their wedge in shape casts, `overlap_shape` and `overlap_aabb` (a box
  meets the wedge where `q ∩ box` reaches below the slope's plane: no polytope needed).
  Rays already hit the slope (§2).
- **One-way boxes** stop a cast only when the shape's bottom starts at or above the top
  (within the contact skin): solid from above, like the controller's. A motionless
  overlap has no direction, so it still reports their box.
- **The contract** (grid == scan) holds with all of it: `overlap_solids`,
  `shape_cast_solids` and the new `overlap_shape_solids` use the same tests.
  `step_world` gathers its candidates by bounding boxes (`overlap_bounds`, a superset),
  so the controller saw no change and every course hash kept its bits.

### 11. Capsules: the body stays a box on every tier

- **Decision.** `Caps::capsule_bodies` is `false` on every table (N64, Expansion Pak,
  3DS, New 3DS, PC, Web).
- **Why.** A capsule body on the PC and the Web only would make one game move one way on
  the N64 and another on the PC. Replays (`TREC`, #67) and lockstep netplay are
  cross-target by construction, and castle64 is `move_aabb` bit for bit. A capsule body
  on every tier would cost the N64 the axis-resolved box mover the cost model is built
  on.
- **What games get instead.** Capsules and spheres are exact in every shape cast and
  overlap, against boxes, ramps and meshes, on every tier (§10).

### 12. Fixed-point meshes (`FxMesh`)

- `FxMesh::build` converts a `MeshInstance` once, at load, into caller buffers: world
  corners rounded to Q16.16 and a unit normal per triangle, plus the BVH's nodes with
  bounds recomputed bottom-up in Q16.16.
- **The normal** is the cross product of the edges in `i64` on the raw bits, shifted
  under 2^30 and normalized with an integer square root: no floats after the load.
- **Queries** (`MeshQuery<Fx>`): walkable support (the plane's height over the footprint)
  and steep-triangle blocking by separating axes, all `i64` on the raw bits. The
  conversion uses f32 once per vertex; f32 adds and products are IEEE on every target,
  and the self-test pins the course over it (`PHYSICS_FX_MESH_HASH` `0x5d3c8f29`) on PC,
  ares, Azahar and the browsers.
- **Range:** ±256 units (edges and coordinates); the fixed-point controller's own range
  (§5) is tighter.
- `CharacterController<Fx>` takes `&[&dyn MeshQuery<Fx>]` as the f32 one does: one
  compiled step per scalar (§9).

### 13. Physics per cell and the baked section (TSCN v9)

- **Parts.** `CellPart`: one cell's solids gridded (their own `StaticWorld`), its
  triggers, and fixed global indices (`base + k`). Parts ascend by cell, `NO_CELL` (the
  level outside any cell) last and always loaded.
- **`CellWorld`.** The parts, a loaded-cell mask (`set_loaded`) and a dynamic list.
  Rays, casts and overlaps visit the loaded parts and equal a scan of their solids in
  global order (tested over random masks). Indices never shift when a neighbour streams,
  so a `standing_on` or a trigger key stays valid.
- **The controller:** `step_in(dt, &dyn SolidSource, meshes)` takes a `World` or a
  `CellWorld`; `step_world` is it for a `World`.
- **Ground across a stream.** A body standing on an unloaded cell's floor loses it and
  falls. Games keep the cells under their bodies loaded: `loaded = groups ready |
  cells_under(body)`. `CellGroups::ready_cells` gives the first half.
- **Triggers across a stream.** `TriggerTracker::end_frame_held(out, live)` keeps a pair
  whose trigger's cell unloaded (no Exit). Back in a loaded cell, a body still inside is
  a Stay, never a second Enter; one that left meanwhile is an Exit. Held pairs take
  room in the tracker: size `N` for the live pairs plus the held ones. A full tracker
  drops a held pair (counted in `dropped`) silently, and it comes back as an Enter.
- **The section.** (TSCN v10 adds a table of turned boxes after it, §20.) The bake
  gathers the nodes' colliders (`gather_nodes`), sorts them by
  cell, grids each cell at `grid_cell_size` and writes the result (`write_section`)
  after the data table. The environment's last 8 bytes point to it (TSCN v9).
  `BakedPhysics::decode` gives the parts back, gridded as baked (`StaticWorld::from_raw`
  validates every list).
- **The migration (ADR 0005 §3).** A v8 blob still parses: no section, and
  `physics::load_scene` gathers and grids its nodes at load, the same parts (tested). A
  scene in its own asset group reads through `TscnView` (`BakedScene` needs `'static`
  bytes, a `group_blob` doesn't live that long).
- **Tools.** `physics check` reports each cell's part, grid and the section's bytes;
  `physics query --cells <mask>` queries with only those cells loaded. The editor's Play
  › Physics cells toggles the mask, the Scene view grays unloaded cells' colliders and
  labels each cell with its physics, the budget HUD's collision line counts cells and
  the baked bytes.

### 14. castle64 on the controller's options

- `player_body()` turns on `step_height` and `snap_down` (0.3 m). castle64's levels had
  no ledge or drop that low, so the options alone changed nothing. A stone landing of
  two 0.25 m steps now sits on the hub's route to the green door: the bot walks up and
  down it without jumping, and the whole game (four stars and the throne room) still
  clears. The run climbs 3 ledges and snaps 4 times (`bot_plays_the_whole_game`).
- No slopes: castle64's levels are boxes drawn as cubes. Slopes stay in the physics
  playground and the course of §8.
- Every frame that shows the landing, the bot's recording and the perf baselines were
  re-blessed (the PR lists them).

### 15. Measurements (emulated; the self-test's `physics cells` and `physics casts`)

- **Load of a 200-solid venue** (`scenes/physics-venue.scene.ron`, four cells): its
  physics from the baked section against a v8 load (gather the nodes, grid each cell),
  the mean of 4 loads:

  | Target | Baked section (v9) | Gathered and gridded (v8) |
  |---|---|---|
  | PC (debug test build) | 7 µs | 25 µs |
  | New 3DS (Azahar) | 545 µs | 2 318 µs |
  | Old 3DS (Azahar) | 562 µs | 2 318 µs |
  | N64 + Expansion Pak (ares) | 3 354 µs | 6 982 µs, re-gridding only |

  On the N64 the "before" grids the decoded solids again but leaves out the node
  gather, whose code does not fit the base console's self-test heap (below): the real
  v8 cost there is higher. The N64 numbers come from the branch's 8-layout sweep; the
  final ROM leaves the venue out altogether (its code costs the base console's heap),
  and other hosts skip it with less than 256 KB of heap free.
- **Mesh casts on the 3DS:** 48 casts against the rock (28 triangles) take 20.1 ms
  through the BVH and 20.0 ms by brute force: about 0.42 ms a cast. The BVH pays off on
  bigger meshes; the rock is one leaf group wide for most casts.
- **The base N64's heap.** The self-test links every engine feature, and the new code
  took 65 KB off the base console's heap at first. What brought it back:
  - ramp overlaps by the slope's plane instead of the polytope;
  - the perf reports' model sort as an insertion sort (`perf::sort_models`, 6 KB of
    `sort_unstable` per caller);
  - `N64Renderer::trim_buffers` gives newlib's free top chunk back to sbrk
    (`runtime::heap_trim`, `malloc_trim`). newlib extends the heap by a request's whole
    size when its top chunk is too small, so a 68 KB free top chunk beside 57 KB of sbrk
    room made the micro scenes' 79 KB batch fail (GitHub #110);
  - the global allocator's `trino_memalign` (in the shim, so each allocation site stays
    one call) retries once after `malloc_trim`: CI's newer nightly left 1 KB less, and a
    45 KB block failed after the micro scenes without it;
  - `step_impl`, `Surface::top_at` and `normal` out of line again, as on main;
  - the N64 self-test leaves out the mesh, ramp and one-way casts and the venue's load
    (the same f32 code the controller's hash proves on the N64; PC, Azahar and the
    browsers run them).

  The base self-test passes with a peak of 2 038 288 of 2 195 792 bytes (main: 2 036 496
  of 2 213 392). libdragon's sbrk keeps a margin of its own (~32 KB) before the stack:
  `top=` counts space a block can't use.
- **The N64 table over 8 code layouts** (`TRINO_N64_TEXT_PAD` 0 … 8192, Expansion Pak,
  mean (min–max), emulated µs; ADR 0012 §3). `main` is 8bea708, the branch this PR:

  | Query | main | #115 |
  |---|---|---|
  | 64 rays over the 500-solid venue, scan | 116 117 (116 035–116 244) | 118 249 (118 119–118 410) |
  | the same, grid | 6 342 (6 248–6 546) | 6 388 (6 206–7 470) |
  | 16 controller steps over the venue, scan | 12 291 (12 156–12 597) | 11 304 (11 233–11 479) |
  | the same, grid | 2 939 (2 761–3 117) | 2 851 (2 738–3 010) |
  | castle64's hub frame (ray + step), scan | 170 (161–187) | 175 (169–191) |
  | the same, grid | 196 (179–207) | 220 (211–231) |
  | the venue's physics load, baked section | — | 3 329 (3 205–3 429) |
  | the same, re-gridded (v8 without the gather) | — | 6 922 (6 764–7 281) |
  | castle64's hub perf scene (`frame_us`) | 12 070 (11 873–12 584) | 12 419 (12 160–12 607) |

  The grid's 18× over the scan holds over every layout (#114 quoted one build). The
  hub's 170 vs 196 µs is within layout noise, as #114 suspected: castle64 keeps the
  scan. The branch's hub step runs with step height and snap on (§14), and the hub
  scene draws the landing's two blocks (+2 RSP draws, +24 triangles).
- **Not measured:** real hardware (no flashcart or 3DS here).

## Physics 2.2 (GitHub #181)

### 16. Context: what a ported level needs, and what was measured

Found by the Unity → Trino study of a shipped 2.5D platformer (GitHub #170). Two gaps:
a `Box` under a turned entity collides as its world bounding box (`Collider::world_aabb`),
and a shape that starts inside a solid gets no depth (and often no direction), so a
game-side body cannot leave a log, a gate or a platform that moved into it.

Measured before deciding:

- **The content.** Of the game's 1 209 scene box colliders, 54 sit under a rotation that
  is not a quarter turn. **52 are turned about Y only** (5 of them triggers, on a ring
  and round curves); 2 are tilted, each about one world axis by ~16.5° (two ramps).
  Colliders inside prefab instances and those made at run time are not in the count.
- **The queries are `f32` only.** `world.rs`, `cells.rs`, `convex.rs` and `mesh.rs` have
  no `Scalar` in them. `Fx` exists in the controller, its `Surface<S>` and `FxMesh`,
  nowhere else: no ray, cast, overlap or trigger test runs in fixed point today.
- **The entity's matrix already carries the turn.** A TSCN node stores its 3×4 world
  matrix and a local collider; scene RON has `transform.rot`. Only two places flatten
  it: `Collider::world_solid` / `world_trigger`, and the baked section's 28-byte solid
  record (a box and nothing else).
- **A turn about Y written alone gives exact zeros** in the matrix
  (`Mat34::from_rotation_scale_translation` skips sin/cos for a `+0.0` angle), and the
  core's `sin` gives ~1e-6 at a quarter turn (its error is up to 1.09e-3 elsewhere,
  measured over the whole circle: §17's table).
- **Who reads `Solid::aabb` as "the box":** the grid (`span`, `grid_shape`,
  `grid_cell_size`), `Probe::Bounds`, the controller (`From<&Solid> for Surface<f32>`),
  `CellWorld::cells_under`, `physics check`, the editor's gizmos, castle64.
- **Existing content:** the repository's scenes have five boxes turned off the axes
  (`scenes/showcase.scene.ron`: three crates, two rocks). The showcase moves on
  `move_aabb` over `&[Aabb]` and its optional controller on `level_solids`; neither
  path changes (§17). No test pins a TSCN's bytes; the pins are the five
  `PHYSICS_*` hashes of the self-test.
- **The base N64.** `Solid` is 28 bytes. The self-test already leaves the exact casts out
  on the N64 (§15): their code is heap there.

### 17. A box turned about Y (`Yaw`)

- **Decision: yaw only.** A solid or trigger box may be turned about the world's Y
  axis. `Solid` gains `yaw: Yaw` (16 bytes; `Solid` becomes 44):
  - `Yaw` holds the unit XZ direction of the box's local X axis (`ax`, `az`; its local Z
    axis is `(-az, ax)`) and the half extents along both (`half_x`, `half_z`);
  - `Yaw::NONE` (`az == 0`) is an axis-aligned box, tested as before, bit for bit;
  - the fields are private and canonical: `ax > 0`, `|az| <= ax` (the angle lies in
    (−45°, 45°], quarter turns folded by swapping the halves), so equal boxes have
    equal bits and `ax >= 0.707`.
- **`Solid::aabb` keeps its meaning: the bounds.** For a turned box it is the box's
  world bounding box, as today. Its Y range is the box's own. The box's centre is the
  bounds' centre. Everything that does not know about turns (the grid, the controller,
  `cells_under`, a game's own code) sees today's bounding box: a superset, never a
  wrong shape.
- **A turned solid is its turned box cut by its bounds.** Every exact test starts with
  the bounds test and never reports a contact outside them. The two differ only by
  rounding, and the cut is what makes "the grid registers a solid by its bounds"
  airtight (§21).
- **From an entity** (`box_turn(&Mat34, half) -> BoxTurn`, used by `world_solid` and
  `world_trigger` for `Shape::Box`, one-way boxes included):
  - `Aligned`: the turn's `|az| <= 1e-4` after folding. Today's path and bits.
  - `Yawed(Yaw)`: the Y column is vertical and the X and Z columns are horizontal and
    perpendicular (each within 1e-4 of the column's length). `ax, az` is the X column's
    direction, the halves are the collider's times the columns' lengths (so the box
    matches what the renderer draws with the same matrix). The bounds stay
    `world_aabb`'s.
  - `Tilted` (pitch or roll) and `Sheared` (a turn under a non-uniform parent scale):
    the bounding box, as before. `physics check` names them (§22).
- **From code:** `Solid::yawed(center, half, yaw_radians, layer)` for a game's moving
  solids (the same sense as `transform.rot.y`), and `Solid::with_yaw` (a ramp and
  `Yaw::NONE` leave the solid as it is). The core's `sin` and `cos` are polynomials
  (up to 1.09e-3 off, `sin(π)` is ~1e-6, not 0): hence the `1e-4` tolerance above, and
  tests against analytic numbers use 2e-3 (5e-3 for halves under a scale), while tests
  that compare two engine paths (grid against scan, BVH against brute force, baked
  against gathered) stay `==`.
- **What the approximations cost (measured).** The core's `sin` and `cos` are a
  polynomial, and `sqrt` is a bit-trick plus Newton steps. Over the whole circle (360 000
  angles) and `sqrt` over 1e-4..20:

  | | worst case |
  |---|---|
  | `\|sin − sin_exact\|`, `\|cos − cos_exact\|` | **1.09e-3** (not ~1e-4: `math3d.rs` and this ADR said so until a review measured it) |
  | `\|(sin, cos)\| − 1` | up to 1.0e-3 |
  | the angle a stored `(ax, az)` encodes, in the folded range ±45° | up to **0.063°**: 1.1 cm at the tip of a box 10 m long on each side of its centre |
  | `sqrt`, relative | 4.75e-6 (a "unit" normal is unit to ~5e-6) |

  `Yaw` folds and renormalises the direction it is given (`Yaw::new`), so a stored
  direction is unit up to the `sqrt`'s 5e-6 whatever the polynomial returned; what the
  polynomial costs is the *angle*, not the length. Two ways to build a turn differ in
  the halves: `Solid::yawed` (a game's own solids) renormalises, so a 2 m half stays
  2.000; `box_turn` (an entity's matrix) multiplies the halves by the matrix columns'
  length so the box matches what the renderer draws with the same matrix, and a matrix
  built by `Mat34::from_rotation_scale_translation` has columns up to 1.001 long at 45°
  (`sin² + cos² = 1.002` there): a 2 m half becomes 2.002 and the 0.5 m half 0.5005. The
  same box authored as a scene entity is up to 2 mm longer per 2 m half than the one a
  game builds with `Solid::yawed`; neither is "more right" than the 1.1 cm the angle can
  be off at 10 m. The turned *tests* are exact for the numbers they store (the same box
  in `overlaps_shape`, `penetration`, casts and rays); what is approximate is which box
  that is. Tests of the engine's answers against analytic numbers therefore use 2e-3
  (5e-3 for halves under a scale); tests that compare two engine paths use `==`.
- **Ramps, spheres and capsules as level solids** are untouched: a ramp turns to the
  nearest world direction (§4), round colliders are their box (the module's rule).
- **The controller** converts a `Solid` by its bounds, as before, on both scalars. Its
  course hashes cannot move. A body of the engine's controller meets a turned box as
  its bounding box; `physics check` says so per collider.

### 18. Queries against a turned box

All of them move the query into the box's frame (`d = p − centre`,
`local = (d.x·ax + d.z·az, p.y, −d.x·az + d.z·ax)`: four products per point, on
differences, so the magnitudes are the box's, not the level's), run the existing
axis-aligned test on the local box `(±half_x, aabb.min.y..aabb.max.y, ±half_z)`, and
turn the normal back. A turn about Y is an isometry that keeps Y: distances, `t` and a
Y-capsule's axis are unchanged.

| Query | Algorithm | Extra cost over the aligned box |
|---|---|---|
| Ray (`ray_solid`) | slab test on the bounds; on a hit, the slab test (`ray_box`) in the local frame; `t = max(local, bounds)`; face normal turned back (exact: `±(ax, az)`, `±(−az, ax)`, `±Y`) | none for a ray that misses the bounds; else 12 products and a second slab test |
| Sphere cast | `cast_one` in the local frame (§2's faces, edge cylinders and corners) | 12 products |
| Y-capsule cast | the same: the capsule is still a Y-capsule in the box's frame, so it is a sphere against the local box grown along Y | 12 products |
| Box cast | swept separating axes over five axes: X, Y, Z (the cast box's faces, the order of the aligned cast), `(ax, az)`, `(−az, ax)`. Two boxes that share the Y axis have no other: the edge cross products are these five. The radii along X, Y and Z are the cast box's plus the solid's bounds' halves, so the test agrees with the bounds cut. Entry is the latest over the axes, the normal that axis against the motion; ties keep the first axis in that order. A cast that starts overlapping (`overlaps_shape`) is `inside` | ~30 products, 5 quotients; cheaper than the round shapes |
| `overlaps_aabb` (and every `Probe::Aabb`) | the bounds test already separates on X, Y and Z; then the two turned axes | 12 products |
| `overlaps_shape` | box: as above; round: the closest-point test in the local frame | 4–12 products |
| Triggers | `TriggerTracker::track`, `CellWorld::track` call `Solid::overlaps_zone`: the box, whatever its kind (a ramp-kind solid used as a zone is its box, as before turned boxes), exact when the box is turned. `track_in` goes through the grid's `overlap_aabb`, which has always taken a ramp's wedge | as `overlaps_aabb` |

- **A cast that starts in exact contact (one rule, every path).** A cast hits where the
  swept shape's *open interior* meets the solid's: a shape that rests exactly on a face
  and moves along it or away from it has an exit time of 0 and never enters, so it is
  free; one that moves into the face is `t = 0` with that face's normal (and `inside`
  false: touching is not overlapping, §2). This holds for the aligned slab test
  (`sweep_open`, which the sphere's face slabs use as well), for the turned box's five
  axes (`cast_yawed`) and for the swept separating axes of ramps and mesh triangles
  (`Convex::box_cast`), for every shape. Before, the aligned test accepted a start on the
  boundary (a box sliding on an aligned box was blocked at `t = 0` with no normal), the
  turned one took an exit time of exactly 0 as a hit with the first axis's normal (a box
  leaving a turned box's top diagonally was blocked at `t = 0` by a side face it did not
  touch), and `Convex::box_cast` still did (a box resting on a ramp or a mesh floor could
  not jump: `t = 0`, normal −Y). Three smaller parts of the same rule:
  - **One parallel tolerance**, `PARALLEL = 1e-6` (`world.rs`), for the aligned slab test, the turned box's axes, the swept separating axes and the round shapes' face tests on ramps and meshes: a
    direction component below it is parallel to the axis, and the cast only asks whether
    the start is inside the slab. It was 1e-6 on the aligned path and 1e-9 on the other
    two, so for a component in `[1e-9, 1e-6)` a box at yaw 0 was free and the same box
    turned 0.01 rad was a hit. A cast whose component is just under 1e-6 can end up to
    1e-6 of its length inside (see "moving a body with casts" in the cookbook).
  - **A tangent graze is not a contact**, for edges and corners on every path. The aligned
    sphere test ignores a chord under 1e-4 r (`GRAZE`); the polytope test (ramps, meshes)
    ignores a pass whose distance from the edge or corner is `r` within the rounding of a
    vertex that may be metres away (`GRAZE_MESH`, about `1e-6 · (|m| + r)` metres of
    penetration), measured on the offset of the path from the edge, not on the big
    vertex-relative sums. A sphere resting on a flat mesh floor and sliding in any
    direction used to be caught on two of every three internal edges or vertices.
  - **`t` is never `-0.0`**: entering a face exactly at the start is `+0.0`
    (`t.to_bits()` is 0), on every path.

  `PHYSICS_CAST_HASH` and the other pinned hashes did not move: the self-test's casts do
  not start in contact. Tests: `physics_contact.rs`
  (`a_shape_resting_on_a_surface_slides_and_leaves_on_every_path`: a one-triangle floor,
  a two-triangle floor on its shared edge, a ramp's slope and its top edge; box, sphere
  and capsule; up, diagonally up, along; `moving_into_a_surface_from_contact_is_a_hit_at_zero`,
  `the_parallel_tolerance_is_one_value_on_every_path`,
  `a_shape_sliding_on_a_mesh_floor_does_not_catch_on_its_internal_edges`,
  `a_hit_at_zero_is_positive_zero`), `a_cast_from_exact_contact_slides_and_leaves_at_every_yaw`
  (yaw 0, 0.57° and 30°), `casts_from_contact_are_the_same_in_the_grid` and the
  turned-crate jump-off.

- **Y-capsules need no new algorithm** because of §17's yaw-only decision. Under a
  full orientation the capsule tilts in the box's frame: the sum of a box and a tilted
  segment has up to 14 faces (past `convex.rs`'s 6), or the cast becomes GJK with
  conservative advancement, whose iteration count and tolerance become part of the
  determinism contract. Neither fits the base N64, where §10's casts already do not.
- **`inside`** behaves as for an aligned box (§2), its hint turned back. `ShapeHit`
  does not change its layout, so `PHYSICS_CAST_HASH` keeps its bits. A box that starts
  inside a solid used to come back with a zero normal (round shapes already had one); it
  is now the nearest face's normal, the direction `Solid::penetration` takes, on every
  path (an aligned or turned box: the separating-axis minimum of `penetration`; a ramp or
  a mesh triangle: `Convex::push_box`). It costs one more pass over the same axes, only
  for a cast that starts inside. A cast that starts a hair inside (1e-6) is still
  blocked in every direction, at `t = 0`: the semantics of `inside` did not change, a
  mover must not start a cast from there. **The skin, and why `inside` is not widened.**
  A start within ~1e-5 of a face could be called contact, but then a body that really is
  1e-6 inside could slide along the face it should leave, and `inside` would stop
  meaning "overlapping" (§2, `overlaps_shape`). Landing exactly on a cast's `t` ends a
  rounding error inside in about three of ten landings (20 000 random landings on a floor,
  a turned crate, a ramp and a mesh floor: `a_body_that_lands_a_skin_short_is_never_stuck`
  counts them), so the cookbook's "move a body with casts" says to stop a skin (1 mm)
  short of `t` and to resolve `inside` with `penetration` first, and its snippet's loop is
  the test's: none of those landings is blocked afterwards, along the surface or up.
  The core's `sqrt` is approximate (up to 5e-6), so the contact of a mesh or a ramp
  (normalised axes) is exact only to a few millionths of its size, which is one more
  reason for the skin.
- **One-way boxes** turn too: `one_way_takes` reads the top only.
- **Fixed point: nothing new, and why.** No query exists in `Fx` (§16), and the
  controller keeps the bounds, so both scalars agree by construction. What a Q16.16
  version would cost is recorded for the follow-up (§24): `ax`, `az` round to 2⁻¹⁶
  (an angle error under 2.2e-5 rad, 1 mm at 45 m); a local coordinate is two products
  of a difference with a value ≤ 1, so it never overflows and loses at most 2 ulp
  (3e-5); the sphere tests square differences, which keeps §5's range (~150 units);
  the guard is the same as here, the bounds test first.

### 19. Penetration: how deep and which way out

- **A separate query.** `ShapeHit` keeps its layout and its bits. `inside` still means
  "overlapping at the start"; its normal is a hint (§2). The way out is:

  ```rust
  pub struct Penetration {
      /// Which solid (statics, then dynamics) or, from a mesh, which triangle.
      pub index: usize,
      /// Unit, out of the solid: the shape moved by `normal * depth` touches it.
      pub normal: Vec3,
      pub depth: f32,
  }
  impl Solid { pub fn penetration(&self, shape: CastShape, c: Vec3) -> Option<(Vec3, f32)>; }
  pub fn penetration_solids(shape: CastShape, c: Vec3, mask: u16, solids: &[Solid],
      out: &mut [Penetration]) -> usize;                    // the reference scan
  // StaticWorld, World and CellWorld:
  pub fn penetration(&self, shape: CastShape, c: Vec3, mask: u16,
      out: &mut [Penetration]) -> usize;
  pub fn deepest(found: &[Penetration]) -> Option<Penetration>;
  impl MeshInstance<'_> { pub fn penetration(&self, shape: CastShape, c: Vec3) -> Option<Penetration>; }
  pub fn penetration_mesh_scan(shape: CastShape, c: Vec3, mesh: &MeshInstance) -> Option<Penetration>;
  ```

  "Touches" is exact in the arithmetic, not in `f32`: the normal comes from the core's
  `sqrt` (a unit vector within 1e-5) and a shape moved by exactly `depth` can still
  overlap by a rounding (~1e-6). A game moves by `depth` plus its contact skin (`SKIN`),
  as the controller does. The tests move by `depth + 2e-6` and require the body to
  overlap at `depth − 1e-4` and along every sampled direction at that distance: over
  4 000 random solids (aligned, turned and ramps, three round and box shapes) the extra
  move that frees the body was at most 1.8e-7 and at least −1.3e-5, so the window is a
  few ulp of 5 above and 7× the sqrt's error below. (An earlier version allowed 2e-3 for
  a turned box on the ground that its `sin` and `cos` are the core's; that was wrong:
  `penetration` and `overlaps_shape` read the same stored `Yaw`, the polynomial changes
  *which* box it is and not how the two agree.)
  The world queries follow `overlap_shape`: ascending by index, the lowest kept in a
  short buffer, the count returned, grid equal to scan. `Some` exactly when
  `overlaps_shape` is true (the query calls it first), except one-way boxes.
- **Sphere and Y-capsule against a box** (aligned, or turned: in the local frame). With
  `g` the box grown along Y by the capsule's half segment (the capsule is a sphere
  against `g`, exactly: the Minkowski sum) and `q` the point of `g` closest to the
  centre `p`:
  - `|p − q|² > 1e-12`: the centre is outside. `normal = (p − q)/|p − q|`,
    `depth = r − |p − q|`.
  - otherwise the centre is inside: the nearest face, `depth = distance to it + r`.
- **Box against a box.** Each separating axis `n` gives two candidates, `+n` with
  `depth = R − d·n` and `−n` with `R + d·n` (`R` the sum of both boxes' radii along `n`,
  `d` the centres' difference). The smallest wins. Aligned: three axes (the six faces).
  Turned: §18's five. Aligned or turned, the radii along X, Y and Z are the shape's plus
  the solid's bounds' halves (as the cast, §18), and `d` is taken from the bounds'
  centre: one formulation for both, equal to the aligned faces for an aligned solid.
  The penetration depth of two convex shapes is reached on a face
  of their Minkowski difference, and those faces' normals are exactly these axes, so it
  is the minimum translation.
- **Ties, and a centre exactly inside:** candidates are compared with `<` in a fixed
  order, so the first of equal depths wins: `+Y, −Y, −X, +X, −Z, +Z`, then the turned
  axes `−u, +u, −w, +w`. A sphere at a cube's exact centre is pushed up.
- **Ramps** (their wedge, extruded for a capsule, §10's `Convex`): round shapes by
  `Convex::closest` when the centre is outside, by the nearest face plane (`+ r`) when
  inside, the first face in the polytope's list on ties; a box by the smallest overlap
  over `Convex::axes` (the same axes as §10's box cast).
- **One-way boxes report none.** A body passing up through one overlaps it on purpose.
- **Meshes: one contact per mesh, a front face's, else the nearest way out.** A triangle
  is a *front* contact when the centre is in front of its plane (`s >= 0`) and a *behind*
  contact otherwise; and a *face* contact when the centre's projection on the plane lands
  on the triangle (grown by 0.1 mm, so two coplanar triangles that share an edge both
  own the points on it) and an *edge* contact when it lands off it (the nearest feature
  is the triangle's edge or corner). The mesh's contact is the first class that has
  one, in this order: **deepest front face** (the lowest triangle on ties; the BVH equals
  the brute force); **shallowest behind face** (the nearest way out of a closed mesh the
  centre is inside of); deepest front edge; shallowest behind edge. Taking the deepest
  triangle regardless picked the far face of a thin closed mesh: a sphere of r 0.5
  centred 0.3 above the top of a closed slab 0.05 thick has the top face 0.20 deep (up)
  and the bottom face 0.85 deep (down), and was pushed down through the slab. The first
  rule (front before behind) fixed that; it still let an *edge* contact win, which in a
  concave closed mesh is a re-entrant corner: with the centre inside the floor plank of
  a closed L of two 0.1 m planks, in front of the plane of the wall plank's inner face
  but off that face, the inner face's edge pushed the body (0.98, −0.2) by 0.245, deeper
  into the floor plank, and the next round left through the far side. A face contact now
  always beats an edge one, so the body leaves the plank by the face it is nearest to.
  Now:
  - a closed mesh, centre outside it: the face it came from is in front, the far faces
    are behind it, so the near face wins at any thickness (a 1 cm plank, from above or
    from below);
  - a one-sided floor and a centre that sank under it: no front contact, the behind one
    pushes it back up (the old behaviour, kept);
  - the centre *inside* a closed mesh, convex or not: no front face contact, and the
    shallowest behind face is the nearest face, the shortest way out;
  - a concave corner of one mesh (floor and wall) with the centre in the open: both are
    front face contacts, the deepest wins and the loop's next round takes the other
    (ties: the lowest triangle);
  - the centre crossing a face plane of a convex closed mesh: the push is continuous
    (0.501, 0.500, 0.499 either side of the plane, all along the face's normal): the front
    and the behind formulas agree on the plane;
  - across meshes (`penetration_meshes`): a front contact beats a behind one, then the
    deepest front or the shallowest behind, the lowest mesh on ties.

  Per triangle, with `n` its winding normal,
  `s` the centre's signed distance from its plane and `e = seg·|n.y|`:
  - the centre in front of its closest point `q` on the triangle (extruded by the
    capsule's half segment): `normal = (c − q)/|c − q|`, `depth = r − |c − q|`;
  - the centre on, inside or behind: `normal = n`, `depth = r + e − s`. A triangle
    pushes toward its front, so a body that sank past a floor comes back up. (Casts
    stay two-sided, §10.) The two cases meet continuously over the face;
  - a box: the smallest overlap over the triangle's axes; when that points behind the
    triangle, `n` with `depth = h·|n| − s`.
- **Several contacts** (two solids, a floor and a wall of a mesh) are not merged into
  one vector by the query: the minimum translation out of a union is not a convex
  problem, and a sum of normals double-counts coplanar triangles. The order is fixed
  (`deepest`: the deepest, then the lowest index), so every target takes the same path.
  *Resolving* them is `push_out(found, skin)`: the shortest move that clears every
  contact the body has, each taken as a flat half-space `move · normal >= depth + skin`,
  found in closed form from the candidates that touch one, two or three boundaries (the
  least-norm feasible one). The rejected design is "deepest, move, ask again" alone: a
  body sunk into an acute corner (a groove between two faces `θ` apart) alternates
  between the two faces and closes in by `cos θ` a round, so a 60° groove 2 cm deep, a
  45° one sunk by one 60 Hz frame of gravity (2.7 mm) or a 1:2 ramp running down into a
  wall (63.4°, 5 cm) were still inside after four rounds and the loop reported
  `pinched` for a body with a free way out up the groove (a 30° groove 10 cm deep needs
  29 rounds). `push_out` leaves such a body out of both faces in one round and, when the
  contacts face each other (two walls closer than the body is wide, a floor under a
  ceiling), finds no feasible move and returns the deepest contact's own push, so the
  loop still alternates and `pinched` is still true: the old `pinched` rule (still
  overlapping after four rounds) is kept, and only means what it says. The loop asks
  with `shape.grown(skin)` so a face the body merely rests against (a wall at the foot
  of a slope) is one of the contacts: without it the wall appears only after the first
  push moved the body into it and the loop crawls again. Tests: `push_out_is_the_shortest_move_that_clears_every_contact`,
  `a_body_sunk_into_an_acute_groove_gets_out` (90°, 60°, 45°, 30°; sphere, capsule,
  box; sunk 2.7 mm to 10 cm), `a_body_sunk_into_a_ramp_and_a_wall_gets_out`,
  `a_body_between_opposing_faces_is_still_pinched`. `docs/COOKBOOK.md` has the loop.

### 20. Formats

- **Scene RON, prefabs, the node record, the codegen:** unchanged. The turn is the
  entity's `transform.rot`, and a node already stores its matrix.
- **TSCN v10.** Only the physics section changes (§13):
  - its header's reserved `u16` becomes the count of turned boxes;
  - after the `u16` table come that many 20-byte records, ascending:
    `u32 index` (a solid, or `solids + k` for trigger `k`), `f32 ax, az, half_x, half_z`;
  - the 28-byte solid record still holds the bounds, so the grids are stored as before.
- **Boxes are stored as boxes, never split.** A turned box in a grid is one reference
  per cell its bounds meet (at 45° a long box takes up to twice the cells of its real
  footprint; a query rejects it on the bounds or the two turned axes).
- **The migration (ADR 0005 §3).** A v9 blob parses as a v10 one with no turned boxes
  (its reserved field is 0): its boxes keep the bounds they were baked with until the
  scene is rebaked. A v8 blob gathers its nodes at load and gets the turns. Older ones
  are refused.
- **A scene without a turned box bakes the same bytes as v9.** A test pins the interior
  scene's section (its FNV from before the change). Since ADR 0053 (scene props) the
  writer also leaves the version word at v9 for such a scene (it picks the lowest version
  that holds the scene: v9, v10 for turned boxes, v11 for props), so the blob is v9's
  byte for byte; a reader reads a v9 blob as a v10 one with no turned boxes.
- **Validation at parse**, each with its own `SectionError`: the table fits and indices
  ascend and are in range, the four floats are finite (`BadYaw`); the direction is a unit
  vector, `|ax² + az² − 1| <= 1e-4` (`YawNotUnit`: the core's `sqrt` leaves a baked
  direction unit to ~1e-5, a larger error would scale the box's halves and bounds);
  canonical, `ax > 0` and `−ax < az <= ax` (`YawNotCanonical`: equal boxes have equal
  bits, and the queries assume `ax >= 0.707`); the halves are not negative
  (`YawNegativeHalf`); and the record's solid is not a ramp (`YawOnRamp`: a ramp's slope
  goes to a world direction, §4; the writer refuses a turned ramp with the same error).
  The bake refuses more than 65 535 turned boxes (`SectionError::Buffer`), the header's
  `u16`. A damaged record cannot index anything: the tests are arithmetic. The existing
  fuzz target (`physics_section`) covers it and calls the new queries; the seeds
  `turned_v10_not_unit`, `_not_canonical`, `_negative_half` and `_on_ramp` are the
  damaged copies, and `scene_nodes.rs` pins that each is refused.

### 21. Determinism and the contracts

- **Grid equals scan.** A solid is in the cells of its bounds; the walk and the
  candidate visit are unchanged. Because a turned solid is cut by its bounds (§17), a
  ray's hit lies in a cell that lists it, and a cast is refused when the swept bounds
  do not touch the solid's bounds, in the scan and in the grid alike.
  `physics_world.rs` and `physics_casts.rs` extend their 500-solid venues with turned
  boxes (a third of the solids, one-way ones included) for rays, overlaps, shape
  overlaps, casts and penetrations, short buffers included; `physics_cells.rs` does
  the same over random cell masks.
- **Cross-target bits.** The new code uses `+ − × ÷`, comparisons and the core's `sqrt`,
  `sin` and `cos`; no `f32::sqrt`, no `mul_add` (the standing rule).
- **Pinned hashes.** The five existing ones must not move (`PHYSICS_HASH`,
  `PHYSICS_FX_HASH`, `PHYSICS_CAST_HASH`, `PHYSICS_FX_MESH_HASH`,
  `PHYSICS_CELLS_HASH`). Two are added in `castle64::selftest`:
  - `PHYSICS_YAW_HASH`, in the `physics` step on every target, the N64 included: rays,
    box overlaps and trigger events over the venue with its solids turned;
  - `PHYSICS_YAW_CAST_HASH`, in the `physics casts` step: sphere, capsule and box casts
    and penetrations against turned boxes, a ramp and the rock. It runs where §15's
    casts run (PC, the Web, Azahar). On the N64 it is left out for the same reason
    unless the base console's heap gate still passes with it.
  Both are pinned from the PC's run (`0x3c33356c`, `0xb0da1865`). They are claimed for
  other targets only where an emulator has printed them (§23). `PHYSICS_YAW_CAST_HASH`
  was first pinned as `0x55304d43`, before the mesh penetration rule of §19 (a front
  contact before a deeper one behind): the rock's penetrations are in that hash and the
  rule changes which triangle a body that is deep in the rock meets, so it moved to
  `0x09a01739` (the 31 turned-box hits did not change). The face-before-edge refinement
  of the same rule (the concave closed mesh, §19) moved it once more, to `0x7e971d56`:
  of the 11 rock contacts only probes 20 and 41, both boxes, changed (they now take
  triangle 9 and 24 instead of 7 and 26, face contacts of the same slope: the normal's
  `y` is the same 0.9625), and the turned-box casts did not. The nearest-face normal of a
  box that starts inside (§18) moved it to `0xb0da1865`: of the 48 turned casts, two are
  boxes that start inside a turned box (casts 8 and 20: normals `(0, 1, 0)` and
  `(-0.39, 0, 0.92)` instead of zero, and with them the probe each one places 5 cm along
  its `-normal` and the penetrations there); the three other `inside` hits are a sphere
  and a capsule, which already had one. It is new in this change and
  was never on `main`; the five older hashes did not move with any of these rules.
- **On the N64 `PHYSICS_YAW_CAST_HASH` (and `PHYSICS_CAST_HASH`) are assigned, not
  computed:** the `physics casts` step leaves the casts out there (their code is heap on
  the base console, §15), so `p.yaw_cast_hash = PHYSICS_YAW_CAST_HASH` and the
  comparison with the constant proves nothing about the casts on that target. The
  self-test's log says so (`TRINO_STEP:physics casts: ... hash and yaw below are the
  pinned values, not computed here`). `PHYSICS_YAW_HASH` is computed on every target.
- **`f32` against `Fx`:** nothing new to compare (§18).

### 22. Tools and the editor

- **`physics check`** lists, per collider, the path it takes: `box`, `yawed` (with its
  angle as authored; a box repeats every 90°, so the engine stores the turn folded to
  ±45° and a box turned 60° is stored as −30°: the check shows `60.0° (stored as
  −30.0°: ...)` when folding changed it, and `--json` carries `yaw_deg` and
  `yaw_stored_deg`; the authored angle is read from the world matrix, built with the
  core's `sin` and `cos`, so it is good to ~0.07°), `one-way`, `wedge`, `mesh`, `trigger`, or `bounds` with the reason (`tilted`,
  `sheared`, `round`, `ramp turned off the axes`), and counts them (`paths` in
  `--json`). `bounds: tilted` and `sheared` are warnings that name the fix (a `Ramp`,
  or a `Mesh` prism). A `yawed` solid carries the note that the engine's controller
  meets its bounds (a turned trigger does not carry it; a `bounds: round` collider is
  not a warning). The source of the label is `Collider::path` in the core
  (`ColliderPath`, `BoundsReason`), so the CLI and the editor cannot disagree with
  `world_solid`. The "overlapping static solids" check tests two solids by their
  turned footprints (a separating-axis test, reporting the depth in metres) when either
  is turned: the bounds' volume called a ring of turned boxes overlapping at every
  joint.
- **`physics query`**: `--ray`, `--cast` and `--overlap` answer with turned boxes (a
  turned solid is `"kind": "yawed"`, a turned trigger answers by its footprint);
  `--penetration <shape> x,y,z` lists the contacts (solids by grid order, then
  each mesh's contact, §19) and the deepest.
- **The editor** draws a turned collider as its turned box and a `bounds` one as its
  bounding box in the warning colour (it drew world boxes). The Inspector shows the
  path under Collider, with the same authored angle and its stored one when they differ.

### 23. Measurements (the implementing PR fills the table; these are the budgets)

- **The scene.** §8's 500-solid venue with every solid but the floor turned by
  `(i % 11 + 1) × 7.5°` in place (the same array: the N64's stack), re-gridded.
- **Where it prints.** The `physics` step, after `TRINO_PHYSICS_COST:`:
  `TRINO_PHYSICS_YAW_COST: solids= rays= rays_scan_us= rays_grid_us= overlaps_us=`.
- **Budgets on the N64** (ares, mean over the 8 code layouts of §15):
  - the turned venue's scanned rays within 1.5× the aligned venue's, its gridded rays
    within 2× (the step fails past 2× and 3×: beyond layout noise);
  - §15's rows within their min–max band plus 5 % (`Solid` grew from 28 to 44 bytes);
  - the base console's heap gate (`check_heap`, 128 KB) passes.
- **Also reported:** `size_of::<Solid>()`, the self-test ELF's `.text` against main's,
  the cast and penetration times on Azahar.

- **The N64 stack.** `Solid` is 44 bytes (28 before), so the step's `[Solid; 500]` is 22 000 B
  (14 000 B before). The first version kept that array on the same frame as the hub's game, its
  buffers and the mesh, and the CI's ares run measured **65 280 B** at the peak of the whole
  self-test (`check_stack` fails above 60 KB = 61 440 B; main measures 55 808 B on 4 MB and
  56 288 B on 8 MB). The step is now three out-of-line functions, one stack frame at a time:
  `physics_venue` (the array, the grid's `starts` and `refs`, the turned venue in place),
  `physics_hub` (castle64's own frame) and `physics` (the course hashes, triggers and the
  mesh). Frames of the PC build (`-Zemit-stack-sizes`, a proxy, not the console's numbers):
  `physics` 38 808 B before the split; after it `physics_venue` 27 576 B + `physics_yaw`
  648 B, `physics_hub` 11 112 B and `physics` 776 B, the first two never live together. That
  is 10.4 KB less than the first version and about 0.8 KB under main's frame, so the console
  peak should be near main's 55.8 KB. Only the N64 job can confirm it (no N64 toolchain on
  the machine that wrote this). The side-table option (keep `Solid` at 28 bytes and store the
  turn apart) was rejected: `Solid` is a public `Copy` value with a public `yaw`, read by every
  query, the grid, the controller and the scene format, so a table would travel through every
  signature that takes `&[Solid]`. Boxing the array is not a fix either (it is built on the
  stack first, and the base console has under 7 KB of heap headroom, issue #210).

**The table.** Times are microseconds for 64 rays (scanned, gridded) and 64 box overlaps
over the 500-solid venue; `Solid` is 44 bytes (28 before). The PC column is one run on
the authoring machine (a Linux desktop, the optimized dev profile of `cargo test -p
xtask --test engine_checks physics_steps`), so it is a sanity check of the ratios, not a
benchmark.

| | aligned venue (PC) | turned venue (PC) | N64 base | N64 + Pak | New 3DS | Old 3DS |
|---|---|---|---|---|---|---|
| 64 rays, scanned | 389 | 291 | not measured (no console toolchain on the authoring machine) | not measured | not measured | not measured |
| 64 rays, gridded | 26 | 26 | not measured | not measured | not measured | not measured |
| 64 box overlaps, gridded | (not timed) | 22 | not measured | not measured | not measured | not measured |
| rays hitting a turned solid | | 27 of 64 | not measured | not measured | not measured | not measured |
| `size_of::<Solid>()` | 28 | 44 | 44 by the same layout; not measured on the target | | | |
| `.text` against main, the heap gate (`check_heap`), §15's rows, cast and penetration times on Azahar | | | not measured | not measured | not measured | not measured |

The N64 gate of this section (the self-test fails at 2x scanned and 3x gridded rays
against the aligned venue) is compiled for `target_os = "none"` and has not run: no
`trino-n64` image, no devkitPro and no emulator image were present, and none was
installed. The 8-layout sweep (`TRINO_N64_TEXT_PAD`) did not run either. Before the
console hashes are claimed, run `cargo xtask test n64` with both `--expansion-pak`
values, `cargo xtask test 3ds --new3ds both`, and fill the cells.

### 24. Not in this change

- **Fully oriented boxes (pitch and roll).** 2 of the 54 measured boxes, both ramps: a
  `Ramp`, or a `Mesh` prism from the importer (GitHub #173). The capsule's cost is in
  §18. Follow-up when a game shows the need.
- **The controller against turned boxes, on both scalars.** `move_body` resolves one
  axis at a time against axis-aligned faces; `MeshQuery` has no ceiling, so a turned
  beam cannot ride that route. It needs its own surface kind, option-gated, with new
  course hashes. Follow-up; it is also where `Fx` would first meet a turned box.
- **Queries in fixed point** (rays, casts, overlaps, triggers, penetrations in `Fx`):
  none exists for any shape. Follow-up with #67's needs.
- **Turned ramps and turned capsules.** Ramps keep §4's nearest direction; `CastShape`
  and `Shape::Capsule` stay Y-aligned.
- **Bodies that rotate at run time.** A game may rebuild `Solid::yawed` each frame for
  a dynamic solid; nothing sweeps the rotation, and a static grid is not re-gridded.
- **A capsule controller.** §11 stands. A game's capsule body is built on `shape_cast`
  and `penetration`.
- **`TriggerTracker::track` for round bodies.** `overlap_shape` and `touch` do it.
- **A one-way box that pushes a body out**, and a merged multi-contact resolver in the
  core (§19).

Not chosen:

- **A quaternion or 3×3 per solid:** 28–36 more bytes on every solid, the tilted
  capsule's cost, and 2 boxes of 54 to show for it.
- **A side table of turns beside the solids:** `Solid` would stay 28 bytes, and every
  API that takes `&[Solid]` (the reference scans, dynamics, triggers, `SolidSource`)
  would need a second slice.
- **The local box in `aabb` with the bounds computed on demand** (36 bytes): code that
  reads `aabb` without knowing about turns would see an unturned box, a wrong shape
  instead of a superset.
- **Recovering the halves from the bounds and the angle:** singular at 45°.
- **Turned boxes as 12-triangle meshes at import:** the BVH, ~100 µs a triangle in a
  cast on the consoles (§10), no trigger volumes, no dynamic solids.
- **`ShapeHit` with a depth:** it moves `PHYSICS_CAST_HASH`, and a cast keeps the
  lowest index among the solids it starts inside, not the deepest.
- **Splitting a turned box into aligned boxes in the grid:** not exact.

### Consequences (Physics 2.2)

- A level's turned boxes and trigger volumes collide where they are drawn, on every
  target, for the price of the bounds test plus a dozen products.
- `Solid` is 44 bytes: 8 KB more for a 500-solid level, 16 bytes more per solid in a
  game's state.
- The engine's controller and its queries disagree on a turned box (bounds against
  the real faces) until the controller follow-up. `physics check` reports it.
- TSCN is v10 (v11 with scene props, ADR 0053); v9 and v8 blobs load, and a scene with
  no turned box is still written as v9.
