---
name: gameplay-state
description: Design and change how a Trino game holds what it simulates — the game struct, fixed arrays per kind of actor, `EntityStore<N>` for scene objects (generational `EntityId`, `spawn_nodes`, `find`, `with_tag`, `solids`, `draw`, the `user` payload), columns (structure of arrays) for big homogeneous sets, the engine services that take the game's slices (physics `World`, `CharacterController`, `ParticleSystem`, `GraphInstance` crowds, `draw_model_instances`, arenas), and the snapshot/hash/hot-reload rules (`state_hash` with `StateHasher`, `snapshot::save_raw`, `portable_state`). Use for "ECS", "entity system", "components", "archetype", "spawn/despawn", "where do I keep enemies", "a crowd of N things", "SoA vs AoS", "my state is too big for the N64", "rollback snapshot", "the replay desyncs after I added a field", or before adding any entity framework to a game or the engine.
---

# gameplay-state (docs/ENTITIES.md, ADR 0049)

Trino has **no dynamic ECS and doesn't want one** (ADR 0049: rejected for dependencies,
N64 code-as-heap, hot reload, snapshots; measured). A game's state is plain data it owns:
one struct, fixed arrays, functions over slices. The guide with real code and the
measured numbers is `docs/ENTITIES.md`; this skill is the working checklist.

## Pick the shape

| Situation | Shape | Reference |
|---|---|---|
| few actors, logic per kind | game struct + `[KindState; N]` per kind | castle64 `EnemyState`, `enemies: [EnemyState; 4]` |
| a fixed cast in a deterministic sim | game struct + `[Player; 22]`, fixed point (`Fx`) | Solid Eleven `sim::engine::Match` |
| objects authored in a scene | `EntityStore<N>` + the game's own arrays keyed by `Entity::user` / tags | showcase `world: EntityStore<128>` |
| hundreds of identical things | an engine service (`ParticleSystem<N>`, `GraphInstance<3,0,0>` + shared `GraphTables`, `draw_model_instances`), else columns — **measure first** | `examples/castle64/src/graph_crowd.rs` |
| per-frame / per-level scratch | `mem::{FrameArena, Arena, LevelArena}` | graph crowd tables |

Data the level designer authors per object (a patrol's speed, which door a lever opens) is
`props` on the scene entity (ADR 0053), not a field on `Entity` and not a side table: read
`baked.props(node)` / `PROPS.props(node)` once at spawn into the game's own arrays
(the showcase's `Warp`). A reference field is a node index: resolve it to an `EntityId`
at spawn and do not keep the raw index across a despawn.

Never add fields to `trino_core::Entity` for one game's logic: it is shared by every game,
the scene format (TSCN, codegen) and the editor, and every byte is paid per slot, in
console RAM (the AGENTS.md pitfall on `SceneNode` bytes).

## Rules that break things when ignored

1. **Determinism:** `update` depends only on the state and the input. Iterate fixed
   arrays in index order; no clock, no host RNG; physics math only through the core's
   functions (no `f32::sqrt`/`mul_add` in simulated code that must match across targets).
2. **`render` doesn't mutate gameplay state** (rollback re-runs `update` only).
3. **Hash field by field** with `trino_core::StateHasher` (`replay.rs`); never
   `#[derive(Hash)]` for a cross-target hash (the N64 is big-endian). Every field `update`
   reads goes in, render-only fields stay out. A field you add and forget to hash shows up
   as a replay that passes on one target and diverges later — add it in the same change.
4. **Snapshots:** plain data → `snapshot::save_raw`/`load_raw` (or `save_copy` for `Copy`).
   `portable_state() == true` only if no field holds an address that differs between
   processes; `load_state` keeps the process-local fields (castle64's `HostLocal`).
5. **No float payload in an `Option` in loops on the N64** (a denormal traps on the
   VR4300): a flag beside an always-initialized value.
6. **Hot reload:** changing the state's layout (a field, an array size) needs a restart of
   `watch pc`; no statics in the game dylib.
7. **Console memory:** size `N` to the level; build big structs in place
   (`EntityStore::write_new`, `Box::new_uninit`, the showcase's `write_blank`), never on
   the N64's 64 KB stack; run `cargo xtask test n64 --expansion-pak both` after growing
   the state.

## Measuring a layout change

The `entity layout` self-test step (`examples/castle64/src/entity_layout.rs`) runs one
workload on `EntityStore`, a lean struct array and columns and prints
`TRINO_ENTITY_COST:` lines on every target (report only, never gated). To judge a
layout change in a real game: measure the game's own frame on the N64 over several code
layouts (`n64-performance` skill, `perf ab`), not a synthetic loop — and compare with the
frame's draw cost first: entity iteration is rarely where the N64's time goes.

## Don't

- Don't add `bevy_ecs`/`hecs`/`legion` to a game (the `dep_graph` test refuses it) or a
  run-time component registry to the core.
- Don't make engine code generic over a game's component tuple (monomorphized code is
  heap on the N64: #138's 27 → 70 KB).
- Don't keep `Vec`s that grow during play in console game state.
