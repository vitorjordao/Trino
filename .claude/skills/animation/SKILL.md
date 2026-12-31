---
name: animation
description: Animate Trino characters without hand-written clip logic — animation graphs (state machines, 1D and 2D blend spaces, layers with joint masks — override and additive —, inertialized transitions) as `assets/anim/<name>.anim.ron`, folded per platform by `Caps::anim_layers`, clip events and root motion in the manifest, keyframe compression (`anim_compression`, TMDL `ANMC`) for console RAM, and tiered foot IK (`ik`, `FootIk`, `Caps::anim_ik`) — checked with `cargo xtask anim check`, run headless with `anim simulate`, measured with `model inspect --anim --compressed`, edited in the Animation tab's Graph mode. Use for "state machine", "blend walk/run", "animation graph", "footstep sound/event", "root motion", "foot sliding", "compress animations / save RAM", "feet on slopes / IK", "humanoid / share a clip between characters / retarget", or porting a game's own clip-picking code to a graph.
---

# animation: graphs, events, root motion, compression, foot IK

Everything is text an agent writes and the editor edits; everything runs in
`trino_core::anim` (`no_std`, fixed size, deterministic), so a graph plays the
same poses on PC, N64, 3DS and the Web. The output is an `AnimRef` every
backend already draws: no backend code for any of it (ADR 0034).

## The files

| What | Where | Baked to |
|---|---|---|
| clip events, root motion, compression, IK chains | `[models.<name>]` in `assets/manifest.toml` | TMDL `AEVT`, `ROOT`, `ANMC`, `IKCH` |
| a graph | `assets/anim/<name>.anim.ron` | blob `anim/<name>` (`TANG`), every platform (rides `ui::bake`) |
| a scene entity playing a graph | `anim_graph: Some((graph: "anim/x", state: "s", params: {"speed": 0.8}))` on the entity | not in TSCN or exported code (a console game drives its graph itself) |

```toml
[models.strider]
file = "models/showcase/strider.glb"
anim_fps = 20
once = ["hop"]
root_motion = ["walk", "run"]          # the root's ground motion leaves the clip for a track
anim_compression = true                # or { rotation = 0.5, translation = 0.002, scale = 0.001 }
ik = { pelvis = "hips", left = ["thigh_l", "shin_l", "foot_l"], right = ["thigh_r", "shin_r", "foot_r"] }
events.walk = [{ at = 0.0, name = "foot_l" }, { at = 0.5, name = "foot_r" }]
events.hop = [{ at = 0.4, name = "sfx:jump" }]   # sfx:x carries sounds/x
```

Write `events.<clip>` as dotted keys on the model's table: the editor's text
edits (`manifest::edit::set_model_events`) keep every other line, and a
`[models.x.events]` sub-table would end the model's table for them.

```ron
AnimGraph(
    model: "models/strider",
    params: { "speed": Float(0.0), "grounded": Bool(true), "hop": Trigger },
    states: {                                   // written order kept; the first is the start
        "locomotion": Blend1D(param: "speed", points: [(0.0, "idle"), (0.8, "walk"), (2.0, "run")]),
        "hop": Clip(clip: "hop", root_motion: false, events: [(0.1, "crouch")]),
    },
    transitions: [                              // first true one wins; from: "*" or Any = any state
        (from: "locomotion", to: "hop", when: And([Trigger("hop"), Param("grounded")]), blend: 0.08),
        (from: "hop", to: "locomotion", when: Finished, blend: 0.2),
    ],
)
```

Conditions: `Always`, `Trigger("t")`, `Finished`, `Param("b")`, `Not(..)`,
`And([..])`, `Or([..])`, `Greater("f", 1.0)`, `Less("f", 0.5)`, `After(seconds)`.
States: `Clip(clip:, loop:, speed:, speed_param:, root_motion:, events:)`,
`Blend1D(param:, points:, wrap:, speed:, speed_param:, root_motion:)`.
Optional fields are written bare (`start: "idle"`, not `Some("idle")`); unknown
fields are errors.

## The loop (no GUI needed)

```
cargo xtask anim check [name] [--platform n64] [--json]   # names, kinds, limits, events past the end, unreachable, dead ends
cargo xtask anim simulate strider --script s.ron --out trace.json [--json]   # states, transitions, events, root motion, pose samples
cargo xtask anim new <name> --model models/x              # one state per clip
cargo xtask anim export <name> --out x.tang [--platform p]  # the baked blob, for a game that embeds it
cargo xtask anim export <name> --rust x.rs [--static NAME]  # its decoded tables as static Rust: no parser linked (#138)
# every anim command takes --dir <project> (another project's assets/, e.g. examples/solid-eleven)
cargo xtask model inspect models/strider --anim --compressed [--json]   # stride, slide (constant vs carried), events, ANMC bytes and errors
TRINO_SCENE=scenes/striders.scene.ron cargo run -p trino-app-pc         # entities play their graphs, carried by root motion
```

A script: `Script(dt: 0.0166, duration: 5.0, steps: [(at: 0.5, set: {"speed": 0.8}), (at: 2.5, trigger: ["hop"])])`.

## Game code

```rust
let mut blob = GraphBlob::new("strider");             // in the game struct
let (graph, changed) = blob.get(platform);            // in update_with (live reload)
let g = graph.unwrap();
let speed = g.param_named("speed").unwrap();          // cache the indices
inst.set_float(speed, v);  inst.set_trigger(hop);
inst.update(&g, dt);
for e in inst.events().iter() { if let Some(s) = e.sound { audio.play_sound(s) } }
let (pos, yaw) = inst.root_motion().apply(pos, yaw, 1.0 / WORLD_SCALE);
let ik = FootIk::default().pose(caps, &matrix, inst.feet(&g).unwrap(), |p| ground_y(p));
params.anim = Some(inst.anim(&g).with_ik(ik));
```

- **A trigger lives one update**: set it right before `update`; a transition
  that reads it consumes it, the update clears the rest.
- **A clip state's clock is the game's own seconds** (unwrapped, not clamped):
  an instance updated with the same `dt` as an old `self.time += dt` poses
  bit-identically (the showcase robots, `xtask/tests/anim_showcase.rs`). A
  blend space's clock is cycles (both clips at the same fraction).
- **Several entities on one graph**: one instance each, `AnimGraphInstance::new_in`
  for a start state of its own.
- Events: a blend fires only its heavier clip's (walk and run don't both
  step); a transition fires only the state it goes to.
- An `AnimRef` mixes at most three clips (`AnimRef::blend` + `AnimRef::over`);
  a pose beyond that (layers, a 2D space fading into another, inertia) is an
  `AnimPose` through the renderer's pose table (below), folded per tier.

## Layers, 2D blend spaces, inertialized transitions (issue #112, ADR 0039)

```ron
AnimGraph(
    version: 2,                                  // written by to_ron when needed
    model: "models/strider",
    params: { "speed": Float(0.0), "aim_x": Float(0.0), "aim_y": Float(0.0), "aiming": Float(0.0), "fire": Trigger },
    states: { "locomotion": Blend1D(param: "speed", points: [(0.0, "idle"), (0.8, "walk"), (2.0, "run")]) },
    transitions: [(from: "locomotion", to: "hop", when: Trigger("hop"), blend: 0.15, mode: Inertial)],
    layers: [
        (name: "upper", mask: ["torso", "head", "arm_l", "arm_r"], weight: "aiming",   // or 0.6
         states: { "aim": Blend2D(x: "aim_x", y: "aim_y", points: [(0.0, 0.0, "aim"), (-1.0, 0.0, "aim_left"), ..]) },
         transitions: [..]),
        (name: "breath", mode: Additive, weight: 0.6, states: { "breathe": Clip(clip: "breathe") }),
    ],
)
```

- **Masks name joints** (glTF node names, exactly; empty = every joint), or
  a subtree: `"torso/*"` is the torso and every joint under it (issue
  #136; no other `*` form). `cargo xtask model inspect models/x` lists the
  joints. The bake resolves them against the model's joints and parents
  (`trino_asset_pipeline::joints`, TMDL order): without them a mask is a
  `check` error, never a silent all-joints mask.
- **Layers are machines** of their own (states, transitions, start, layout),
  evaluated bottom to top after the base; a trigger a lower machine consumed
  is gone for the layers above. Only the base moves the root and gives
  `feet()`; every layer fires its events.
- **Override** lerps the masked joints toward the layer's pose by its weight;
  **Additive** adds each clip's motion from **its first frame** (author a
  breath or a recoil as full poses). Two override layers on the same joints:
  a `check` warning.
- **`Blend2D`**: Delaunay triangles baked from the points (no duplicates, not
  all on a line — `check` errors), barycentric weights, the nearest edge
  outside the hull, phase-synced like `Blend1D`.
- **`mode: Inertial`**: the destination plays alone from frame one plus the
  offset from where the source was, decaying over `blend` (`blend` > 0).
  The renderer stores the offsets once per transition (`PoseCache`, #136),
  so it costs the destination's clips: cheaper than a crossfade where the
  tier keeps inertia.
- **Game code:** `let anim = renderer.push_pose(&inst.pose(&g).with_ik(ik));`
  after `begin_frame`, then `ModelParams { anim: Some(anim), .. }`. The
  renderer folds it to its `Caps::anim_layers` (base N64 1 layer / 3 clips,
  Expansion Pak and 3DS 2 / 6, New 3DS / PC / Web 4 / 12) and keeps it until
  the next `begin_frame`. `inst.anim(&g)` still works: the base N64's fold.
- **The fold** (`AnimPose::fold`, the same on every target): layers past the
  count, then inertia → a crossfade from the frozen source, then the lightest
  samples. `cargo xtask anim check <g> --platform n64` prints it per tier;
  the editor's N64 look shows it (and its notes).
- **Foot slopes**: `FootIk::slope(caps, &m, feet, |p| ground_normal(p))` →
  `pose.with_slope(..)`; feet turn onto the ground at most 30°; layered poses
  only (the base N64 drops it).
- **Graphs ride their model's groups on the consoles**: a grouped model's
  graph is not in boot RAM; read it with `platform.group_blob(id)` once the
  group is loaded (`GraphBlob` is the boot path).
- `cargo xtask anim simulate` traces each layer (`layer` on segments and
  transitions, `layers` and the pose digest on samples, `inertial` marks).

## The pose cache (issue #136)

Each backend keeps a `render3d::PoseCache` across frames: a layer's
inertial offsets (`From − To` per joint) and an additive clip's first
frame, keyed by content (the mesh's clips, the layer, the frozen samples'
bits; the clip). It is filled on the serial draw path
(`PoseCache::prepare_growing`, at each draw entry, before shadows, the RSP
command or the PC's CPU workers) and read through `Mesh::with_pose_cache`
wherever a mesh is built with `with_poses`. A miss samples as before: the
pose is bit for bit the same. A new backend draw path: `with_poses(..)
.with_pose_cache(cache.entries())`, and prepare at its entry; clear the
cache in `upload_mesh`/unload (an address can be reused). A clip's
compressed track offsets are decoded once per clip in a pose
(`Located::of`). Never on the base N64 (its fold leaves no layer or
inertia to cache).
`prepare` checks its keys before locating anything: its first version
located every sample (decoding each clip's tracks) on every draw, hit or
miss, and the N64 Expansion Pak's layered draw went 1 568 → 1 930 µs (8
paddings) — the draw locates them again anyway. A cache in front of work
must cost only its lookup on a hit.

## Crowds: tables and sized instances (issue #138, ADR 0040)

Reading the `TANG` blob byte by byte cost a crowd member ~280 µs an update
and ~105 µs a pose on the N64 (Solid Eleven's player graph, 8 layouts), and
an `AnimGraphInstance` is ~800 B. For a crowd:

```rust
// Static tables (a console build: no parser, no decode at run time):
//   cargo xtask anim export player --dir examples/solid-eleven \
//       --rust examples/solid-eleven/src/render/player_graph.rs --static PLAYER_GRAPH
include!("player_graph.rs");                         // pub static PLAYER_GRAPH: GraphTables
type Crowd = GraphInstance<3, 0, 0>;                 // base + 2 layers, no inertia, no events
let mut players = [Crowd::new(&PLAYER_GRAPH); 22];  // ~220 B each (host 224)
p.update(&PLAYER_GRAPH, dt); let pose = p.pose(&PLAYER_GRAPH);
// Or at run time from a blob (live reload, tools): an Arena of bytes_for.
let t = GraphTables::decode_in(&g, &arena).unwrap(); // ~2 KB for the player graph
```

- **Every instance method takes `impl Into<GraphRef>`**: `&AnimGraph` (the
  blob) or `&GraphTables`. Both play the same arithmetic in the same order:
  digests, poses, events and root motion are identical
  (`trino_scene::anim::compare_tables`, the fuzz target, the `graph crowd`
  step's three variants on every target).
- **`GraphInstance<L, I, E>`**: `L` machines (base + `L - 1` layers; a graph
  with more plays the first ones), `I` inertia slots (an inertialized
  transition of a layer without one crossfades over the same time — see
  `target/evidence/graph138/no_inertia.png`), `E` = 0 (no events: nothing is
  fired, `events()` is empty) or 1. `AnimGraphInstance` is `<4, 4, 1>`.
  Digests of any size agree while no inertia runs.
- **Measured (ares, Expansion Pak, mean of 8 layouts), per crowd member:**
  blob 280 + 111 µs (update + pose) → tables 110 + 50 → `GraphInstance<3,
  0, 0>` over tables 86 + 46 (ADR 0040 §6, `N64_COST.us_per_graph_update`/
  `us_per_graph_pose`): 22 players ≈ 2.9 ms;
  `cargo xtask test n64` prints the three variants and fails when the crowd
  line passes twice `N64_COST`.
- **`sync: true` on a layer** (TANG v3): its looping states land, every
  update, at the fraction of a cycle the base's looping state is at (a carry
  layer in step with the walk). `GraphInstance::seek_layer(l, clock)` moves a
  layer's clock by hand (fires nothing).
- **`models: ["models/x_with_tray"]`** (TANG v3): one graph for rigs that
  differ by joints; each layer mask is resolved by joint name per model at
  the bake (a missing clip, another duration or a missing joint fails it);
  the game asks `g.for_model(model_id)` (and decodes that view's tables).
  A graph with no layers keeps its `models` too (the binds are the ids alone):
  a crowd of rigs that share every clip shares one graph. Before the fix such a
  graph baked to v1 and `for_model` found only its own model
  (`anim_tables::a_graph_without_layers_serves_its_models`).
- The bake writes v2 (bytes unchanged) unless a graph uses `sync` or
  `models`.

## Layers read as data (Solid Eleven, Plan & Party, #136)

**Before #138 a graph instance per character didn't fit a crowd on the N64**
(~400 µs an update, 0.8 KB an instance: Solid Eleven's 22 players took the
football template from 30.4 to 39.9 ms). Solid Eleven still reads its kick
layers as data — its picking is the base — now from static tables
(`render::graph::PLAYER_GRAPH`). See the section above for running instances.

For a game that poses its own rig, read the layers as data:
`AnimGraph::layer_named("strike")` → `layer(l).mask` (rig joint bits) and
`layer(l).states` → `state_clip(s)` (a clip state's clip), once (a match, a
level), and lay the clip over the game's own picking with the game's own
weights. Bake the graph against a QA rig with the same clips and joints (a
PC-only model is enough), embed the blob (`anim export`, a test holding it to
its bake) and map the rig's joints to the game's (a test holding the names).
Solid Eleven: `render::graph::KickLayers`, `AnimState::pose_with` (a kick's
`strike` layer over the gait, its `arms` layer only while slow). Plan &
Party: a `carry` layer pushed with `Renderer::push_pose` over the walk, at the
walk's clock. Notes:

- A mask counts its model's joints: rigs that differ by a prop joint list the
  others in `models` (#138) and pick theirs with `for_model`.
- A layer that must stay in step with the base: `sync: true`, or
  `seek_layer` (#138).
- `GraphBlob` links the parser where it is called: a console build that never
  has the blob plays `anim export --rust` tables instead (#138).

## The standard humanoid: names, masks, shared clips (issue #395, ADR 0116)

Two characters whose joints have the same names share clips and graphs. The names are VRM 1.0's,
in `crates/asset-pipeline/src/humanoid.skeleton.ron` (parents, rest, limits, what each tier swallows):

- **Body:** `hips spine chest upperChest neck head`, and by side `leftShoulder leftUpperArm
  leftLowerArm leftHand leftUpperLeg leftLowerLeg leftFoot leftToes` (`right…`). Required: all but
  chest, upperChest, neck, shoulders and toes. Fingers: `leftIndexProximal|Intermediate|Distal`…,
  the thumb `Metacarpal|Proximal|Distal`.
- **Extras** take a prefix: `twist_` `help_` `hair_` `cloth_` `face_`.
- **After a new clip:** `cargo xtask model bend <models/x> --clip <clip>`, then once without
  `--clip` (its crossfades). A clip that leaves the ground goes in `bend = { airborne = [..] }`.
- **Axes:** a joint's +Y runs along the bone, +X bends it the way it bends.

```
cargo xtask model inspect hero.glb                       # "humanoid: yes, 22 of 22, fingers 30 of 30", or what is missing
cargo xtask anim fit walk --from models/adult --to child.glb --out child_walk.glb   # the clip on other proportions, feet planted
```

**Masks:** `"chest/*"` is the upper body on every tier (`parts`, the N64's, has no `upperChest`,
`neck` or shoulders, so don't start a mask there); `"leftUpperArm/*"` an arm, `"head/*"` the head.
One graph serves several bodies with `models: ["models/child"]`; a game asks `for_model`.

**In Blender** (`rig_tools.py`, `humanoid_clips.py`, over a body of `body_tools.py`):

```python
body = ns["body"](ns["proportions"]("child"), tier="low"); arm = ns["humanoid"](body, "low")   # full | low | parts
ns["weights_report"](body)                      # look at it after any hand edit; "ok" must be True
acts = ns["build_clips"](full_arm)              # walk, run, idle, wave on the full skeleton
low = {n: ns["transfer_action"](full_arm, a, arm) for n, a in acts.items()}   # the same on a smaller one
ns["stash_armature_clips"](arm, low); ns["export_glb"]([arm.name], out)
```

A new clip is a table in `HUMANOID_CLIPS`: degrees by phase, legs left to the gait. Whole check:
`cargo test -p xtask --test blender_rig -- --ignored` (or `rig_test.py`, which also draws the tiers
side by side).

**Not humanoids:** nothing standard, and `anim fit` doesn't take them. Keep the trunk's names and
be regular, so that masks read well and a second animal shares the first one's clips:
- four legs: `leftFrontUpperLeg leftFrontLowerLeg leftFrontFoot`, `leftHindUpperLeg`…;
- wings: `leftWing1 leftWing2 leftWing3` from the chest (mask `"leftWing1/*"`);
- a tail: `tail1 tail2 tail3` from the hips (mask `"tail1/*"`).

Traps:
- **A fitted clip keeps the source's faults, to scale**: a walk that slides slides on the other body.
  Read the source's line in `anim fit`'s report before blaming the fit.
- **`foot_slide` is a frame at a time**: a foot can creep 0.3 cm a frame, always the same way. The
  whole-step drift that `anim fit` prints (`anim::stance_drift`) sees it.
- **Measure at the clip's own rate** (`--fps 30`): `model inspect` samples at 15 by default.
- **The scripts of `tools/blender/` share one namespace**: two with a `_leg` or a `CLIPS` of their own
  overwrite each other without an error. Prefix private names (`_clip_…`).
- **Replace what is yours, not what has the name**: building the child's `walk` once removed the
  adult's from the same `.blend`.

## Root motion

`root_motion = ["walk"]` moves the root joint's ground translation and turn
(about +Y, from frame 0) into a `ROOT` track; the clip plays in place. The
graph sums the track over each update (`root_motion()`, in the character's
frame at the update's start). The reference: the strider's walk surges (the
hips speed up mid-step); played at a constant speed its planted foot slides
3 cm a frame, carried by its track 0.0 (`animation_metrics.rs::
root_motion_removes_the_foot_slide_of_a_surging_walk`). Build a root-motion
reference with a non-constant root speed, or the evidence proves nothing: a
constant-speed walk doesn't slide either way.

## Compression (`ANMC`)

Per joint and channel: a constant, or the keys Douglas-Peucker keeps,
quantized (rotations 4 × i16, translations/scales u16 over the track's
range). The bake decodes every frame with the runtime's code and adds keys
until every frame is within the bounds; a clip it can't help stays `ANIM`.
Measured: strider 42 304 → 5 672 bytes of clips (13 %), robot 20 928 → 1 930,
windmill 3 696 → 184 (all three compressed: the base N64's boot assets fell
22.5 KB; the robot's moved four pixels of the N64 `showcase_river` golden).

## Foot IK

`ik` bakes the chains; `IkPose { left, right }` (ground heights under each
foot, model millimetres) rides `AnimRef::ik`; `Mesh::pose` solves two bones
per leg out of line (`anim::ik::solve`), the pelvis dropping for the lower
foot, the feet keeping their clip orientation. `IkPose::NONE` is the clip's
pose bit for bit. `Caps::anim_ik` is on for PC/Web/3DS, off for the N64
(`FootIk { force: true, .. }` for one character, ~0.5 ms a draw in ares:
`perf::N64_COST.us_per_ik_draw`; 33–41 µs in Azahar). The graph's `feet()` gives the ankles for
the ground casts without a mesh.

## Helper joints and spring joints (issues #396, #399, ADR 0114)

**Order of evaluation:** `graph → layers → foot IK → helpers → springs`.

### Helper joints (`HLPR`, #396)

A helper joint is an ordinary joint in `SKEL` that clips leave at rest. Rules run out of line
at the end of both `pose_world` and `pose_world_layered` from the posed world matrices (so
foot IK bending a knee drives the knee's helper too). Poses pushed by `push_joint_pose` are
left alone. PC and Web only (console bakes omit `HLPR`, and `target_os = "none"` compiles the
parser and solver out completely).

```toml
[models.hero]
file = "models/hero.glb"
humanoid_helpers = true                    # standard twist/elbow/knee/wrist/shoulder rules

[models.hero.helpers]                      # explicit rules override humanoid_helpers
twist_forearm_l = { kind = "twist", from = "leftHand", axis = "y", share = 0.5 }
help_elbow_l = { kind = "bend", from = "leftLowerArm", at = [[0, [0, 0, 0]], [90, [0, 0.8, 0.4]], [150, [0, 1.6, 0.9]]], scale = [[0, [1, 1, 1]], [150, [1.1, 1.0, 1.15]]] }
```

- **Axes:** on the standard humanoid (`humanoid.skeleton.ron`), `+Y` runs along the bone
  (twist axis) and `+X` bends elbows/knees. Offsets in `at` are in **cm** in the helper's
  parent's local space; angles are in **degrees**, strictly increasing from `>= 0`.
- **Tuning:** open the Animation tab and toggle **Helpers › Apply helper joints** on/off while
  scrubbing an elbow bend or wrist turn to compare volume retention.

### Spring joints (`SPRG`, #399)

Verlet pendulum chains for hair, coats, tails and straps, with sphere and capsule body
colliders (VRM spring bone rules). Fixed `1/60 s` substeps with accumulator + interpolation
(`MAX_SPRING_STEPS = 4`) so 30, 60 and 144 fps match and a 1 s stall neither explodes nor
burns 60 steps; root jumps past `teleport` (default `1.0 m`) reset the chain cleanly.

```toml
[models.hero.springs]
coat_back = { chain = "cloth_back_*", stiffness = 0.6, gravity = 0.3, drag = 0.4, radius = 3.0, collide = ["legs", "hips"] }
ponytail = { chain = ["hair_1", "hair_2", "hair_3"], stiffness = 0.8, gravity = 0.4, drag = 0.35, radius = 2.5, collide = ["head"] }

[models.hero.colliders]
legs = [{ capsule = ["leftUpperLeg", "leftLowerLeg"], radius = 8.0 }, { capsule = ["rightUpperLeg", "rightLowerLeg"], radius = 8.0 }]
head = [{ sphere = "head", radius = 9.0, offset = [0.0, 2.0, 0.0] }]
```

```rust
// In the game struct (out of state_hash — presentation only!):
let mut springs = Springs::<32>::new();        // N = total moving joints across chains
springs.wind = wind_vec;
springs.weight = distance_fade;                // 0.0 skips work and resets on re-entry
let anim = renderer.pose_springs(model, anim, &world_mat, &mut springs, dt);
renderer.draw_model_matrix(model, &world_mat, Material::VertexLit, &ModelParams { anim, ..ModelParams::DEFAULT });
```

- **Presentation only:** never hash `Springs` into `Game::state_hash` or rollback snapshots;
  chain counts vary by platform (`Caps::max_spring_chains`: PC/Web 16, New 3DS 4, 3DS 2, N64 0)
  and distance fade turns off far characters.
- **A coat or skirt over the legs wants `follow = 1`** (and `gravity = 0`): the clip carries it
  over the thighs and the springs add only starts, stops, turns and wind. Without it a 3 m/s run
  blew the reference coat 8 cm into the legs whatever the stiffness: the chains collide at their
  joints only. Free hair and tails want 0 (or a little).
- **Tuning:** start with `stiffness = 0.6`, `drag = 0.4`, `gravity = 0.3`. Higher `drag`
  (0.5–0.7) damps whipping on fast turns; higher `stiffness` pulls hair back to its clip pose;
  give every chain a non-zero `radius` (2–4 cm) and collider capsules on thighs/torso so coats
  stay outside the legs. In the Animation tab, check **Springs › Show chains & colliders** and
  click **Shake** to test reaction and collider clearance live.

## Faces (issue #397, ADR 0117)

One authored file `assets/art/<name>.face.ron` drives expressions, vowels, gaze and
automatic blinks/glances across every target, baked to `face/<name>` (`TFAC` v1, riding
`ui::bake`, no manifest entry needed):

- **PC and Web (`Caps::face_tier == FaceTier::Joints`):** face joints posed in rest space
  (turns in degrees, moves in cm, independent of bone roll, mirrored with `mirror_x`);
  additive blend, with eyelid closure (`blink_l`/`blink_r` + auto blink) clamped so two
  closing sources never pass closed and closed lids stay closed.
- **3DS, N64 and PC console profiles (`FaceTier::Cells`):** one eye sprite and one mouth
  sprite per drawing on small plates (`<= 32x32` CI4 recommended on N64 TMEM). Blink beats
  strongest expression beats gaze (`look_l`/`look_r`/`look_u`/`look_d`) beats `neutral`.
  Console bakes keep only cells (even when the PC model is `platforms = ["pc", "web"]`);
  Web keeps only poses; PC keeps both for console profiles.

```rust
let mut blob = FaceBlob::new("hero");                   // in the game struct
let mut face = Face::new(seed);                         // presentation only: NOT in state_hash!
if let Some(rig) = blob.get(platform) {
    face.set(Expr::JOY, 0.7);
    face.speak(Vowel::A, 0.5);
    face.look_at(world_point);
    for e in inst.events().iter() { face.clip_event(&rig, e.id); }  // `face:joy:0.7:0.2`
    face.update(&rig, &head_world, dt);
    params.anim = r.pose_face(model, params.anim, &world, &rig, &face);  // joints (no-op past distance / cells)
    r.draw_face_cells(eyes_plate, mouth_plate, &head_world, &rig, &face, &plate_params); // cells
}
```

- **Clip events:** declare `events.<clip> = [{ at = 0.4, name = "face:joy:0.7:0.2" }]` in
  `assets/manifest.toml`. The bake resolves all `face:` events into `TFAC` so `face.clip_event(&rig, e.id)`
  needs no strings on consoles.
- **CLI & Editor:** `cargo xtask face check [name] [--json]` (joints, sprites, required
  names, N64 TMEM), `cargo xtask face shot <name> [--expr joy=1,a=0.5] [--look yaw,pitch]
  [--platform pc|n64|3ds] [--sheet]`, and Animation tab › **Face** (sliders, gaze pad,
  life on/off, PC + console tiers side by side).
- **Presentation only:** never hash `Face` in `Game::state_hash` or save it; replays must
  produce identical hashes with faces on or off.

## Editor

The layer mask is picked on the 2D skeleton or **in the 3D preview**
(issue #136: "In the preview", or `TRINO_EDITOR_ANIM_SELECT=layer:upper,mask3d`):
dots where the renderer posed each joint, click toggles one, Shift+click its
subtree (`mask_toggle` keeps `"x/*"` entries as written).

Animation tab › **Graph** (`TRINO_EDITOR_ANIM_GRAPH=strider:speed=1.4`,
`TRINO_EDITOR_ANIM_SELECT=state:locomotion`): canvas (drag states: `layout`),
parameters driving a live instance, the selected state/transition (conditions
as RON), the check's issues. **Clips** mode: the events lane, Root motion
(extract at bake, carry the preview), Foot IK (`TRINO_EDITOR_ANIM_VIEW=ik=<slope>:<step>[:force]`;
the N64 look has IK off). Inspector › Animation graph on a model entity.

## Self-test steps

`anim layers` (`castle64::selftest::anim_layers`, inside `anim_steps` with the
strider's group): `anim/strider_layers` plays a script whose whole-pose hash
and folds to two tiers are pinned (`ANIM_LAYERS_HASH`), the renderer's joints
for the busiest pose per tier (`ANIM_LAYERS_JOINTS`), layered vs folded
frames, the hardware T&L (RSP, PC GPU) against the CPU via
`GroupHost::set_hardware_tnl`, `TRINO_LAYER_COST:`.
`xtask/tests/asset_groups.rs` panics with the measured values when they move.


`graph crowd` (`castle64::graph_crowd`, issue #138, last in `anim_steps`): 22
instances of Solid Eleven's player graph (embedded) through a scripted match,
three variants — `AnimGraphInstance` over the blob, over the tables,
`GraphInstance<3, 0, 0>` over the tables — whose hashes must agree and equal
`CROWD_HASH`; `TRINO_GRAPH_COST: scene=micro-graph variant=… update_us=…
pose_us=… instance_bytes=…` on every target (gated on the N64). The digest is
taken outside the timed spans (it was once inside and doubled `pose_us`).

`anim graph` (pose hash pinned in `castle64::selftest::ANIM_GRAPH_HASH`;
`xtask/tests/engine_checks.rs::the_anim_graph_hash_is_pinned` prints a moved
one) and `foot ik` (tier, forced, frame read-back, `TRINO_IK_COST:`), on PC,
ares, Azahar and the browsers.

## Traps

- **Masks past joint 31 are `TANG` v4 and PC/Web only (issue #178):** `JointMask.0` is a
  `u32` on a console and a `u128` elsewhere (`JointBits`). Game code reads it with
  `mask.word(0)` / `mask.has(j)` and builds it with `JointMask::from_words`, never `.0`;
  the baker writes v4 only for a graph with layers over a model of more than 32 joints,
  so every other graph is byte for byte what it was. Pose buffers are `[Mat34;
  POSE_JOINTS]` (32 on a console, 128 elsewhere), not `MAX_JOINTS`.
- **A layered pose's slot lives one frame**: `push_pose` after `begin_frame`,
  never cache the returned `AnimRef` across frames (a stale slot draws the
  folded clips, or another pose).
- **A backend's new draw path must build its mesh with `with_poses`**, or it
  draws the folded `AnimRef` silently (`Renderer::pose_joints` tells).
- **A pose from code** (`Renderer::push_joint_pose`, ADR 0078) takes where each joint *is* in
  model space, not the skinning matrix: palette matrices need `· bind` first. Same one-frame
  life as `push_pose`; PC and Web only, `None` elsewhere: keep a clip for the consoles. A test
  of it needs a pose no clip has and a CPU-skinned reference (normals along each joint's inverse
  transpose, ADR 0081; a body mirrored whole draws right, one limb needs `double_sided`): poses taken from `pose_joints`
  can't tell a wrong inverse bind from a right one drawn twice. A test of a table cleared every
  frame fills it again in the next frame: over an empty one a stale slot looks refused.
- **Code is RAM on the base N64:** #112's first build was +33 KB of text and the
  base console ran out at the micro scenes. `optimize(size)` on every new
  console function (closures don't inherit it: make them `fn`s), and look for
  duplicated monomorphizations (`mips64-elf-nm -S --size-sort -C` against
  main's ELF): one `Ui` per size was 60 KB (now `UiCore`).

- **The base N64 has little heap to spare** (the self-test gates 128 KB free): a
  test-only model goes in its own group, loaded where nothing big allocates
  after (`anim_steps` runs last on every host), and one draw a frame in timing
  loops (a batch of 16 rigid models grew the renderer's batch buffers 24 KB for
  good). Check `cargo xtask test n64 --expansion-pak off`.

- A `Some(..)`-free optional RON field needs both `deserialize_with = "bare"`
  and `serialize_with = "bare_ser"`, or the editor's save writes `Some(..)`
  and the next load fails (the round trip test sets every optional field).
- RON hands a bare identifier (`Any`) to `deserialize_any` as a unit:
  `visit_unit`.
- A self-test counting triangles must add the hardware paths
  (`tnl.rsp_tris`, `gpu_tris`, `pc_gpu_tris`): an RSP-drawn model has
  `stats().tris == 0` on the N64.
- Validate every float a blob feeds to `clamp` or a division at parse: a
  corrupt duration made `f32::clamp` panic (`min > max`) in the fuzz test.
- **Generic playback is a copy per source, per instance size and per
  crate on the N64** (#138's first cut: anim code 27 → 70 KB of text). The
  instance methods take `impl Into<GraphRef>` and call non-generic code over
  slices; the `GraphInstance<L, I, E>` wrappers stay thin. Keep it that way.
- **`optimize(size)` cost the graph crowd ~25%** (#138): the per-update path
  (advance, shape, transitions, pose) is compiled for speed; cold code
  (init, digest, transitions' setup, decode) stays `size`. The recursive
  condition evaluator cost ~400 cycles an edge: leaves under `And`/`Or` are
  now read in the loop.
- **On the N64 that path is one block** (#267): unrelated code used to move the
  crowd's `pose_us` from 33 to 103 µs, when `pose` and the function it calls per
  layer landed on the same lines of the 16 KB direct-mapped I-cache. The functions
  of `xtask/src/n64.rs::HOT_BLOCK` sit in `.text.trino_hot.<name>` sections that
  the linker script puts together right after the boot code, under 16 KB;
  `build n64` prints the block and fails when a function leaves it or it outgrows
  the cache. A new function on the path gets `#[cfg_attr(target_os = "none",
  unsafe(link_section = ".text.trino_hot.<name>"))]`, `#[inline(never)]` and a
  line in `HOT_BLOCK`; to make room, move what a crowd doesn't run out
  (`#[inline(never)]`, no section). Ask *inside* the block whether a cold
  function has work (`moves_root`): called for nothing, `clip_root` cost up to
  25 µs an update.
- **A constant copied on that path is a D-cache bet** (8 KB, direct mapped): `let mut p
  = AnimPose::EMPTY` is a `memcpy` from `.rodata`, which moves with the program's
  size, to the stack, which doesn't. Where they share an index each read evicts the
  line being written: +17 µs a pose. Build such values from registers
  (`AnimPose::empty`, `black_box` keeps the compiler from folding it back).
- **Never keep a float-carrying `Option<ClipSample>` in a hot pose path**
  (#136): LLVM hoisted `f0 as f32 + k` of an absent blend above its test,
  and the unset `k` (a denormal) trapped the VR4300 — "Generic floating
  point exception" in `pose_world`, every padding, after an unrelated change
  moved the inlining. Use `ClipSample::NONE` and a flag (`Samples`).
