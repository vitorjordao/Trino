# ADR 0059: Submeshes — several materials per model, TMDL `SUBM`

Status: accepted (December 2026). Issue #177. Format changes: TMDL gains the optional `SUBM`
section (no version field: unknown tags are skipped, ADR 0005), scene RON and prefab RON gain
the optional `ModelComponent.materials` (no RON version bump: the field is defaulted and
skipped when empty), TSCN v12 (written only for a scene that has per-submesh materials).
Documentation in `docs/ASSETS.md` (the formats), the `add-asset`, `scene-authoring` and
`engine-feature` skills and `docs/unity/MIGRATING.md`.

## Context

A model is one batch: one texture, one set of surface parameters (`ModelParams`), one draw.
The glTF bake merged every primitive of every material into that one batch, and a model that
wanted two textures (a house with a brick wall and a tile roof) had to be two models, placed
and animated twice. Engines that import models from an authoring tool (Unity, Godot, Blender)
give a mesh a list of materials, one per submesh; the Unity importer (#173) needs the same
shape to carry such a mesh over without splitting it.

Every target already draws one batch per `draw_model*` call and per texture. What was missing
was a *name* for the parts of one model, so that one call site can say "this part with this
surface".

## Decisions

### 1. A `SUBM` section: index ranges of the one mesh

A model with two or more materials carries a `SUBM` section after `BNDS`:

```
u32 count            1 to 8 (MAX_SUBMESHES)
count x 36 bytes:
  u32 first_index    into the model's indices; a multiple of 3
  u32 index_count    a multiple of 3, at least 3
  u32 texture        a sprite handle; 0 = the model's own (`TXID`, or none)
  u32 material       the glTF material index; u32::MAX (NO_MATERIAL) = the default material
  u32 flags          bit 0: every vertex the range uses is opaque
  f32 cx, cy, cz, radius   bounding sphere of the range, over every animation frame
```

The vertices stay **shared and whole**: a submesh is a narrowed index span of the same vertex
arrays, so nothing is copied, a skeleton and its clips and the per-vertex data (`TXUV`, `SLOT`,
`SKW2`) are the model's, and a vertex on the seam of two materials is stored once.
`Mesh::with_submesh(sel)` is that narrowing (indices, `index_count`, default texture, bounds
and opacity; the rest of the mesh is the whole mesh's, conservative).

The ranges are ordered by ascending glTF material index (the default material last), one range
per material even when its primitives were in different nodes, disjoint and ascending in the
index array. `Mesh::from_tmdl` validates all of it (count, whole triangles, ascending,
disjoint, in bounds, a finite sphere, and that the opacity bit equals what the colors say) and
answers `MeshError::BadSection` otherwise, like every other section. `Mesh::layout` and
`Mesh::from_layout` carry the span, so a backend that keeps a mesh registered pays the parse
once.

**Written only for two or more materials, and only when the manifest asks (2).** A model with
no `SUBM` is one submesh, the whole mesh. A model baked without the option is byte for byte
the blob it was (`crates/asset-pipeline/tests/submeshes.rs::without_the_option_the_model_bakes_as_one_batch_byte_for_byte`).

**No version bump.** TMDL has no version field; the format's rule (ADR 0005, the
`engine-feature` skill) is that a feature adds a tag and readers skip tags they do not know.
An older reader draws the model as one batch (it ignores `SUBM`): the ranges are a view over
data it already has, which is also why the vertices are not split per material.

### 2. The bake: opt-in per model, a texture per material

```toml
[models.house]
file = "models/house.gltf"
submeshes = true
textures = { wall = "sprites/brick", "#1" = "sprites/tile", "#default" = "sprites/plain" }
```

`submeshes = true` keeps each glTF material as its own range. The default (`false`) keeps every
model as it was baked. `textures` maps a material, by **name**, by **`#<index>`** or the
material a primitive without one gets (`#default`), to a sprite of the manifest
(`sprites/<name>`): that range's baked texture. A material not named takes the model's
`texture` (as before), else its vertex colors. `textures` without `submeshes = true` and a
texture that is not a manifest sprite are manifest errors (`Manifest::load`). More than 8
materials is a bake error that says so (merge materials, or split the model): the limit keeps
the table keys (`u8`), the resident GPU streams and the RSP copies bounded.

With one material used the bake writes no section, and that material's texture is the model's
`TXID`: a single-material glTF is the model it always was, however its manifest entry is
written.

`cargo xtask model inspect` lists the ranges (`--json` has a `submeshes` array): triangles, the
glTF material index and name, the baked texture, whether the range is opaque (RSP-eligible),
and its bounding radius.

### 3. The draw API: `ModelParams::submesh` and `Renderer::draw_model_submeshes`

`ModelParams` gains `submesh: u8`: **0 draws the whole model** (a model with ranges: one batch
per range, each with its baked texture), `n >= 1` draws range `n - 1` alone. A model without
ranges is one submesh: 0 and 1 draw all of it, 2 and up draw nothing. `ModelParams::only_submesh(i)`
sets it from a 0-based index (saturating).

That is enough for every call that already exists: `draw_model`, `draw_model_matrix`,
`draw_mesh`, `draw_model_instances` and the scene's draws all take `ModelParams`, so each draws
a model whole or a range of it with no new function. A backend honours `submesh` in its draw
path; the model is registered once.

For one material per range there is one new trait method:

```rust
fn draw_model_submeshes(&mut self, model: ModelId, matrix: &Mat34, material: Material,
                        params: &ModelParams, surfaces: &[SubmeshSurface]);
```

`SubmeshSurface` is the part of `ModelParams` a *material* sets: `tint`, `emissive`, `shading`,
`double_sided`, `texture`, `gloss`, `filter`, `detail`, `blend`. Entry `i` is drawn over
`params` as range `i` (`SubmeshSurface::over`); the pose, palette, water, layers and shadow stay the
call's. The provided implementation is a loop of `draw_model_matrix` calls, so every backend
has it; a backend overrides it only to go faster (none does: it is the loop the consoles need
and the PC's per-range cost is the call itself). Rules:

- **One entry per submesh.** A submesh with no entry is not drawn, an entry with no submesh
  draws nothing (a range past the model's count selects no triangles, never a second copy of
  the mesh). No entries is one plain draw of the whole model.
- **The shadow is the whole model's, cast once.** The first batch keeps `params.shadow`, the
  others draw with `ShadowCast::None`, and every backend's whole-model draw does the same
  (`draw_model_matrix` with `submesh == 0` on a ranged model casts, then draws each range).
- A **water** surface is a whole model's: a material's `water` is ignored on a range, and a
  `ModelParams::water` on a ranged model's whole draw takes each range through the water path.

### 4. Platforms

Every platform has the path; none refuses. The batch is one *range*, and each platform's cost
of it is its normal cost of a draw:

| platform | what a ranged model is | what it costs |
|---|---|---|
| PC native, GPU T&L | one resident GPU stream per range (`gpu_tnl::mesh_key(model, slot)`), one draw each, the range's own texture | the model's vertices are uploaded per range (a vertex on a seam twice); no CPU work |
| PC native, CPU T&L (`TRINO_PC_TNL=cpu`) and the Web's fallback | `tessellate_with` over the narrowed mesh, per range | the same triangles as the whole model, in two batches |
| Web | as the PC; WebGL2 has the same per-range streams | one instanced call per range for `draw_model_instances` |
| 3DS | one GPU mesh copy per range (`gpu_meshes[(model, slot)]`), each with only the vertices it uses, one draw each | ROM/RAM: the model's vertices, plus the seams'; a CPU draw (a rejected one) uses the narrowed mesh |
| N64 | one RSP copy per range (`rsp_meshes[(model, slot)]`, `rsp::build` over the range), memoized per range (`MemoKey` carries the range) | same triangles; vertices on a seam are in both copies; **no** whole copy, no rigid copy, no RSP water copy: a ranged model's water takes the CPU path, one range at a time |

`FrameStats::models` counts a batch per range (a two-material model is two
`models`), which is what `scene budget` counts too (5). The instanced draw is one instanced
call per range on the PC and the Web (`draw_model_instances` of a ranged model: copies x ranges
vertices, ranges calls), a loop of draws on the consoles; same pictures everywhere
(`platform-pc/tests/submeshes.rs::instances_draw_every_submesh`).

A model with ranges that is **skinned or animated** draws each range under the same pose; an N64
ranged model never takes the rigid-part path (it needs the whole mesh's per-joint split).

### 5. Scenes: `ModelComponent.materials`

```ron
model: Some((
    path: "models/house",
    materials: ["materials/wall", "materials/roof"],
)),
```

Entry `i` is a material file for range `i`; `""` keeps `material` (or the default surface) for
that range. The entity's `tint` multiplies each. Empty (the usual) draws the model whole with
`material` as before. It works on scene entities and on prefab parts (and through overrides,
since a prefab part's `ModelComponent` is a `ModelComponent`). Platform variants swap `model`
and `material`, not the list.

`resolve` makes `DrawItem::surfaces` (one `SubmeshSurface` per entry; at most 8, an unknown
material is a warning and the default surface). It is drawn through `draw_model_submeshes` for
the node's own model (a LOD level is another model and draws whole). `scene budget` counts a
draw per range, with each range's own RSP/GPU plan and the Web's call groups; `scene check` and
the bake report an unknown material.

The baked forms carry it two ways, byte for byte the same:

- **`SceneNode::surfaces`**, a thin `Option<&'static [u8; NODE_SURFACES_BYTES]>` like `access`:
  a block of one count byte and up to 8 records of 20 bytes (flags, gloss, filter, detail scale,
  tint, emissive, texture, detail sprite; `node_surfaces` builds it in a `const fn`,
  `SubmeshSurfaces::decode` reads it). The exported Rust writes
  `surfaces: Some(&node_surfaces(&[SubmeshSurface { .. }, ..]))`, `None` for most nodes.
- **TSCN v12**, written only for a scene that has such a node. The environment grows by 8 bytes
  (the surfaces section's offset and length, after the props pointer, which a v12 blob always
  has, 0 when it has no props); the section is `u32 count`, `count` node indices ascending, then
  `count` blocks. The writer picks the lowest version that holds the scene (the ladder of ADR
  0053): without per-submesh materials the blob is the v9, v10 or v11 it was, byte for byte
  (`submesh_materials.rs::no_materials_no_new_bytes`, `no_props_golden.rs`, `tscn_ladder.rs`).
  Readers of this version take v8 to v12 (v13 came with ADR 0065). Like props, `parse` does not look at the
  section: a damaged pointer or section answers no surfaces and
  `BakedScene::validate_surfaces` / `TscnView::validate_surfaces` (`SceneError::BadSurfaces`)
  say what is wrong, so a console ROM that never calls it links none of the validator; the
  fuzz target and the tools do.

### 6. What it costs, and what it does not

- **A model without `SUBM`** pays nothing at the draw sites beyond one byte compare of
  `params.submesh`; its GPU/RSP/3DS resident copies are the ones it had. `perf_budget`'s counters
  and every golden bake are unchanged; the exported Rust text of a scene gains `submesh: 0` in each
  node's params and `surfaces: None` on each node (`no_props_golden.rs` strips them to compare
  with the text `main` wrote).
- **`ModelParams` went from 136 to 140 bytes** (144 today, with ADR 0066's scroll and flags): the selection is one byte and the struct was exactly
  full, so three bytes of padding come with it. **`SceneNode` is 400 bytes on a 64-bit host (was
  384)**: the thin `surfaces` pointer (a console's 4) and the params' extra word. The size
  pin (`tests/props.rs::scene_node_and_entity_have_the_sizes_the_adrs_list`) moved with them, and an
  `Entity` (which holds one `ModelParams`) is 352 on x86-64, was 344 (ADR 0049's table). A game that keeps one `ModelParams` per entity on the N64 pays 4 bytes each.
- **N64 memory**: a ranged model's RSP copies together hold its vertices once plus the seams'
  (each range's copy has only the vertices it uses), and no whole copy; the memo is one entry
  per range per placement. A model with ranges and few materials costs about what the model did.
  The submesh code itself is not free on the base 4 MB N64: the castle64 image grew 7.3 KB
  (code +6.0 KB, data +1.3 KB, the 8 bytes `SceneNode` and `ModelParams` gained per baked node),
  measured on the linked ELF of CI against `main`. The per-submesh RSP copies live in a short
  `Vec` beside the existing `BTreeMap<u32, RspMesh>` (a second map keyed by `(model, slot)` was a
  second instantiation of the map's code, 9 KB), and the cold paths are size-optimized. The
  self-test's heap on the base tier (no Expansion Pak) has so little headroom that this still
  tipped it (the top free block went from 50 168 to 45 832 bytes before the palette meshes,
  whose allocation then failed), so, as for the audio and the surface layers (ADR 0047), the base
  tier's memo went 568 → 544 slots (`MEMO_SLOTS_BASE`, six sets of four, 7.5 KB) and then 528 (four
  more sets, 5 KB). The gated scenes draw at most ~100 models a frame. The self-test's palette step
  runs on the last free block, so it also stopped building the vectors it does not register
  (the doubled grid's indices and the triangle) and builds its slotted blobs in one allocation of
  their size (a growing `Vec` held 16 KB for a 10 KB blob; trimming it afterwards let small
  allocations pin the step's blocks and lost 21 KB of the top block). CI's base tier now ends the
  step with its top block whole (57 608 bytes, `main` 50 168; the largest later request is
  46 488). With the Expansion Pak nothing changes (the memo keeps its
  size and the heap is 6 MB).

  **The model markers (ADR 0057) took the next step, not the submeshes.** Merged together, the
  base tier failed again at the same allocation, and the growth came from the markers' code
  (+13.6 KB of linked text and data between the two CI images), not from the submeshes. Measured
  on CI, base tier, memo 528 slots:

  | Image | Linked text / data | Heap total | Top block before the palette meshes | Lowest in the palette step | Result |
  |---|---|---|---|---|---|
  | submeshes + ribbons (`0d4a03ba`) | 1 750 328 / 231 452 | 2 134 256 | 62 824 | 19 208 | pass |
  | + model markers (`93450027`) | 1 763 896 / 232 740 | 2 119 408 | 47 976 | 4 360 | fail: a 10 168-byte allocation |

  So the base memo went 528 → 496 slots (`MEMO_SLOTS_BASE`, 124 sets of four, 32 slots of
  308 bytes, ~9.9 KB), which puts the top block back at about 58 KB before the palette meshes,
  against the 46 488 bytes the next step asks for. The set count only has to be a multiple of
  the four ways (`set_of` takes `slots.len() / WAYS` and a multiply-shift into that count, no
  mask); 124 is. The self-test prints no memo hit rate, only per-scene frame times
  (`TRINO_PERF_SCENE`); the base tier's before and after are in the pull request.
- **The 8-submesh limit** is a bake error, not a silent merge.

### 7. Not done, and why

- **Per-vertex material attributes** (a material per triangle without index order): ranges are
  index spans, which is what glTF primitives are.
- **Submeshes of an N64 rigid-skinned part path** (`rsp_rigid`): the rigid path splits the
  whole mesh per joint; a ranged model draws through the ordinary RSP path under its pose.
- **Per-range shadow casters, per-range LOD**: the shadow is the model's, a LOD level is a
  model.

## Alternatives considered

- **Split the model at bake time into N models** (`house#0`, `house#1`): no format change, but a
  skeleton, clips and the seam vertices would be copied N times, a draw site would have to know
  the names, and the scene could not say "the house" once. Rejected.
- **A per-triangle material index**: costs a byte per triangle on every model, to answer a
  question only ranged models ask; ranges cost 36 bytes per material and nothing elsewhere.
- **A `SceneNode` field with the decoded surfaces**: a fat pointer on every node (8 bytes on the
  N64); the raw block borrowed from the blob serves both the baked scene and the export.
- **A new `Renderer` method per draw kind** (`draw_mesh_submeshes`, instanced ...): the
  `ModelParams::submesh` byte covers each of them with no new method; only the
  one-material-per-range convenience is a method.

## Consequences

- Every backend's draw path honours `ModelParams::submesh`; a new backend gets the loop by
  default, and the `engine-feature` skill's list of per-backend decisions has the item.
- `docs/TESTING.md` has rows for `TMDL SUBM` and `Renderer::draw_model_submeshes`.
- A Unity-style importer maps a mesh's material slots to `materials: [...]` in order and the
  mesh's submeshes to `submeshes = true` in the manifest (`docs/unity/MIGRATING.md`).
