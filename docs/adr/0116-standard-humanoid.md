# ADR 0116: a standard humanoid skeleton, and clips that go between bodies

Status: accepted (December 2026, GitHub #395). Implemented in `crates/asset-pipeline/src/humanoid.skeleton.ron`,
`trino-asset-pipeline` (`humanoid.rs`, `humanoid_fit.rs`), `tools/blender/rig_tools.py`,
`tools/blender/humanoid_clips.py` and `cargo xtask anim fit`.

## Context

Every character of the engine has a skeleton of its own: the strider's `thigh_l`, Solid Eleven's
parts, castle64's five. A clip or a layer mask made for one says nothing to another, and each new
character starts by naming joints, painting weights and animating a walk again.

## Decisions

### 1. The names are VRM 1.0's, in one text file

`crates/asset-pipeline/src/humanoid.skeleton.ron` has 55 joints: 22 of the body (15 required), 30 of the fingers,
3 of the face. For each: its parent, where it rests on `body_tools.py`'s adult, its axes and its
limits in degrees. A joint's own +Y runs along the bone and **+X bends it the way it bends** (knee
back, elbow forward, fingers into the palm), so a table of angles reads the same on every limb.
Joints beyond those take a prefix: `twist_`, `help_`, `hair_`, `cloth_`, `face_`.

VRM's names have a published list, exporters that write them, and no side at the end of the name to
argue about. Nothing in the engine requires them: they are what makes clips and masks common.

The file is for tools and stands beside the code that reads it: a library that compiled in a file of
the engine's `assets/` would not build for a project whose engine comes from git without them. It is baked into no target, and a model that does not use the names bakes the
bytes it did.

### 2. Three tiers of one skeleton

| Tier | For | Joints | Weights a vertex | Swallows |
|---|---|---|---|---|
| `full` | PC, Web | ≤ 128 (54 used, 66 with helpers) | 4 | nothing |
| `low` | 3DS | ≤ 32 (22) | 2 | fingers, face, twists and helpers |
| `parts` | N64 | ≤ 32 (16) | 1, rigid pieces | also upper chest, neck, shoulders and toes |

A swallowed joint's vertices go to the joint that took it. The names left are the same, so a mask
such as `"chest/*"` holds on the three.

The weights come from a rule (`weights_by_rule`): where a vertex is along the bones and around the
joints, never "automatic weights", whose result moves with the mesh. The same body gives the same
weights, and the right side is the left one's mirror. `weights_report` lists what a rig must not
have: a vertex without weight, a sum off 1, more influences than the tier takes, a vertex pulled by
the other side, sides that differ.

### 3. A clip is a table of angles, and the feet are solved

`humanoid_clips.py` writes walk, run, idle and wave from tables: degrees by phase for the trunk, the
arms and the fingers, and a gait for the feet in shares of the leg. Two-bone IK puts each ankle
where the gait says, and the hips sink just as much as the legs need. So one table fits an adult and
a child, and a planted foot moves back at the clip's stride speed instead of sliding.

A smaller tier takes the full one's clip (`transfer_action`): each kept joint turns as it did in the
model's space, so what a swallowed joint added is not lost. A foot that lost its toes rolls over
their tip.

### 4. Between two files: `anim fit`, and nothing at run time

`cargo xtask anim fit walk --from <a> --to <b>` writes into a copy of `b`'s file the clip of `a`:

- each joint takes the source's turn from its rest **in the model's space**, so the two rigs may have
  other axes, another armature or other joints in between;
- the hips' way is scaled by the length of the legs;
- heel, ball and toe tip follow the source's path to scale, by two-bone IK; the hips sink, never
  more than the legs need;
- what the clip already did wrong it still does, to scale: a source that slides gives a clip that
  slides. The command prints the slide of both, in the measure of `model inspect --anim`, and how far
  the foot drifts over the whole step, which that measure (a frame at a time) does not see.

It refuses a file that has not the 15 required joints and names the ones it lacks. It warns when a
limb rests more than 10° away from the source's (arms down against arms out).

Retargeting while the game runs was rejected: it costs every frame on the consoles, and its result
can't be looked at before it ships. The clip written is an ordinary one.

## Results

Adult and child of `body_tools.py`, 30 fps, the engine's own measure
(`xtask/tests/blender_rig.rs` holds each below 1 cm):

| Walk | Speed | Slide a frame | Slide a step |
|---|---|---|---|
| adult, `full` / `low` / `parts` | 0.99 m/s | 0.48 / 0.48 / 0.44 cm | 0.72 / 0.73 / 0.82 cm |
| child, `full` / `low` / `parts` | 0.60 m/s | 0.29 / 0.29 / 0.25 cm | 0.44 / 0.45 / 0.66 cm |
| the adult's, fitted to the child's `low` | 0.60 m/s | 0.29 cm | 0.44 cm |

The adult's walk on the three tiers, `full`, `low` and `parts` from the top (`rig_test.py` draws it):

![One walk on three tiers](../art/humanoid-walk.png)

One graph with a layer masked `"chest/*"` plays on both builds on each tier: the legs keep the walk,
the arm waves.

## Consequences

- `cargo xtask model inspect` says `humanoid: yes, 22 of 22, fingers 30 of 30`, or what is missing,
  for a skeleton with `hips` and `spine` or any of the names. An older rig that happens to share one
  (the strider's `hips` and `head`) gets a "no" and its list.
- The existing characters keep their skeletons.
- Bends are clean at everyday angles. An arm raised past 80° bulges under the armpit and a hip bent
  90° folds sharply at the groin; the `help_` joints are the place to correct that.
- Four legs, wings and tails have no standard here: the `animation` skill suggests names.
