# ADR 0057: Model markers, per-joint bounds and a posed joint's world matrix

Status: accepted (December 2026). Issue #180. TMDL gains two optional sections, `MRKR` and
`JBND`; no section changes and TMDL has no version number to bump, so an old reader skips
them and an old blob stays valid. The number of this ADR may change if another PR takes it
first. `SKW4` (ADR 0055) landed in between: the sections are independent, they share only the
parser's match in `Mesh::from_tmdl`, and a console build refuses `SKW4` but reads `MRKR` and
`JBND`.

## Context

Three things a game that throws, holds or hits things on an animated model needs were
missing:

1. **Where a hand is.** The glTF empties that artists place for hand sockets, hinge points
   and pins were dropped by the bake: a thrown object had no start position except one the
   game measured by hand.
2. **How big a part is.** A hit test against "the head", or a test that asks whether the
   head is inside the frame, had only the whole model's sphere.
3. **A posed joint's matrix from outside the renderer.** `Mesh::pose_world` existed, but
   a game never holds a `Mesh`: it holds a `ModelId`, and the pose of a draw depends on the
   renderer's pose table and foot IK.

## Decisions

### 1. `MRKR`: named empties, parented to a joint

```
MRKR: u32 count, then per marker
      u8 joint (0xFF: none), u8 name_len, name (UTF-8), 12 f32 (row-major 3x4 local matrix)
```

A marker is a glTF node of the default scene that has a name and no mesh, no camera and no
mesh anywhere below it. When the file has a skin, it must also not be a joint and have no
joint below it (the exporter's armature object is an empty that holds the bones: it is not a
marker). It follows its nearest joint ancestor with the matrix it has in that joint's space
at the rest pose (`inverse(world(joint)) * world(marker)`); one under no joint keeps its
model-space matrix. In a node-animated file (no skin, every node is a joint) an empty is a
joint itself, and the marker names it with the identity as its local matrix.

Limits: at most 64 markers, names of at most 63 bytes, unique names (the bake fails naming
the duplicate), a joint that exists. The parser rejects a malformed section (`BadSection`),
like every other. Cameras are skipped; lights are not recognised (the `gltf` crate's
`KHR_lights_punctual` feature is off), so a light node that is exported is baked as an empty
and the artist drops it from the export. Animated empties are not tracked: a marker keeps
its rest-pose matrix in its joint's space, which is what a socket is.

`mirror_x` conjugates the local matrix by `S = diag(-1, 1, 1)` (`S * M * S`, exactly what the
joints' rest transforms and inverse binds get), so a marker lands where Blender shows it.

Cost: 2 bytes, the name and 48 bytes a marker. A model without empties has no section: it
bakes byte for byte as before. The N64's budget is untouched for them.

### 2. `JBND`: a box per joint, opt-in

```
JBND: u32 count, then per joint that owns vertices
      u8 joint, f32*3 min, f32*3 max   (in the joint's space, at the bind pose)
```

The box of the vertices a joint owns (its heaviest-weight ones, as in rigid skinning),
`inverse_bind * position`. It is **opt-in** (`[models.*] joint_bounds = true`,
`ModelOptions::joint_bounds`): 25 bytes a joint is little, but it would change every
skinned model that already ships, and a model nobody hit-tests has no use for it.
Asking for it on a model with no skeleton is a bake error that says so. A box moves with
its joint (`Mesh::joint_bounds(j)` is in the joint's space; the joint's world matrix puts it
in the world), and is exact at the bind pose and for rigid joints. A smooth-skinned vertex
counts for its heaviest joint only, so a box under smooth skinning is the part's core, not a
conservative bound.

### 3. The world matrix of a posed joint or marker, for game code and tests

`Mesh` (the parsed blob) gets `markers()`, `marker(name)`, `marker_count()`,
`joint_bounds(j)`, `joint_world(j, anim, model)` and `marker_world(name, anim, model)`:
`model` times the joint's `pose_world` matrix (times the marker's local matrix).

A game holds a `ModelId`, so `Renderer` gets what the game can call:

- `inspect_model(model, &mut |mesh| ..) -> bool`: the one method a backend implements
  (three lines: the backend's own `Mesh::from_layout(..).with_markers(blob)`). `false` is the
  default: a stub backend, or a model that is not loaded. `MeshLayout` holds no span for the
  two sections: a layout is kept per model and per memo slot on a console, where #216 took a
  field out to save heap, so `with_markers` walks the section chain after the vertex and index
  arrays when a query asks (a few 8-byte headers) and `from_layout` leaves them empty. The
  layout costs the console nothing for this feature.
- `joint_world(model, joint, anim, &matrix)`, `marker_world(model, name, anim, &matrix)` and
  `joint_bounds(model, joint)`, provided on top of `inspect_model` and `pose_joints`.

`matrix` is the model matrix of the draw: `Transform3::matrix()` for `draw_model`, the matrix
itself for `draw_model_matrix`. `anim` is `ModelParams::anim`. The answer comes from the
very pose `pose_joints` reports (the renderer's layered pose table, foot IK), so it is the
matrix the draw uses, not a second implementation of it. It reads no GPU state: a headless
run (`TRINO_HEADLESS`) and a test through `PcRenderer::new_headless` get it too.

## What is not here

- A joint by **name**: TMDL keeps no joint names, only the markers' (an empty at a joint
  gives the name that matters to a game). The names of the joints are a tool's (`model
  inspect`).
- Marker data in scene RON / TSCN: a game asks the renderer by the model's id.
- Skinned (non-rigid) bounds per joint, and animated empties.

## Consequences

- `cargo xtask model inspect` lists markers (joint, position at rest) and, with
  `joint_bounds`, the box of every joint. `--joint-bounds` asks for the boxes on a file.
- `docs/TESTING.md` gains rows for `MRKR`, `JBND` and the four `Renderer` methods.
- A feature that needs the posed matrix of a bone for something else (an attach point that
  follows a hand) has it: `Renderer::marker_world` is the attach point of a prop.
- The base N64 pays for the code, not for the data. Linked with `--gc-sections`, the parser, the
  marker walk and the three provided `Renderer` queries came to +14.4 KB of text on the first
  cut (`marker_world` re-deriving the pose a second time, every helper optimized for speed).
  The queries are now `optimize(size)` on the consoles and `marker_world` goes through
  `joint_world`; `MeshLayout` keeps no span for the sections (see `with_markers`). Against
  `main` with the ribbons (ADR 0058) the image is +8.0 KB of text and +0.4 KB of read-only
  data. The base memo is the lever the audio, the surface layers and the ribbons pulled
  (`MEMO_SLOTS_BASE`, 536 slots since the ribbons); the markers did not need another trim on
  top of it. In the CI self-test of the base console, before the ribbons: top free block
  50 168 bytes on `main` (49 016 with the skeleton tier), 40 744 with the first cut (the
  palette meshes' 10 KB allocation failed), 46 216 with the size-optimized queries at 552
  slots (a 45 968-byte allocation failed) and 51 720 at 536 slots. The Expansion Pak tier is
  not touched.
