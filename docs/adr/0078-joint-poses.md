# ADR 0078: Poses the game gives as joint matrices

Status: accepted (December 2026, #179 item 2): the PC and the Web. The consoles refuse such a pose.

## Context

A pose came from a clip, a graph, layers of clips or foot IK. A game that moves its bones from code
(a boss with no clip, squash and stretch, a solver of its own, a pose blended elsewhere) had two
ways out, both on the CPU: one model per rigid part, or skinning every vertex itself and sending
the result with `draw_mesh` (ADR 0042) each frame.

The renderer already poses a skinned model from a block of joint matrices: `Mesh::pose` fills it
from the clip and the GPU does the rest. What was missing is the game filling it.

## Decisions

### 1. An answer that goes where a clip goes

`Renderer::push_joint_pose(model, &[Mat34], bounds) -> Option<AnimRef>`, the shape #179 asks for,
and not a draw call of its own. The answer goes in `ModelParams::anim`, so every draw takes it:
whole, by submesh with a surface each, instanced. The sun's shadow, the lamps, the linear light,
the surface layers, the gloss, the markers (`marker_world`) and `pose_joints` follow without a line
of their own, because each already poses its mesh by `ModelParams::anim`. A `draw_model_joints`
would have needed a twin per kind of draw.

The slot is `AnimRef::pose`, whose upper half (`AnimRef::JOINTS` up) now names this table. No type
of the core grew: `ModelParams` and `AnimRef` keep their sizes.

The table lives for one frame, like `push_pose`'s. An answer kept for a later frame, or put on
another model, draws the rest pose and is reported once per model on stderr. An entry knows its
model, and the answer carries its frame's mark: the slot alone would name whatever pose sits there
now, which with twenty enemies of one model is another enemy's. The mark goes in the clip of
`AnimRef::over`, which nothing reads at weight 0; it is written and checked in the PC and Web
renderer only (`renderer/joints.rs`).

### 2. The matrices say where each joint is

One model-space matrix per joint, in the model's joint order: what `pose_joints` returns for a
clip. The engine applies the inverse bind. A game that has palette matrices already multiplied by
the inverse bind gives `palette · bind`. Any affine matrix is accepted, a flattened axis included;
where a joint stretches unevenly or shears, the normals go along the inverse transpose (ADR 0081).

A joint that mirrors (one or three negative scales) is accepted too, and ADR 0081 §2 decides its
faces: a draw has one winding, the majority of its joints'. A body mirrored whole shows the faces it
has, by its joints, by the draw's matrix, and as it was under both. A rig with one mirrored limb
still shows that limb inside out: bake that limb mirrored, or draw the pose with
`double_sided: true`.

### 3. The bounds follow the pose

The baked sphere bounds the bind pose and the clips, and a pose from code may leave it. `bounds` is
a model-space box from the caller. Without it the engine takes one from the joints: once per model
it walks the vertices for the box each joint moves, in the joint's space, and per pose it moves
those boxes. A skinned vertex lies between the places its joints would put it, so it is never
outside. The cost per pose is one box per joint, not one per vertex.

A box that is too small makes the model vanish at the edge of the view: the caller's contract, as
with any bounds.

### 4. Refused whole

`None`, with nothing kept, when the model is not loaded or has no skeleton, the count is not the
model's, a number is NaN or infinite (or so big that the bounds overflow), or the target takes no
such pose. A game that ignores the answer and draws with `anim: None` gets the bind pose, whole.
The check is at the call, so no draw path has to validate a matrix.

### 5. The model is a baked one

The skeleton and the weights come from a model baked as always (`skinning = "smooth4"`, up to 128
joints; clips are optional), or from any TMDL handed to `PcRenderer::upload_mesh`. A second way to
register a skinned mesh at run time would be a new vertex format in the core and a new path in the
renderer, for what `trino_asset_pipeline`'s encoder already writes.

### 6. The consoles

The trait's default answers `None`, and what the core adds (`Mesh::with_joints`, the bounds) is
compiled out of a console build: the base N64 has under 7 KB to spare. Measured on the self-test
ROM: the refusal is 64 bytes of `.text` (the N64 renderer's copy of the default, 16, and its vtable
entry, 48) and the outline's pose 96, all outside the block of hot code the ROM keeps together for
the I-cache, which stays at 16 296 of 16 384 bytes. The PC's console profiles answer `None` too. For
the same reason the consoles' self-test has no step for it: the PC tests
(`crates/platform-pc/tests/joint_poses.rs`) hold both T&L paths of the renderer the Web shares. The
rigid path #179 asks for there is open, with its items 1 and 3.

## Cost

`cargo test --release -p trino-platform-pc --test dynamic_mesh_bench -- --ignored --nocapture`: 20
characters of 3 000 vertices (5 900 triangles, 64 joints, four weights) on a desktop shared with
other work, so read the ratio.

Main thread per frame, draws plus the rest of the frame (a Radeon RX 7800 XT):

| | CPU skin + `draw_mesh` | joints |
|---|---|---|
| GPU path | 3.2 ms | 0.13 ms |
| GPU path, sun shadow | 4.1 ms | 1.9 ms |
| CPU path | 7.9 ms | 5.4 ms |
| CPU path, sun shadow | 8.7 ms | 7.1 ms |

The left column already has ADR 0042 §5; the pose itself is worked out beforehand in both. A box
from the caller saves about 0.01 ms for the twenty. What remains under a sun shadow is the shadow
map's: it still poses its casters' triangles on the CPU, for clips as for joints (each vertex once
now, not once per triangle corner).

## Limits

- `Outline::draw` rings a skinned model at rest: `Outline::draw_posed` takes the pose, and
  `access::draw_outlined` and the scenes' outlines pass the object's own, a clip's or matrices.
- The submeshes of one draw share the pose's sphere, so two translucent ranges of a posed model
  sort by the same depth.
- Each call copies its matrices: a crowd in one pose pushes once and draws instances.
