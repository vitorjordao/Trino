# ADR 0114: Helper joints (`HLPR`) and spring joints (`SPRG`)

Status: accepted (December 2026). Issues #396 (helper joints, step 2) and #399 (spring joints).
Format additions: TMDL sections `HLPR` (PC and Web) and `SPRG` (PC, Web and 3DS).
Trait addition: `Renderer::pose_springs` (defaulted method; `GAME_API_VERSION` unchanged).
`Caps` addition: `Caps::max_spring_chains`.

## Context

Good edge loops around elbows, knees, wrists and forearms still lose volume under linear-blend
skinning: twisting a forearm 90 degrees thins a two-joint tube to ~71 % of its radius, and
bending an elbow 120 degrees pinches the inside and flattens the outside. Baking corrective
joints into every clip costs clip RAM and breaks down whenever the final pose differs from a
single clip (animation blends, layers, or foot IK bending a knee past the clip).

Similarly, hair, coats, tails and straps authored only in clips move as rigid blocks when a
character turns, accelerates or walks into wind.

Both problems belong in `trino_core::anim` (`no_std`, zero dependencies, deterministic core
math), running in a fixed order after the rest of the animation stack:

**Evaluation order:** `graph → layers → foot IK → helper joints → spring joints`.

## Decisions

### 1. Helper joints (`HLPR`, issue #396)

A helper joint is an ordinary joint in `SKEL` that clips leave at rest. Rules live in a new
optional TMDL section `HLPR` (skipped by older readers; malformed sections fail with
`MeshError::BadSection`).

Two rule kinds only:
- **Twist (`kind = "twist"`):** swing-twist decomposition of `from`'s local rotation relative
  to its rest pose about one local axis (`x`, `y`, or `z`), applying `share` of that twist
  angle to the helper's local rest rotation.
- **Bend (`kind = "bend"`):** angle of `from`'s local rotation relative to rest, looked up
  piecewise-linearly in a sorted `(angle, offset)` table in the helper's parent's local space
  (centimeters in the manifest, meters in `HLPR`), plus an optional `(angle, scale)` table.

Validation at bake and at parse rejects: `target >= joints`, `from >= joints`, `target == from`,
duplicate targets, a `from` that is itself driven by a helper, non-finite numbers, negative or
unsorted angles, and unknown kinds/axes/flags.

Manifest declarations live under `[models.<name>.helpers]`. Setting `humanoid_helpers = true`
adds ready-made rules for any present VRM 1.0 helper joints (`twist_forearm_l/r`,
`twist_upperarm_l/r`, `help_elbow_l/r`, `help_knee_l/r`, `help_wrist_l/r`,
`help_shoulder_l/r`) aligned to the standard skeleton's axes (`+Y` along the bone, `+X` bend);
explicit rules override them. `mirror_x` negates bend X offsets.

**Evaluation:** one out-of-line function (`anim::helpers::solve`) called at the end of both
`Mesh::pose_world` and `Mesh::pose_world_layered` — after the graph, layers and foot IK —
reading `from`'s local rotation as `inverse(parent_world) * world` and rewriting the helper's
world matrix and its descendants'. Poses pushed through `Renderer::push_joint_pose` (ADR 0078,
`skel.given`) bypass helpers because the caller already wrote every joint. Models without
`HLPR` pay one empty-slice check per pose and produce bit-identical poses.

**Tiers:** PC and Web bake and run `HLPR`. Console bakes (`n64`, `n3ds`) omit `HLPR`, and the
PC renderer's console profiles strip it on upload (`without_helpers`) so simulated console looks
match hardware. On `target_os = "none"` (N64), both parser and solver are compiled out
completely (`#[cfg(not(target_os = "none"))]`), adding zero bytes to `MeshLayout` and leaving
`tessellate_joints` untouched (16 KB I-cache guard).

### 2. Spring joints (`SPRG`, issue #399)

Spring chains and body colliders live in a new optional TMDL section `SPRG` (v1), authored via
`[models.<name>.springs]` and `[models.<name>.colliders]`:
- Chains accept either a glob pattern (`chain = "cloth_back_*"`, grouping non-branching
  parent→child runs) or an explicit joint list (`chain = ["tail_1", "tail_2"]`), plus
  `stiffness`, `gravity`, `drag`, `radius` (cm), `follow` and `collide` (collider group names).
- Colliders are named groups of spheres (`{ sphere = "head", radius, offset }`) and capsules
  (`{ capsule = ["jointA", "jointB"], radius }`) in centimeters.
- Unknown joint or collider group names, branching globs, duplicate moving joints, or chains
  hanging from another chain fail the bake with candidate lists. `mirror_x` mirrors collider
  offsets and segment axes.

**Runtime (`trino_core::anim::Springs<const N: usize>`):** fixed-size, zero-allocation state
owned by the game beside its `AnimGraphInstance` (`N` = total simulated chain joints, e.g.
`Springs<32>` for 8 chains of 4). Uses VRM spring-bone Verlet integration with rest-direction
stiffness, gravity, drag, external `wind: Vec3`, fixed link lengths (turns only — lengths never
change), and iterative sphere/capsule push-out using the chain joint's radius.

- **Frame-rate independence:** fixed `1/60 s` substeps (`SPRING_STEP`) with an accumulator and
  linear interpolation of drawn tails between the previous and latest step, advancing root
  position proportionally across substeps so 30, 60 and 144 fps match closely.
- **`follow` (0..=1, 0 by default):** the share of the *clip's* movement a chain goes along with
  at once, and of the character's own movement its drag is against. A tail collides only at its
  joints, so on the reference character (28 cm links, a run that lifts the thigh in 0.16 s) no
  stiffness kept the front tails out of the legs: 67–89 mm inside at 3 m/s, because a steady
  run's air drag pushes them back as much as their lag does. With `follow = 1` the clip, which
  already carries the coat over the thighs, sets where it hangs (3.4 mm, the clip's own), and
  starts, stops, turns and the wind still swing it
  (`xtask/tests/lamplighter_alive.rs`).
- **Stall and teleport safety:** at most `MAX_SPRING_STEPS` (4) substeps per update (a 1 s
  stall neither explodes nor spends 60 steps); root motion exceeding `teleport` (default 1.0 m
  at model scale) resets the chains cleanly to the current pose. `reset()` does the same on
  camera cuts.
- **Distance fade:** `weight` in `0..=1` blends the turn from rest; at `0.0` nothing is
  simulated and the chain resets on re-entry.
- **Determinism:** core math only (`math3d`, `trig::sqrt`, no `mul_add`, no `f32::sqrt`),
  giving identical joint bits on PC, Web, 3DS and N64.

**Convenience API & 3DS `push_joint_pose`:**
`Renderer::pose_springs(model, anim, world, &mut springs, dt) -> Option<AnimRef>` poses the
model (`pose_joints`), steps up to `Caps::max_spring_chains` chains in `SPRG`, and submits the
resulting matrices via `push_joint_pose`, falling back to `anim` where refused or idle.

To run springs on the Nintendo 3DS, `crates/platform-3ds` implements `push_joint_pose`
(`crates/platform-3ds/src/joints.rs`), enabling `Mesh::with_joints` on `target_os = "horizon"`
while keeping it compiled out on `target_os = "none"`. The PC's `SimProfile::N3ds` matches.

| Target | `Caps::max_spring_chains` | `HLPR` baked | `SPRG` baked |
|---|---|---|---|
| PC / Web | 16 | yes | yes |
| New 3DS (`HwTier::Expanded`) | 4 | no | yes |
| 3DS (`HwTier::Base`) | 2 | no | yes |
| N64 | 0 | no | no |

**Presentation only:** `Springs` stays out of `Game::state_hash` and rollback snapshots. Active
chain counts differ by target and distance fade turns far characters off, so gameplay rules must
never read a spring joint's position. `crates/core/tests/springs.rs::a_replay_hash_with_and_without_springs_is_equal`
pins this contract.

### 3. Editor and self-test

- **Editor Animation tab (`crates/editor/src/anim_panel.rs`):** adds a **Helpers** toggle
  (on/off comparison by re-posing `without_helpers`) and a **Springs** section (play springs
  with the clip or graph, toggle 3D wireframe overlay of chains and sphere/capsule colliders,
  and a **Shake** button + Reset), covered by `egui_kittest` including 960×600 layout audit.
- **Self-test (`examples/castle64/src/selftest.rs`):** new step `helpers and springs` pins
  `HELPERS_HASH` and `SPRINGS_HASH` across PC, 3DS (Azahar) and Web. On the N64, helpers are
  compiled out and the springs hash sweep is behind `TRINO_N64_SPRINGS=1`
  (`castle64/springs-check`) so the base N64 ROM pays zero extra code or heap.

## Cost

Measured in release mode on the host CPU (benchmarks in `crates/core/tests/helpers.rs` and
`crates/core/tests/springs.rs`):

| Workload | 1 character | 20 characters |
|---|---|---|
| Helpers (12 rules, delta over plain `pose_world`) | +2.79 µs (`1.71 → 4.49 µs`) | +53.97 µs (`31.79 → 85.76 µs`) |
| Springs (8 chains of 4 joints + body capsule) | 13.5 µs / frame | 254.3 µs / frame |

N64 ROM (`cargo xtask build n64`, default ROM without `TRINO_N64_SPRINGS`):
- `mips64-elf-size target/n64/trino.elf`: `text = 1 962 612`, `data = 40 408`, `bss = 12 084`, `total = 2 015 104` (GNU size: `text = 1 769 752`, `data = 233 268`, `bss = 12 084`).
- `tessellate_joints::<false, false, false>`: `16 256` bytes (I-cache ceiling `16 384`).
- `hot block`: `16 296` bytes at `0x80000480` (unchanged from ADR 0078, under `16 384`).
- Helpers (`HLPR`) and `Mesh::with_joints` are compiled out of `target_os = "none"`.

## Consequences

- Existing models without `helpers`, `humanoid_helpers`, `springs`, or `colliders` bake byte
  for byte identically; all goldens are unchanged.
- `GAME_API_VERSION` remains unchanged (`Renderer::pose_springs` has a default body).
- Both `HLPR` and `SPRG` are fuzzed by `crates/fuzz`'s `tmdl` target with dedicated seeds.
