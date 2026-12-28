# Gameplay state and entities

How a Trino game holds the things it simulates (the player, enemies, coins, 22 football
players, a crowd), which engine types help, and why the engine has no dynamic ECS.
The decision and its measurements are in
[ADR 0049](adr/0049-entity-and-gameplay-state-model.md). The step-by-step workflow for
agents is the [`gameplay-state`](../.agents/skills/gameplay-state/SKILL.md) skill.

**In one paragraph:** a Trino game's state is **plain data the game owns**. It lives in
one struct that the host keeps for the whole run. It holds fixed-size arrays, never a
heap, and it is updated by ordinary functions over those arrays. The engine supplies the
pieces that fit that shape:

- a generational entity store for scene objects (`EntityStore<N>`);
- services that take the game's slices (`physics::World`, `CharacterController`,
  `ParticleSystem<N>`, animation `GraphInstance`s, `draw_model_instances`);
- arenas;
- a snapshot and hash contract for replays and rollback.

The same struct runs unchanged on the N64, the 3DS, the PC and the Web, hot-reloads on
the PC, and replays bit for bit on all four.

![Three ways to hold gameplay state: EntityStore slots, a lean game struct, columns](media/diagrams/entity-layouts.svg)

*The three shapes a game's state takes in Trino. Left: `EntityStore<N>` holds whole
`Entity` slots, each with a matrix, the draw parameters and a collider. Middle: a lean
struct per actor, the shape castle64's `EnemyState` and Solid Eleven's `Player` use.
Right: one array per field. The totals are the N64's, measured by the `entity layout`
step (see [Measurements](#measurements)); inside a slot only the matrix's 48 bytes are
drawn to scale.*

## The contract every game state follows

The `Game` trait (`crates/core/src/game.rs`) is the only thing the hosts call. Its rules
are what shape the state:

| Rule | Where it comes from | What it means for your state |
|---|---|---|
| `update` is deterministic: same inputs and same state give the same result | replays, rollback netplay, the self-test bots | no clock, no RNG outside the state, no iteration over anything whose order can change; integer or the core's own math |
| `render` must not mutate gameplay state | rollback re-simulates `update` only | derived data (the frame's solids, the camera) is rebuilt in `render` or cached outside the hashed fields |
| `state_hash` hashes what `update` reads and changes | `TREC` recordings, desync detection | field by field with `StateHasher`, the same on big-endian N64 and little-endian everything else |
| `save_state`/`load_state` snapshot the whole simulation | rollback (up to 8 frames re-simulated), the crash tail, `TRINO_RECORD_FROM` | plain data: a byte copy (`snapshot::save_raw`) is a complete snapshot |
| hot reload swaps code under live state | `cargo xtask watch pc` | no statics in the game dylib, no `TypeId` across the boundary, the state's layout must not change between reloads |
| consoles have no spare heap | N64: 4 MB (8 MB with the Expansion Pak), code included | fixed capacities, no `Vec` growth during play, big structs built in place |

Everything below is a way of meeting those rules.

## What to use when

| You have… | Use | Example in the repo |
|---|---|---|
| A handful of actors of a few kinds, with game logic per kind | **A fixed game struct** with an array per kind (`[EnemyState; 4]`) | castle64 (`examples/castle64/src/lib.rs`) |
| A simulation with a fixed cast (22 players, a ball) | **A fixed game struct** with `[Player; 22]`, often in fixed point | Solid Eleven (`examples/solid-eleven/src/sim/engine.rs`) |
| Objects placed in a scene (an editor level), spawned, despawned, found by name or tag, drawn with their model, LOD, collider and sound | **`EntityStore<N>`** + the game's own per-kind arrays indexed by `Entity::user` or by slot | the showcase (`examples/showcase/src/lib.rs`) |
| Hundreds of identical things updated by one loop (particles, a crowd, debris) | **An engine service** if one exists (`ParticleSystem<N>`, `GraphInstance<3, 0, 0>` + shared `GraphTables`, `draw_model_instances`), otherwise **columns** (one array per field) | the `graph crowd` self-test step (`examples/castle64/src/graph_crowd.rs`) |
| Scratch data for one frame or one level | `trino_core::mem::{FrameArena, Arena, LevelArena}` | the graph crowd's decoded tables |

A real game mixes them. The showcase keeps its scene objects in an `EntityStore<128>` and
its player, robot and crate logic in plain fields beside it.

## 1. A fixed game struct

This is what castle64 and Solid Eleven do, and what the templates start you with. The
game is one struct; each kind of actor is a fixed array of a small `Copy` struct with
only the fields its logic needs.

<!-- snippet: examples/castle64/src/lib.rs#enemy-state -->
```rust
#[derive(Clone, Copy, Default)]
struct EnemyState {
    t: f32,
    pos: Vec3,
    yaw: f32,
    alive: bool,
}
```

An "entity" is an index into that array, and a "system" is a function or a loop over it.
The state hash walks the same arrays field by field:

<!-- snippet: examples/castle64/src/lib.rs#state-hash-enemies -->
```rust
for e in &self.enemies {
    h.f32(e.t).vec3(e.pos).f32(e.yaw).bool(e.alive);
}
```

Strengths:

- **Smallest code.** No generic machinery, so nothing extra in the N64's heap, where code
  lives.
- **Smallest data.** Only the fields the logic reads, with no padding for unused
  components.
- **Snapshots are one copy.** The whole struct is plain data, so `save_state` is
  `snapshot::save_raw(self, out)`:

  <!-- snippet: examples/castle64/src/lib.rs#save-state -->
  ```rust
  fn save_state(&self, out: &mut [u8]) -> Option<usize> {
      // SAFETY: plain data (no_std, no alloc): values, arrays, `'static`
      // borrows of baked blobs.
      unsafe { trino_core::snapshot::save_raw(self, out) }
  }
  ```

- **Hot reload works as long as the struct's layout doesn't change** (adding a field
  needs a restart, editing a function doesn't).

Limits: spawning and despawning are the game's (an `alive` flag, a count), and a scene
authored in the editor has to be mapped to these arrays by hand. Use the store for that.

## 2. `EntityStore<N>`: scene objects at run time

`trino_core::EntityStore<N>` (`crates/core/src/entity.rs`) is a fixed-capacity store of
`Entity` slots with **generational handles** (`EntityId`: a despawned slot reused by a
new entity does not answer to the old handle). An `Entity` is the run-time copy of an
exported `SceneNode`: name, tags, world matrix, model and `ModelParams`, looping clip,
collider, LOD chain, positional sound, interior cell, glow, visibility, and a
game-defined `user: u32`.

The showcase fills its store from the exported scene when a level starts. The first
node with a `character` component becomes the hero's controller, and the hero is found
by its tag:

<!-- snippet: examples/showcase/src/lib.rs#spawn-scene -->
```rust
world.clear();
// The first `character` body (issue #66) is the hero's controller.
let mut body = None;
for n in nodes {
    if body.is_none()
        && let Some(c) = n.character
    {
        body = Some((c, n.position()));
    }
    if world.spawn(trino_core::Entity::from_node(&n)).is_none() {
        break;
    }
}
let body_at = body.map(|(_, at)| at);
*controller = body.map(|(c, at)| {
    let cfg = c.config(GRAVITY, MAX_FALL);
    CharacterController::new(cfg, V3::new(at.x, at.y + cfg.half.y, at.z))
});
*last_step = None;
*meshes = [None; MAX_MESHES];
*hero = world.with_tag("player").next();
```

What it gives you:

- `spawn`, `spawn_nodes(level::NODES)`, `despawn`, `get`/`get_mut`;
- queries: `find(name)`, `with_tag(tag)`, `iter`/`iter_mut`, `solids` and `level_solids`
  (colliders gathered for the physics), `triggers_overlapping`, `sound_sources`;
- `draw` and `draw_in`, which draw every visible entity with its LOD, animation and
  glow, through cells and portals when the scene has them.

Queries are **O(N) on purpose**: an N64 level has tens to a few hundred live things, and
a linear scan over a fixed array has no index to keep up to date, no allocation and a
predictable cost on every target.

**Game logic keys on `user` or on tags, not on new fields.** `Entity` is the engine's
type: a game doesn't add components to it. It keeps its own per-kind arrays (a patrol's
waypoint index, a door's state) and stores an index or a kind in `user`. This is what
lets the store, the scene format and the editor stay shared by every game.

**Memory.** Each slot is the whole `Entity`: 312 bytes on the N64 and wasm32, 344 on
x86-64 (measured, see [Measurements](#measurements)). Submeshes (issue #177, ADR 0059) added
one byte to `ModelParams`, which a word of padding rounds up: 352 on x86-64 now; the consoles'
slot grows by one word (the `entity layout` step reports their numbers). It is paid `N` times, whether the
slot is live or not. An `EntityStore<128>` is about 40 KB of N64 RAM. Size `N` to the level.
On the N64 a big store must not be built on the 64 KB stack: `EntityStore::write_new`
writes it into its final place one slot at a time, as the showcase does for its
`EntityStore<128>`.

## 3. Columns (structure of arrays)

When one loop touches one or two fields of many things, an array per field (`pos:
[Vec3; N]`, `vel: [Vec3; N]`, `alive: [bool; N]`) reads only those fields' bytes. That
is the layout an ECS's archetype tables use. In Trino you write it by hand when a
measurement says it matters. Keep the arrays in the game struct so snapshots stay one
copy, and hash them column by column.

The engine's crowd paths are already built this way, without calling themselves an
ECS:

- `ParticleSystem<N>` is a fixed pool updated in one loop;
- an animation crowd is `GraphInstance<3, 0, 0>` per member (220 bytes on the N64) over
  one shared, decoded `GraphTables`;
- `draw_model_instances(model, &[Instance], &params)` takes one slice of matrices, tints
  and palette indices and draws them as one call (one GPU instanced draw on the PC).

[Measurements](#measurements) says how much columns buy on each target, and when.

## Authored data: `props` (ADR 0053)

A scene entity can carry typed fields the editor authors: a `kind` (the name of the
behaviour that reads them) and values of type `i32`, `f32`, `bool`, text, `Vec2`, `Vec3`,
color, asset handle, entity reference, or a list of one, and those of ADR 0098 below. They ride in the baked scene (and in
the exported code) as a separate section indexed by node, not in `SceneNode`, so an
entity without props costs nothing and the `entity_layout` sizes do not change.

```rust,ignore
if let Some(p) = baked.props(node) {       // or `PROPS.props(node)` in exported code
    let speed = p.get_f32("speed").unwrap_or(1.0);
    let end = p.get_ref("end");             // Option<usize>: another node's index
}
```

- Read them **once, at spawn or reset**, into the game's own arrays (the showcase's
  `Warp`); a field read per frame is a binary search and a string compare for a value that
  does not change.
- A reference is a node index, and the index of the `i`-th node is the `i`-th entity
  spawned from the scene in order (`world.iter().nth(i)` right after the spawn). Do not
  keep it across a spawn or despawn: resolve to an `EntityId` first.
- Getters are strict about the type; the default belongs to the game. `BakedScene::parse`
  does not validate the section (code is heap on the N64); reads are bounds-checked and a
  reference past the scene's nodes reads as unset. Call `validate_props()` in a test.
- An entity may have **several blocks**, in the order of the file, each a kind with its own
  fields, a kind more than once, each on or off
  ([ADR 0097](adr/0097-several-blocks.md)). `props(node)` is the first:

  ```rust,ignore
  for block in baked.blocks(node) {              // or `PROPS.blocks(node)`
      if !block.enabled() {
          continue;                              // what "off" means is the game's
      }
      match block.kind() {
          "mover" => { /* block.get_f32("speed") */ }
          "trigger" => { /* block.get_ref("opens") */ }
          _ => {}
      }
  }
  let second = baked.block(node, "trigger", 1);  // by kind and which of it
  ```

- **Choices, flags, structures, block references and curves**
  ([ADR 0098](adr/0098-more-types-of-props.md)). The scene has names; the game reads the position of the
  option in the project's `assets/props.schema.ron`, or a bit for each flag:

  ```rust,ignore
  let mode = match guard.get_enum("mode") {       // options: ["idle", "walk", "run"]
      Some(0) => Mode::Idle,
      Some(2) => Mode::Run,
      _ => Mode::Walk,
  };
  let burns = guard.get_flags("hurt_by").unwrap_or(0) & 1 != 0; // the first option
  let range = guard.get_struct("eye").and_then(|eye| eye.get_f32("range"));
  if let Some(stops) = guard.get_list("stops") {
      for stop in (0..stops.len()).filter_map(|i| stops.fields(i)) {
          // the fields of one stop: stop.get_vec3("at"), stop.get_f32("wait")
      }
  }
  let door = guard.get_block("opens");            // the block itself: its node, its fields
  let fade = guard.get_curve("fade");             // fade.evaluate(t), as `Curve::evaluate`
  ```

  A structure (`PropFields`) has the getters of a block. **The order of `options` is part of what is
  baked**: add new ones at the end. A game that keeps the type in its own code can write the schema file
  from it: what such a tool can rely on is in `trino_scene::schema`.
- This is data only. There is no component registration, query or scheduler (ADR 0049
  still holds); the logic that uses a kind is a function the game calls from `update`.

## Systems are functions over slices

There is no scheduler. A "system" is a function the game calls from `update` in the
order it wants, and the engine's services take the game's slices instead of owning the
data:

| Service | Takes | Notes |
|---|---|---|
| `physics::World { statics, dynamics: &[Solid] }` | the level grid + the frame's moving solids | `EntityStore::solids` fills the `Aabb`s from the store |
| `CharacterController<S>` | a body's position, velocity, the world | `f32` or `Fx` (Q16.16, bit-identical on every target) |
| `ParticleSystem<N>` | its own fixed pool | `update(dt)`, then draw |
| `GraphInstance<L, I, E>` + `GraphTables` | one small instance per character, the tables shared | sized by the game |
| `Renderer::draw_model_instances` | `&[Instance]` | the N64 and the 3DS loop over `draw_model_matrix`; the PC instances on the GPU |
| `mem::{FrameArena, Arena, LevelArena}` | bytes the game owns | bump allocation per frame or per level |

The order of the calls in `update` is the order things happen, which is the same on every
target, and that is what keeps the simulation deterministic.

## Snapshots, hashes and determinism

- **Snapshot:** a game whose state is plain data snapshots it with `snapshot::save_raw` and
  restores it with `load_raw`. For a `Copy` struct, use `save_copy`/`load_copy`. A snapshot
  that may leave its process (`portable_state() == true`: the PC's crash tail,
  `TRINO_RECORD_FROM`, `replay cut`) must not carry addresses. castle64's `load_state`
  puts back the fields that belong to the loading process (`HostLocal`).
- **Hash:** `StateHasher` field by field. `#[derive(Hash)]` is not a cross-platform hash:
  it hashes arrays as raw memory in the CPU's byte order, and the N64 is big-endian.
- **No `Option<f32>`-style payloads in hot loops on the N64.** LLVM can read the
  uninitialized float before the `is_some` test, and a denormal traps on the VR4300. Keep
  a flag and an always-initialized value (`alive: bool` beside `pos`).
- **Fixed point for cross-machine lockstep.** Solid Eleven's sim is Q16.16 (`Fx`), and
  the controller accepts it too.

The `replay` self-test step plays castle64's PC recording on every target and checks
the hashes. That proves the state, its hash and its updates agree everywhere.

## Measurements

castle64's `entity layout` step (`examples/castle64/src/entity_layout.rs`) runs one
gameplay system over the three shapes:

- **store:** `EntityStore<N>` plus the game's data in a side array indexed by `user`;
- **aos:** a 64-byte struct per actor;
- **soa:** the same fields as columns.

Each frame the system integrates velocity with gravity, clamps to the ground, counts a
timer down and runs a radius query. The step also copies the whole state (a snapshot) and
hashes it with `StateHasher`. All three shapes give the same hash on every target. The full
tables, the method and the PC and Web numbers are in
[ADR 0049 §4](adr/0049-entity-and-gameplay-state-model.md#4-measured).

![Bar chart: N64 µs per frame at 128 entities for update and query, store vs aos vs soa](media/diagrams/entity-layout-n64.svg)

*N64 (ares, Expansion Pak, mean over 4 code layouts, spread under 4 %), 128 entities, µs
per frame. "Cold" flushes the 8 KB data cache before each frame. Produced by
`TRINO_N64_ENTITY_LAYOUT=1 cargo xtask test n64 --expansion-pak on`.*

| N64, 128 entities | store | aos | soa |
|---|---|---|---|
| bytes per entity (`size_of`) | ~366 (`Entity` alone: 312) | 64 | 63.5 |
| update, warm / cold | 569 / 721 µs | 125 / 323 µs | 144 / 325 µs |
| radius query, warm / cold | 159 / 305 µs | 99 / 205 µs | 104 / 157 µs |
| snapshot copy | 4 536 µs | 801 µs | 789 µs |
| `StateHasher`, field by field | 2 492 µs | 2 142 µs | 2 288 µs |

What the numbers say:

- **Whole `Entity` slots are the expensive shape for hot loops.** At 128 entities the store
  costs 0.44 ms more update time than a lean struct on the N64, and its snapshot is 5.7×
  bigger. Keep per-frame logic in your own arrays, and let the store do what it is for:
  spawning, finding, colliders, drawing.
- **Columns barely beat a lean struct at game-like counts.** On the N64 at 128, columns
  win only a cold query over one hot field (−48 µs). They lose 18 µs on a warm update. At
  512, a one-column query is −48 % (−387 µs). That is the case where hand-written columns
  pay.
- **Hashing is the biggest per-entity cost on the N64** (~17–19 µs a live entity, more than any
  layout difference). It runs only where a hash is taken (recordings, lockstep checks), so
  hash what decides the simulation and nothing render-only.
- **On the PC and the Web** every shape runs in single-digit µs at 512 entities, and none
  wins consistently. Measured on a loaded machine, so read the ADR's ranges.
- **The 3DS was not measured.** devkitPro wasn't available; the step only type-checked.
  The guidance assumes its ARM11 behaves like the other in-order CPUs, which is an
  estimate.

### What each platform changes for gameplay state

| | N64 | 3DS / New 3DS | PC | Web |
|---|---|---|---|---|
| RAM for everything, code included (`Caps::ram_bytes`) | 4 MB, 8 MB with the Expansion Pak | 64 MB on both models | the machine's | the tab's |
| CPU for `update` | 1 core, 93 MHz, 8 KB data cache | 1 core at 268 MHz plus a 30 % share of core 1 for the worker; the New 3DS: 2 cores at 804 MHz | many cores | one thread |
| Where layout matters (measured) | `Entity` slots vs a lean struct: 4.5× at 128. Columns: only for big counts | not measured | µs at 512: rarely | µs at 512: rarely |
| Snapshots | not taken in play | lockstep over local wireless hashes, no rollback | rollback (ggrs), crash tail, recordings | rollback over WebRTC, recordings |
| Code size of a framework | paid from the heap (the step's 26 KB broke the base console's self-test) | small next to 64 MB | free | download size |
| Parallel systems | no | the second core is shared with asset decode and audio streaming | yes, under the thread budget | no |

## Why there is no dynamic ECS

A Bevy-style ECS (component types registered at run time, archetype tables that move
entities between them, `Query<(&A, &mut B)>`, a parallel scheduler) was evaluated and
rejected for the engine (ADR 0049):

- **Dependencies.** Games depend only on `trino-core` (`xtask/tests/dep_graph.rs`), and
  the core has no dependencies. `bevy_ecs`, `hecs` and `legion` need `alloc` and `TypeId`
  and can't be used by a game.
- **Code is heap on the N64.** Generic queries are monomorphized per component tuple and
  per crate. A generic animation playback once took the N64's animation code from 27 to
  70 KB (#138). The base console's self-test runs with about 130 KB of heap to spare.
- **Hot reload.** Run-time component registration needs `TypeId`, which can't cross the
  dylib boundary, and archetype storage changes layout at run time.
- **Snapshots.** Archetype tables in heap allocations aren't one byte copy. Rollback
  would need a serializer, and a portable snapshot would need one that rewrites
  addresses.
- **Where the time goes.** On the N64 a frame's cost is the T&L, the RSP and the RDP
  (about 110 µs of CPU per RSP draw that misses the memo, about 6 µs of RSP per
  triangle). Iterating game entities is a small share of it (see
  [Measurements](#measurements)).
- **Parallelism.** The one platform where a scheduler would pay is the PC. The Web is
  single-threaded, the N64 has one core, and the 3DS's second core is already shared by
  asset decoding and audio streaming. On the PC, the engine's heavy work (CPU T&L
  fallback, bakes) is already parallel under the thread budget (ADR 0031).

## Checklist for a new game's state

1. One game struct, kept by the host for the whole run. Build it in place if it is large
   (`Box::new_uninit`, `write_new`).
2. Fixed arrays per kind of actor, each with the fields its logic reads. Add an `alive`
   flag or a count, never `Option<T>` around floats.
3. Scene objects in an `EntityStore<N>` sized to the level, with game logic in your own
   arrays keyed by `user` or tags.
4. Hundreds of identical things: an engine service, else columns, and measure.
5. `state_hash` field by field with `StateHasher`; `save_state`/`load_state` with
   `snapshot::save_raw`/`load_raw`; `portable_state` only if no field holds an address.
6. Under `watch pc`, change functions freely and restart after changing the struct's
   layout.
7. Measure on the N64 before optimizing layout (`cargo xtask test n64`, the
   `n64-performance` skill). The frame's cost is usually in drawing.
