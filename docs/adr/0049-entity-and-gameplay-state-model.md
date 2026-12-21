# ADR 0049: The entity and gameplay-state model — fixed state and caller-owned stores, no dynamic ECS

Status: accepted (December 2026). Documentation in `docs/ENTITIES.md` and the
`gameplay-state` skill. The measurement is castle64's `entity layout` step
(`examples/castle64/src/entity_layout.rs`, `xtask/tests/entity_layout.rs`,
`perf::entity_report`). It is report only, and opt-in on the consoles
(`TRINO_N64_ENTITY_LAYOUT=1`, `TRINO_3DS_ENTITY_LAYOUT=1`).

## Context

The question was whether Trino should support an ECS (entity–component–system) and
document it. Before this ADR the engine had no ECS and no page explaining how a game
should hold its state. What it had:

- **`EntityStore<N>`** (`crates/core/src/entity.rs`): a fixed array of `Entity` slots with
  generational `EntityId`s and O(N) queries (`find`, `with_tag`, `solids`,
  `triggers_overlapping`, `draw`). An `Entity` is one fixed "archetype" with optional
  components: model, `ModelParams`, clip, collider, LOD, sound, glow, and a `user: u32`.
  Only the showcase uses it.
- **Fixed game structs:** castle64's `enemies: [EnemyState; 4]` and Solid Eleven's
  `Match { players: [Player; 22], .. }`, hashed field by field (`StateHasher`) and
  snapshotted as raw bytes (`snapshot::save_raw`).
- **Services over the caller's slices:** `physics::World { dynamics: &[Solid] }`,
  `CharacterController`, `ParticleSystem<N>`, `GraphInstance<L, I, E>` over shared
  `GraphTables`, `draw_model_instances(&[Instance])`, and `mem` arenas.

A first analysis, read from the code without building or measuring anything, proposed
three options:

- **(A)** document the existing model;
- **(B)** add static structure-of-arrays tables to the core (a `table!` macro: fixed
  `[T; N]` columns, an alive mask, generations, a non-generic slot core), **only if a
  measurement justified it**;
- **(C)** add authorable game components and a parallel scheduler, only with real
  demand.

It rejected a Bevy-style dynamic ECS. Its gains were estimates. This ADR records the
decisions, and the measurement that validated or refuted each estimate.

## Decisions

### 1. Trino's gameplay state is plain data the game owns; no dynamic ECS

Trino will not have run-time component registration, archetype tables, `Query<(&A, &mut
B)>` or a system scheduler. A game holds one struct with fixed arrays; systems are
functions it calls from `update`. The reasons:

- **Dependencies.** Games depend only on `trino-core`, and the core has no dependencies
  (`xtask/tests/dep_graph.rs`). `bevy_ecs`, `hecs` and `legion` need `alloc` and `TypeId`.
- **Code is heap on the N64.** Generic queries are monomorphized per component tuple and
  per crate. A generic graph playback once took the N64's animation code from 27 to 70 KB
  (#138). The measurement step itself shows the scale: ~26 KB of code (29.6 KB of heap)
  for three hand-written layouts was enough to break the base console's self-test (§5).
- **Hot reload** can't carry `TypeId` across the dylib boundary, and needs a layout that
  doesn't change.
- **Snapshots.** Archetype tables in heap allocations aren't one byte copy, so rollback
  would need a serializer.
- **Where the frame goes** (§4): on the N64 the draw path dominates. A scheduler would pay
  only on the PC, which already parallelizes its heavy work under the thread budget
  (ADR 0031).

### 2. Document the model: what to use when (option A, done)

- `docs/ENTITIES.md`: the contract the `Game` trait imposes; the three shapes (fixed game
  struct, `EntityStore<N>`, columns) and when each fits; services over slices; snapshots,
  hashes and determinism; the measurements below; a checklist.
- The `gameplay-state` skill: the same as a working checklist for agents.
- ARCHITECTURE.md's "Gameplay state and entities" section and the docs index.

### 3. No `table!` macro (option B: measured, not justified)

The criterion was written down before measuring:

- **Build it** if, on the N64 at 128 entities, columns beat the best array-of-structs
  layout by ≥ 25 % (beyond the spread over code layouts) **and** save ≥ 0.3 ms a frame;
- **or** if columns win clearly on the PC or the Web at ≥ 512 entities.

Neither held (§4).

- On the N64 at 128 entities, columns against a lean 64-byte struct:
  - update + query with the D-cache flushed: −8.6 % (−46 µs);
  - update with a warm cache: +14.5 % (+18 µs), slower.
- On the PC and the Web at 512 the differences are within the noise of a loaded machine.
  No layout wins consistently.

Columns stay a pattern a game writes by hand when its own profile asks for it (ENTITIES.md
§3). The engine's crowd paths (`ParticleSystem`, `GraphInstance<3, 0, 0>` +
`GraphTables`, `draw_model_instances`) already are columns.

### 4. Measured

The workload is one gameplay system over N entities, one in eight dead:

- integrate velocity with gravity;
- clamp to the ground and wrap the arena;
- count a timer down and hop when it ends;
- a radius query (count the entities within a radius of a moving point and find the
  nearest);
- a copy of the whole state (as `save_raw` does) and a `StateHasher` hash field by field.

It runs in three layouts that produce the same hash (`HASHES`, pinned per count and equal
on every target measured):

- **store:** `EntityStore<N>` with the game's data in a side array indexed by
  `Entity::user`, as `entity.rs` tells a game to do;
- **aos:** a lean 64-byte `Actor`, the size of Solid Eleven's `Player`;
- **soa:** the same fields as columns with an alive mask.

"Cold" means the data cache was flushed before each frame (a 16 KB sweep, twice the
N64's D-cache), with the sweep's own cost subtracted.

**N64, ares, Expansion Pak**, 4 code layouts (`TRINO_N64_TEXT_PAD` 0/352/2048/4096),
µs per frame, mean. The spread across layouts was under 4 %.

| N | layout | update | update cold | query | query cold | snapshot | hash | bytes |
|---|---|---|---|---|---|---|---|---|
| 22 | store | 26.1 | 124.9 | 18.1 | 54.9 | 765 | 371 | 8 056 |
| 22 | aos | 21.4 | 58.1 | 17.9 | 38.2 | 17.5 | 365 | 1 408 |
| 22 | soa | 23.7 | 58.8 | 18.7 | 29.7 | 18.1 | 402 | 1 452 |
| 128 | store | 568.7 | 721.4 | 158.6 | 304.6 | 4 536 | 2 492 | 46 852 |
| 128 | aos | 125.3 | 322.9 | 99.2 | 204.6 | 801 | 2 142 | 8 192 |
| 128 | soa | 143.5 | 325.3 | 104.4 | 156.6 | 789 | 2 288 | 8 128 |
| 512 | store | 2 854.5 | 2 849.4 | 1 336.7 | 1 334.3 | 18 131 | 10 254 | 187 396 |
| 512 | aos | 1 278.0 | 1 282.2 | 805.1 | 806.1 | 3 194 | 9 322 | 32 768 |
| 512 | soa | 1 135.9 | 1 285.3 | 418.6 | 612.3 | 3 153 | 9 894 | 32 320 |

The N64 numbers were taken on the Expansion Pak tier because the base console can't
spare the step's code (§5). The CPU and the RDRAM are the same on both tiers.

**PC** (release, 3 runs, a machine under heavy unrelated load: read as ranges), µs per
frame:

| N | layout | update | query | snapshot | hash |
|---|---|---|---|---|---|
| 128 | store | 0.87–0.94 | 0.36–0.46 | 1.6–1.9 | 15–19 |
| 128 | aos | 0.63–0.78 | 0.37–0.39 | 0.13 | 17–19 |
| 128 | soa | 0.72–0.85 | 0.43–0.65 | 0.13–0.17 | 19–45 |
| 512 | store | 3.9–7.6 | 1.4–2.4 | 6.7–9.9 | 66–95 |
| 512 | aos | 2.9–4.5 | 1.6–1.8 | 1.0–1.2 | 67–72 |
| 512 | soa | 2.8–3.3 | 1.0–2.0 | 1.0 | 48–81 |

**Web** (`cargo xtask test web`, release, the browsers' coarse clocks), update / query µs
per frame at N = 512:

| layout | Chromium WebGL2 | Chromium WebGPU | Firefox |
|---|---|---|---|
| store | 21.2 / 9.5 | 18.6 / 12.4 | 35.1 / 19.8 |
| aos | 17.6 / 5.6 | 14.2 / 7.1 | 15.9 / 6.7 |
| soa | 17.4 / 8.6 | 14.6 / 12.5 | 21.4 / 7.9 |

**3DS:** not measured. devkitPro isn't installed on the machine that measured, so the
step was only type-checked for `armv6k-nintendo-3ds`. Its 3DS numbers are still
estimates (§6).

**`size_of::<Entity>()`:** 312 bytes on the N64 and wasm32, 344 on x86-64. With the
`Option` tag, the generations and the side array, a store slot is ~366 bytes on the N64,
against 64 for the lean struct.

The first analysis's estimates, against the numbers:

| Estimate (from reading the code) | Measured | Verdict |
|---|---|---|
| An `Entity` slot is "a couple hundred bytes" | 312 B (N64, wasm32), 344 B (x86-64) | confirmed, larger than said |
| On the N64, columns iterate faster than fat structs | faster than `EntityStore` slots (−75 % update at 128). Against a lean struct: −8.6 % cold, +14.5 % warm on the update, −23.5 % on a cold one-column query | true against fat slots; not true against a lean struct, except the cold query |
| At 22–128 entities the absolute gain is tens of µs, irrelevant next to the draw path | soa vs aos at 128: −46 µs cold, +18 µs warm | confirmed |
| Iterating 22–128 entities costs tens of µs | lean layouts: 21–125 µs update + 18–104 µs query. `EntityStore`: 26–569 µs update + 18–159 µs query | true for lean layouts; **false for `EntityStore` slots at 128** (0.57 + 0.16 ms) |
| On the PC and the Web the gain is cache-only and small | sub-µs to a few µs at 128–512, no consistent winner | confirmed |
| A rollback snapshot (memcpy of the state) is cheap either way | PC: 0.13 µs (aos) to 1.9 µs (store) at 128. N64: 0.8 ms (aos) and 4.5 ms (store) at 128 | true on the PC and the Web (where rollback runs); not on the N64, which takes none in play (only the host's `rollback_cost` measurement does) |
| Hashing field by field costs about the same per layout | ~17–19 µs a live entity on the N64 (2.1–2.5 ms at 128, 112 of them alive), more than any layout difference | confirmed, and it is the biggest cost measured |
| The 3DS's second core could take sliced systems for a sub-millisecond gain | not measured | still an estimate |

### 5. The measurement step is opt-in on the consoles

The step is ~25 KB of `.text` (62 symbols) plus 0.9 KB of extra `EntityStore` copies. It
costs 29 584 bytes of the base N64's heap total. With it linked, the base console's
self-test fails before the step, at "palette meshes" (`memory allocation of 16384 bytes
failed`).

So castle64's `entity-layout` feature is on in xtask's PC tests and the Web host, and off
in the default N64 ROM and the 3DS app:

- `TRINO_N64_ENTITY_LAYOUT=1 cargo xtask test n64 --expansion-pak on`, where `test n64`
  tables the `TRINO_ENTITY_COST:` lines;
- `TRINO_3DS_ENTITY_LAYOUT=1 cargo xtask test 3ds`.

The 3DS stays off because the step has never run in Azahar. The ROM without the step
passes `test n64 --expansion-pak both` with CI's pinned nightly (2026-11-18). Its base
heap total is within 200 bytes of main's CI log.

## Consequences

- **Documented guidance, with numbers behind it.** Hot per-frame logic doesn't run over
  `Entity` slots at scale. At 128 entities on the N64, `EntityStore` costs ~0.44 ms more
  update time than a lean struct, and a ~4.5 ms snapshot. Keep a scene's hot data in the
  game's own arrays, keyed by `Entity::user`. The store stays the right tool for what it
  does: spawning scene objects, finding them by name or tag, gathering colliders and
  drawing them.
- **No new core API, no new format, no code-size cost on the consoles.** Every golden and
  perf ceiling is unchanged.
- **The step stays in the repository** so the question can be re-measured with one
  command when a game makes it relevant.

## Not done

- **Option B (`table!` macro).** Revisit only for a game that updates ≥ 512 homogeneous
  actors a frame on the N64 and whose profile shows entity iteration over ~1 ms. There a
  one-column query was −48 % (−387 µs) at 512. Measure with this step and the game's own
  frame (`perf ab`).
- **Option C (authorable game components, a parallel scheduler).** The *data* half was
  done in ADR 0053 (December 2026, issue #174): an entity can carry typed, authored `props`
  (a kind and fields, with references to other entities), baked to a TSCN section and to
  Rust tables, read through `BakedScene::props(node)`. The *behaviour* half is still not
  done: no components with logic, no scheduler, no run-time registration. Game logic stays
  the functions a game calls from `update`.
- **3DS numbers.** Azahar times the ARM11 the same on both models (AGENTS.md), so a real
  console would be needed anyway.
- **A cheaper `StateHasher` on the N64.** The byte-wise 64-bit FNV costs ~17–19 µs a live
  entity. It runs only where a hash is taken (recordings every few frames, lockstep
  checks), but it is the largest per-entity cost measured. Worth a separate issue if a
  console session hashes every frame.
- **The base N64 tier with the step linked**, for want of heap.
