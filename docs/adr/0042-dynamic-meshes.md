# ADR 0042: Dynamic meshes — geometry the game rewrites every frame, drawn as a model

Status: accepted (November 2026). Implemented in `trino-core` (`dynamic_mesh`: `DynVertex`,
`DynamicMesh::{new, textured, check, bounds, tmdl_len, write_tmdl}`, `DynamicMeshError`,
`smooth_normals`, `MAX_DYNAMIC_VERTICES`, `MAX_DYNAMIC_INDICES`; `Renderer::draw_mesh` with a
default that draws nothing; `Caps::max_dynamic_vertices`; `FrameStats::{dynamic_meshes,
dynamic_rejected}`), `trino-render-wgpu` (`PcRenderer::draw_mesh`, its slots,
`GpuTnl::write_dynamic`, `PcRenderer::mesh_buffers_created`, the frame's limit) and
castle64's self-test (`dynamic mesh`).

## Context

A game whose surfaces follow its simulation had only baked models to draw them with. Bongo
Kart draws the water a wave pushes up a road, the wet asphalt it leaves and the floor that
opens under a moon road as many model pieces, each placed by its own matrix:

- a sheet of water in four strips along a curved, banked road shows a line where two strips
  meet (each follows its own plane of the road), and the wet asphalt dries in bands;
- the moon road's floor is thousands of instances of one unit triangle, one matrix each, with
  one flat color per triangle.

What they need is one mesh whose vertices the game writes every frame: continuous (vertices
shared between neighbouring strips, so no seam), with a color and an alpha per vertex (a
gradient that dries, foam at the front), drawn like a model (the lighting, fog,
translucency and water every model gets).

## Decisions

### 1. One immediate call over borrowed data

`Renderer::draw_mesh(&DynamicMesh, &Mat34, &ModelParams)`. A `DynamicMesh` borrows the
game's vertices (`DynVertex`: position, normal, color with alpha, UV) and `u16` indices for
the call; the game may rewrite its buffers right after. The parameters are a model's
(`ModelParams::anim` aside: a dynamic mesh has no skeleton).

- **Not a model the game re-uploads.** A buffer per model id would allow one content per
  frame (the GPU reads it when the frame is submitted), and the CPU path's jobs read the
  blob at the batch flush: the same id drawn twice in a frame with different vertices would
  draw the last one twice. An immediate call can't get that wrong.
- **Normals are the game's.** `smooth_normals` computes area-weighted vertex normals from
  the triangles (shared vertices, one normal: no seam in the light) for games that don't
  have better ones.
- **A default method that draws nothing.** No backend has to implement it, and no ABI
  changes (a new `Renderer` method with a default doesn't bump `GAME_API_VERSION`).

### 2. The model path, through a TMDL blob

`DynamicMesh::write_tmdl` writes the mesh as a TMDL blob (header, positions, normals,
colors, indices, `BNDS` from the vertices as the model bake computes it, and `TXUV`/`TXID`
when it has UVs), into a buffer the backend owns (the core has no allocator).
`Mesh::from_tmdl` reads it back as the mesh a baked model with these vertices is. The PC
renderer then draws it with `draw_model_matrix`, so a dynamic mesh is a model for every
path and pass: the GPU T&L and the CPU T&L (both, `TRINO_PC_TNL=cpu`), translucent draws
sorted with the batch (ADR 0016 §13), the lit per-pixel pipelines, water, shadows, fog, the
draw report and the stereo recording. Nothing in the T&L knows dynamic meshes exist.

- **Slots.** The k-th `draw_mesh` of a frame takes slot k: a model key of its own
  (`ModelId::from_path("trino/dynamic-mesh/k")`) whose GPU stream is rewritten in its buffer
  (`GpuTnl::write_dynamic`: reused while it fits, else replaced by one of the next power of
  two), or whose blob is rewritten in place (the `Vec` keeps its capacity; §5 says which). Each draw of a frame has its own slot, so a frame may draw any number of
  different dynamic meshes (up to 256, or what `set_dynamic_mesh_limit` was asked: ADR 0082), and nothing allocates once a
  slot has held a mesh that big (`mesh_buffers_created` stays put).
- **The GPU copy never lags.** Every draw the GPU path takes rewrites the slot's stream
  from the call's own vertices, whatever path the slot's last draw took.

### 3. Guards

`DynamicMesh::check` refuses a mesh before a byte is written: more vertices than the target
takes, more than 3 × 65 536 indices, a broken triangle, an index past the vertices, a NaN or
infinite position, normal or (read) UV. The renderer also refuses a non-finite matrix. A
refused draw draws nothing and is counted (`FrameStats::dynamic_rejected`); an empty mesh is
nothing to draw, not an error.

### 4. Tiers: the PC and the Web now, the consoles later

`Caps::max_dynamic_vertices` is 65 536 on the PC and the Web and 0 on the consoles (both
tiers), where the trait's default draws nothing. The PC's console profiles take the
consoles' caps: they draw none either (counted; strict mode panics with the reason), so
`n64_parity`/`n3ds_parity` and the editor's Game view keep showing what the console shows.

The consoles can draw them: a per-frame mesh is what their games did for water. The way in
is the CPU T&L the console profiles already run, with the blob in a buffer that lives until
the batch is drawn (the N64's RSP reads meshes by DMA after the call returns, and the 3DS
GPU path reads vertex buffers later too). That needs the N64 code-size and heap checks of a
T&L change, so it is a follow-up (BACKLOG).

### 5. The vertices go straight to whoever reads them (December 2026)

A game whose characters are posed by an animator of its own draws a crowd of dynamic meshes,
and the detour through the blob cost it milliseconds of its main thread: written as TMDL,
parsed back with every check, expanded to a stream, copied to the upload memory. What decides
a draw (path, pass, depth order, lights, culling) needs none of the vertices, only the counts,
the sphere, the texture and whether every color is opaque. So:

- `MeshLayout::without_vertices(&DynamicMesh)` is that much of a layout, over no bytes, and
  `draw_model_matrix` decides the draw with it, as for any model.
- **GPU path:** `GpuTnl::write_dynamic` writes the stream from the game's vertices into the
  queue's own upload memory (`write_buffer_with`), 64 triangles at a time: that memory may not
  be cached, so a chunk is built on the stack and copied whole. The blob is not made.
- **CPU path:** a draw that became a CPU T&L job writes the blob then: the job runs at the
  batch's flush, after the call returned, so it needs a copy. A planar shadow (a player's
  shadow level `Off`) reads vertices too and also makes it.
- **The shadow map** reads triangles at the frame's end. The cast keeps the vertices' world
  positions and the indices (`PcRenderer::map_own`), each vertex transformed once.
- A mesh without vertices never outlives its `draw_mesh` call in the mesh table.

A draw outside the view now writes nothing at all (its shadow aside).

A mesh that stays as it is from frame to frame says so, and is sent once: ADR 0095.

## Consequences

- **The same pixels as a baked model** with the same vertices, on both PC T&L paths, byte
  for byte (`crates/platform-pc/tests/dynamic_mesh.rs::
  a_dynamic_mesh_draws_the_pixels_of_the_baked_model`: lit, flat, tinted, translucent,
  textured and water); the GPU path within the oracle's tolerance of the CPU path.
- **Cost** (`dynamic_mesh_cost`, release, a 64 × 64 sheet: 4 225 vertices, 8 192
  triangles, rewritten every frame; a Ryzen 7 5825U with its integrated Radeon, other
  builds running): the call is about 0.14 ms on the CPU path (write and read back the blob:
  0.04 + 0.06 ms) and 0.5 ms on the GPU path (plus the 24 576-vertex GPU stream and its
  upload); the same surface as one
  instance of a triangle per triangle costs 0.6 ms on the GPU path and 1.6 ms on the CPU
  path, and has no gradient.
- Those were the blob's numbers, for both paths. Since §5 the GPU path makes none. Measured by
  `dynamic_mesh_bench` (20 characters of 3 000 vertices and 5 900 triangles, rewritten every
  frame; a Radeon RX 7800 XT, the thread's CPU time, the two builds run in turn on a machine
  shared with other work, so read the ratio), per frame:

  | | `draw_mesh` before | after | the whole frame before | after |
  |---|---|---|---|---|
  | GPU path | 3.6 ms | 1.4 ms | 3.9 ms | 1.6 ms |
  | GPU path, sun shadow | 3.6 ms | 1.5 ms | 4.7 ms | 2.2 ms |
  | CPU path | 1.0 ms | 1.2 ms | 6.6 ms | 6.6 ms |
  | CPU path, sun shadow | 0.9 ms | 1.3 ms | 7.5 ms | 7.4 ms |

  Allocations hardly move, 188 → 182 a frame: the old scratch buffers were already kept
  between frames, and what is left is wgpu's own (a staging buffer per write).
- **The first version was slower than the blob** (7.6 ms, then 6.1 in chunks): `array::map` in
  the loop compiled to a call per corner. The pixels were right in all of them; only the
  measure showed it.
