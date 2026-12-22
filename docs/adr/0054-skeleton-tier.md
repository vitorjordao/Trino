# ADR 0054: The skeleton tier — up to 128 joints and four weights per vertex on the PC and the Web

Status: accepted (December 2026). Issue #178. Format changes: TMDL section `SKW4` (new, read
only off the consoles), `TANG` v4 (written only for a graph with layers over a model of more
than 32 joints). **The number 0054 and the `TANG` version are the next free ones on
`origin/main` when this was written; both may need to change on merge** (another change in
flight edits TMDL for submeshes, #177: the sections are independent, the numbers are not).
Documentation in `docs/ASSETS.md`, `docs/unity/MIGRATING.md`, `docs/TESTING.md`, the
`add-asset`, `animation`, `blender-asset` and `engine-feature` skills.

## Context

Everything animated in Trino assumed the N64's limb model: a skeleton of at most 32 joints
(`MAX_JOINTS`), each vertex following one of them, or two with opt-in smooth skinning
(`SKW2`). That is the right model for the consoles and it stays. A character from a modern
pipeline is something else: a humanoid with fingers is 55 to 65 joints, and its skin blends
four joints per vertex. Reducing such a rig to 32 joints and two weights for the PC and the
Web, which have the memory and the vertex throughput for it, throws away the quality the
PC and the Web exist to show.

The ADR 0009 rule applies: what the target can hold is its own; a console that cannot hold
it gets a variant, and a model that does not fit a console is an explicit build error, never
a silent cut.

## Decisions

### 1. The tier is a `Caps` field, not a platform name

`Caps::max_joints: u16` and `Caps::max_skin_weights: u8`:

| | `max_joints` | `max_skin_weights` |
|---|---|---|
| N64, N64 expanded, 3DS, 3DS New | 32 | 2 |
| PC, Web | 128 | 4 |

`MAX_JOINTS` (32) keeps its meaning, the consoles' limit. `MAX_JOINTS_WIDE` (128) and
`MAX_SKIN_WEIGHTS` (4) are the PC and Web's. The PC's console profiles (`SimProfile`) carry
their console's values, so strict mode (`TRINO_STRICT`) panics on a model past the active
profile's `Caps`, as it does for every other budget. 128, not "any": a joint is a `u8` in the
TMDL, a mask is four words, the GPU window is one uniform block (6 KB), and nothing authored
for a real-time game wants more.

### 2. TMDL `SKW4`: four weights, three bytes of joints and three of weights

```
SKW4: per vertex  [j1, j2, j3, w1, w2, w3]   6 bytes
```

The vertex's first joint is the one `SKEL` already holds (`joint_of_vertex`), so the section
adds three joints and three weights; the first weight is `255 - w1 - w2 - w3` (the weights
sum to at most 255, a record that sums to more is `BadSection`). A joint past the skeleton is
`BadSection`. The section is optional, `SKW2` is untouched, and when both are present `SKW4`
wins (the bake writes one). A console build **refuses** `SKW4` at parse
(`MeshError::TooManyWeights`): the section is never read there, so a console never skins
four joints by accident. Four weights cost 6 bytes a vertex against `SKW2`'s 2.

`Mesh::influences(i) -> [(joint, weight); 4]` is the one accessor every consumer (CPU
skinning, the GPU vertex builder, tests) reads; a rigid mesh answers one joint at weight 1.

### 3. `skinning = "smooth4"`, and what a console does with it

The manifest value `skinning` is `rigid` (default), `smooth` (two weights) or `smooth4`
(four; an unknown value is now an error, it used to fall back to rigid). The bake takes
the budget from the platform it bakes for (`SkinBudget::of(platform)`, from `Caps`):

- PC and Web bake what the model asks: up to 128 joints, four weights.
- N64 and 3DS bake a `smooth4` model of at most 32 joints with their two strongest weights
  (renormalized), so **one manifest entry serves every target** when the rig fits.
- N64 and 3DS **fail** a model of more than 32 joints. The message names the model, the limit
  and the variant key, and says the way out:

  ```
  models/hero has 65 joints, over the n64 limit of 32 (the PC and the Web take 128). Bake it
  for the PC and the Web only (`platforms = ["pc"]` in its `[models.hero]` entry) and give the
  n64 a model with at most 32 joints as a per-platform variant: `platforms: { n64: (model:
  "models/hero_n64") }` on the scene entity, variant key `n64` (ADR 0009, ADR 0054)
  ```

A model past 128 joints fails everywhere. The scene bake, the memory report, the impostor
bake, the animation-graph bake and the xtask commands all build their `ModelOptions` through
one function (`ModelDecl::options_for(platform, name)`), so none of them can bake a model the
real bake would refuse.

### 4. One build-time constant sizes every pose array

`POSE_JOINTS` is 32 on a console build (`target_os = "none"` or `"horizon"`, the same cfg
`optimize(size)` already keys on) and 128 everywhere else. Pose buffers, the T&L scratch
(`TnlScratch`), the pose cache's bit set, IK worlds and the per-clip offset tables are sized
by it, so **the console binaries are the size they were**: no array grows, no code path for
four weights is compiled in (`has_wide_skin()` is a constant `false` there, and the generic
`tessellate_joints::<…, WIDE>` instance is never built). `Mesh::pose` and the renderer's
`pose_joints` take `&mut [Mat34]` and assert it holds the skeleton.

`JointMask` is a `JointBits` (`u32` on a console, `u128` elsewhere): a game reads it with
`word(w)` / `has(j)` and builds it with `from_words`. `JointMask(0b1100)` still compiles on
every target; `mask.0 as u32` does not. This is the one source-level change a game can see.

### 5. The GPU path: the same 56-byte vertex, a joint block that grows

The vertex stays 56 bytes. The 4-byte `skin` word (joint 0, joint 1, color slot, spare)
becomes `[j0, j1, slot, j2]` and the old float weight becomes a second 4-byte word,
`skin2 = [j3, w1, w2, w3]` (weights as `u8` over 255). A new flag, `FLAG_WEIGHTS4`, makes the
vertex stage sum four joints; without it the stage lerps two joints by `w1` as before, so
every existing mesh draws the same pixels (the PC goldens are unchanged).

The joint uniform window is 128 joints × 3 rows (6 144 bytes). Draws are packed **variably**:
a draw's block holds its skeleton's joints only, starting at the device's uniform alignment,
so a frame of 2-joint robots costs what it did and a 65-joint column costs 65 × 48 bytes.
`GpuDraw::joints` is a byte offset. Instancing merges draws that share mesh, texture, context
and pose as before.

The CPU T&L is the oracle for the GPU path (`tnl_oracle`): `a_wide_skeleton_with_four_weights_draws_the_same_on_the_gpu_and_the_cpu`
draws a 65-joint four-weight column, the same column on 32 joints, and a rigid robot in one
frame and compares the pixels.

### 6. Animation graphs, layers, masks, IK and `anim check` over the wide skeleton

A layer's mask is a `JointMask`, 128 joints. `TANG` v4 is v3 plus a **wide-mask table** right
after the binds: per mask slot (the layers' own masks in layer order, then each bind's, bind
by bind) three `u32` words for joints 32..128. Word 0 stays in the layer and bind records
where it always was, so a v3 reader that knew nothing of v4 would still read the low joints. It is
written only for a graph that has layers over a model (or a bound model) of more than 32
joints; **every other graph bakes the version and the bytes it did**. `AnimGraph::parse`
checks the table's length like every other table; `GraphTables::decode_in` carries the masks.
`mask_bits`, `mask_toggle` and the editor's mask picker work in 128 bits (`MAX_MASK_JOINTS`);
a mask naming a joint past 128 is an error that says so. The pose cache's bit set, the IK
chains and the clip-compression offsets (`ANMC`) are sized by `POSE_JOINTS`. `anim check`
resolves masks against the model's joint list, so a wide rig is checked as a small one is.

### 7. Cost

The same 10 m column of 1 440 vertices, skinned as each row says, host CPU, release, 25
interleaved rounds each keeping its best (the machine was shared, load ~40, so read the ratios,
not the microseconds). `cargo test --release -p trino-asset-pipeline --test skeleton_tier_bench --
--ignored --nocapture`. Pose is one `Mesh::pose` of the clip; draw is one `tessellate` call (CPU
T&L: pose, skin, light, project every vertex), which is what the Web and the PC's rejected draws
pay:

| the column | pose | draw (CPU T&L) |
|---|---|---|
| 32 joints, 2 weights (the console tier) | 6.17 us | 336.7 us |
| 32 joints, 4 weights | 6.22 us (+1%) | 393.7 us (+17%) |
| 65 joints, rigid | 12.41 us (+101%) | 326.5 us (-3%) |
| 65 joints, 2 weights | 13.16 us (+113%) | 349.7 us (+4%) |
| **65 joints, 4 weights (the new tier)** | **12.02 us (+95%)** | **400.4 us (+19%)** |

So a joint costs the pose about 0.2 us (the pose is linear in the joints) and the third and
fourth weights add about 15% to a draw whose every vertex blends four joints (the worst case:
a real rig blends only around its joints). Against the same model reduced to 32 joints and two
weights, the tier costs 6 us of pose and ~60 us of draw on a 1 440-vertex mesh, and none of it on
a mesh that does not ask for it. On the GPU the vertex stage does the same sum in registers; the
extra cost is the joint upload (48 bytes a joint a draw, 3.1 KB for the 65-joint column) and two
more matrix reads per vertex. The oracle test measures the GPU against the CPU: mean 0.000/255
(max 1), 0.000% of pixels over 8/255, five draws on the GPU path. No GPU timing was taken: the
test machine's GPU time is not the PC's.

### 8. The N64 and the 3DS

The N64 and the 3DS do not get this tier, and the build keeps them as they were. Four weights
are 6 bytes a vertex (`SKEL` holds 1 for the first joint, so the ROM and RAM of a skinned vertex
go from 1 to 7 bytes against 3 for `SKW2`), they are four joint transforms per vertex instead of
two on a CPU that does the T&L of every draw the RSP does not take, and 128 joints are 6 KB of
skinning matrices a pose against 1.5 KB. None of that is compiled into a console binary: the
wide skin, the wide masks and the larger arrays are behind the build's `POSE_JOINTS` and
`has_wide_skin()` (a constant `false` there). The RSP path never takes a skeleton with more
than 32 joints (`rsp_rigid_check` rejects it as `RspReject::Skinned`, as it rejected every
blended skin before). The N64 job's memory headroom, before and after, is in the PR.

## Consequences

- A rig of 55 to 65 joints with four weights bakes and plays on the PC and the Web from the
  same glTF, with the same graph, the same layers and the same masks.
- A project that wants one asset everywhere keeps a rig of at most 32 joints and writes
  `smooth4`: the PC and the Web get four weights, the consoles their two strongest.
- A project that wants the big rig on the PC and a reduced one on a console writes two
  `[models.*]` entries and a scene variant (ADR 0009); the console's bake of the big one is
  an error until it says `platforms = ["pc", "web"]`.
- `JointMask.0` and `MAX_JOINTS` in game code are the two source-level changes; the
  `animation` skill and AGENTS.md's Pitfalls say so.
- `GAME_API_VERSION` stays 5: no export's signature changes, and a core change restarts a hot-reloading host
  anyway (`Renderer::pose_joints` takes a slice, `Caps` has two more fields).
- TMDL and TANG stay forward compatible: an older reader skips `SKW4`, and refuses a `TANG`
  of a version it does not know, as it always did.

## Not done

- A skeleton past 32 joints on the consoles, with any weights: no.
- More than 128 joints, or more than four weights (glTF's `JOINTS_1`/`WEIGHTS_1` are not read:
  only the four of `JOINTS_0` / `WEIGHTS_0`, renormalized, as `smooth` renormalizes its two).
- Dual-quaternion skinning, morph targets: unchanged, out of scope.
- A GPU skeleton for the 3DS or N64 profiles of the PC's strict mode beyond the `Caps`
  check: those profiles refuse the model, they do not draw it.
