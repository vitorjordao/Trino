# ADR 0016: PC hardware T&L

Status: accepted (October 2026, GitHub #51). Phase 1 (the rule, instancing,
reporting) landed first; Phases 2–6 (the WGSL vertex path and resident buffers,
skeletons and instanced draws, the parallel CPU fallback, the tooling, the
measurements) landed together and are §6–§11.

## Context

Every 3D draw on the PC native profile runs the CPU software T&L
(`trino_core::render3d`, ADR 0003) and uploads screen-space triangles every
frame. The N64 has an RSP path (ADR 0007) and the 3DS a PICA200 path (ADR 0012),
each picked per draw by a rule in the core (`rsp_check`, `gpu_check`) that also
names why a draw stays on the CPU. Issue #51 asks for the same on the PC: a WGSL
vertex stage for the draws it can take, resident mesh buffers, instancing, and a
parallel CPU fallback. It is split in phases so each lands with its own
evidence; this ADR records the first one and the shape the rest must keep.

## Decisions

### 1. The rule lives in the core: `pc_gpu_check`

- `render3d::pc_gpu_mesh_check(&Mesh)` (once per mesh) and
  `pc_gpu_check(&TnlContext, &Mesh, &Mat34, &ModelParams) -> Result<(), PcGpuReject>`
  (per draw), in `crates/core/src/render3d/pc.rs`, beside `rsp_check` and
  `gpu_check`. In the core so `scene budget` and the editor predict the split
  exactly, as they do for the consoles. `trino-core` stays `no_std` and
  dependency-free; no wgpu type appears.
- **Permissive:** a desktop GPU clips in hardware and lights in floats, so there
  is no near-plane, band, scale, colored-light, fog, texture, palette, flat or
  double-sided rule. `PcGpuReject` names only what the GPU path won't port, or not
  yet. Phase 1 had `Skinned` and `Blended`; Phases 2–3 ported both and replaced
  them (§7): the reasons are now `Empty`, `Offscreen` (exactly the CPU path's
  sphere cull, tested against it; since §12 such a draw is dropped before
  either path), `FlatSkinned`, `TextureAlpha` and `Disabled` (§7).
  `PerPixelLit` was one until §12 gave the GPU path lit pipelines; `Water`
  and `Translucent` were until §13.
- The rule is a separate function from `rsp_check`/`gpu_check` and is never
  called on the consoles, so the N64's hot path and I-cache don't see it.

### 2. Phase 1 decided and reported; the CPU path still drew (superseded by §6)

- The PC native profile calls the rule on every model draw and counts the result;
  the draw itself still goes through `tessellate_with`/`tessellate_surface`. So
  every golden and every T&L work counter is unchanged, and the counters'
  meaning for Phase 2 is fixed now.
- `TnlStats` gains `pc_gpu_draws`, `pc_gpu_tris` (source triangles) and
  `instanced`. Unlike `rsp_draws`/`gpu_draws`, the PC GPU draws' work **is** still
  in `verts`/`emitted` during Phase 1 (documented on the field); Phase 2, which
  moves the work, makes them exclusive like the consoles' and says so here.
- The console simulation profiles (`SimProfile::N64`, `N3ds`) never call it:
  their counters stay zero and their RSP/PICA splits are what they report.
- `PcRenderer::pc_gpu_rejects()` is the last frame's per-reason histogram
  (`PcGpuReject::index`), like the 3DS's `gpu_rejects()`.

### 3. Reporting: `TRINO_FRAME` on the PC, the budget, the editor

- `trino_platform_pc::FrameMeter` records each frame and prints
  `TRINO_FRAME:<name> profile= avg_us= max_us= frames= fps= draws= tris=
  pc_gpu_draws= pc_gpu_tris= instanced= off_pc_gpu=reason:n,...` (per-frame
  averages, reasons most common first, rounded up so a reason seen at all shows).
  `apps/pc` and `trino-runner-pc` print it when a `TRINO_SMOKE_FRAMES` run ends.
- `trino_scene::budget::FrameBudget` gains `pc_gpu_draws`, `pc_gpu_tris` and
  `off_pc_gpu` for `Target::Pc`; `cargo xtask scene budget --json` writes them for
  every platform row (zero on the consoles), and the text output and the editor
  (the Game view HUD's platform lines, the Inspector's scene budget) show
  `budget::pc_gpu_line`: `PC GPU 42/46 draws · 2619 tris · 3 skinned mesh`.
  `xtask/tests/scene_budget.rs` holds the estimate equal to the renderer's
  counters and reasons.

### 4. Instancing: one portable call, a default loop

- `Renderer::draw_model_instances(model, &[Instance], &ModelParams)` and
  `draw_model_instances_with(model, &[Instance], &[Palette], &ModelParams)`.
  `Instance { matrix: Mat34, tint: Color, palette_index: u8 }`:
  - `tint` **multiplies** the call's tint per channel, alpha included, with the
    `(a * b + 127) / 255` rounding of material tint stacking (white keeps it).
    Multiplying rather than replacing keeps `Instance::new(m)` neutral, and a GPU
    path computes the same bytes on the CPU while filling the instance buffer.
  - `palette_index` 0 keeps the call's palette; `k` ≥ 1 takes `palettes[k - 1]`
    (past the table: the call's). A byte per copy, a table per call: what a GPU
    path uploads (one uniform table per batch). The palette alias `[Color; 4]` is
    16 bytes, too much per copy.
- **Default:** a loop over `draw_model_matrix` with `Instance::params`, as
  `Material::VertexLit`. Backends override `draw_model_instances_with` only.
  The N64 and the 3DS use the default (no backend code, no FFI, no change to
  their cost); the PC overrides it to count `instanced` and, from Phase 3, to
  issue one instanced draw. A default method doesn't change the game dylib ABI
  (`GAME_API_VERSION` unchanged, the rule in `crates/game-api/src/lib.rs`).
- **Equivalence is a test, not a hope:** the `instancing` step in
  `castle64::selftest` draws six slotted cards (each its own tint, two from the
  palette table, one index past it) as separate draws with the rules worked out
  by hand, then in one call, and requires identical pixels (48 grid probes and
  each card's center), identical `models`/`tris`/T&L counters (`instanced`
  aside: 0 or one per copy) and the first card's own tint. It runs on PC
  (`engine_checks`), in ares and in Azahar. Three mutations of the PC override
  (a copy dropped, the tint ignored, the table ignored) each fail it.

### 5. What Phases 2–6 had to keep (and did)

- `SimProfile::N64`/`N3ds` keep the CPU path; `n64_parity`/`n3ds_parity` hold.
- The CPU path stays the oracle: Phase 2's GPU frames are compared with it on
  every PC golden scene (≤ 1/255 mean, ≤ 0.5% of pixels > 8/255).
- A new `PcGpuReject` joins `ALL` (a const assert enforces it), gets a `label`
  and a `key`, and the budget learns to predict it.
- The Web backend (#47) reuses `pc_gpu_check` and the WGSL path; its tier is the
  same rule with its own reasons added if WebGL2 lacks something.

### 6. Phase 2: the WGSL vertex stage, resident meshes, the oracle

- `crates/render-wgpu/src/renderer/shaders_tnl.wgsl` + `gpu_tnl.rs` (in `crates/platform-pc` until the Web target, issue 47, moved the renderer into the crate both backends share). A mesh is
  uploaded once, at `upload_mesh`, as a vertex buffer of one vertex per triangle
  corner (`MeshVertex`, 56 bytes: position, normal, the triangle's face cross
  product for flat shading, color, UV, joint pair, slot, weight). Per draw the
  CPU writes one `GpuInstance` (128 bytes: model and model-view rows, tint,
  emissive, flags, detail scale, palette), a `MeshCtx` per camera/light (dynamic
  uniform offset, deduplicated against the previous one) and a joint block.
- The vertex stage repeats `tessellate_with` per vertex with the same operation
  order and truncations: model-view transform, Gouraud / Flat / Unlit with the
  white-light fast path, `palette_mul`'s `(c·e + 127) / 255`, tint × light
  truncated, emissive, then **fog per vertex** (`Setup::fog`). The fragment
  stage multiplies the texture and the detail layer like `fs_tri`.
- **Depth and clipping:** clip = `(x·2f/W, y·2f/H, z − NEAR, z)`, so the
  hardware's depth is the CPU path's `1 − NEAR/z` and the near plane is the CPU
  path's. Front faces are clockwise; double-sided draws use a no-cull pipeline.
- **Affine color:** the CPU path's untextured, unfogged triangles carry w = 1
  (affine color on screen). The GPU path emulates it as `(color·w)/w`, both
  interpolated perspective-correctly. `@interpolate(linear)` would be the direct
  way, but Mesa's llvmpipe/lavapipe (CI) drops clipped triangles that use it.
- **Fog per pixel was tried and dropped:** smoother on big floors, but the CPU
  path doesn't split triangles wholly outside the fog band, and on the showcase
  river the GPU frame missed the CPU frame by 2.70/255 with 23.6% of pixels
  over 8/255. Per vertex it is 0.25/255 and 0.002%.
- **The oracle is a test on every PC golden scene of the native profile:**
  `trino_platform_pc::tnl_oracle::compare` draws a frame on both paths with the
  same renderer, and the native goldens (`ao_*`, `lights_native*`,
  `texture_filter_native`, `water_native`, `showcase_river`,
  `solid_eleven_match_native`, `solid_eleven_teams_native`) and
  `crates/platform-pc/tests/gpu_tnl.rs` hold it to ≤ 1/255 mean and ≤ 0.5% of
  pixels over 8/255. The worst is the river, 0.252/255 and 0.002%. The
  goldens themselves are unchanged.
- **The counters are exclusive now,** like the consoles': a GPU draw counts
  `pc_gpu_draws`/`pc_gpu_tris` and nothing in `verts`/`emitted`; `FrameStats::tris`
  adds its source triangles. `scene budget`'s PC `cpu_draws`/`cpu_tnl` are the
  rejected draws only.

### 7. Phase 3: skeletons and instanced draws

- **Joints on the GPU:** a skinned draw's pose (`Mesh::pose`, the CPU path's
  own function, clip crossfades included) is uploaded as 32 × 3 rows; the vertex
  stage multiplies model-view × joint for the position and model × joint for the
  normal, and blends the second joint by its `SKW2` weight. `Skinned` and
  `Blended` are no longer reasons.
- **New reasons:** `FlatSkinned` (flat shading needs the posed face normal,
  which a vertex can't compute from its own data; rare, and only on PC),
  `TextureAlpha` (a texture with transparent texels needs the CPU path's
  triangle order to blend; found at upload, exactly for RGBA and BC1/BC3 and
  conservatively for BC7; since §12 only textures that really blend, masks are
  cut on the GPU; since §15 only the draws where that order shows) and `Disabled` (`set_hw_tnl(false)`).
- **Instancing is automatic:** at each batch flush the GPU draws are sorted by
  (sidedness, texture, mesh, context, joints) and runs sharing all of them
  become one instanced call. `draw_model_instances` fills the instances
  directly; separate `draw_model` calls of the same model merge the same way, so
  castle64's blocks and Solid Eleven's body parts benefit without code changes.
  The instance stream is per frame, grow-only and written once
  (`queue.write_buffer`), not a mapped ring: wgpu stages the write, and the
  measurements show no upload cost worth a ring's complexity.
- **Order:** GPU draws are opaque and depth-tested, so they are recorded before
  the batch's CPU triangles; translucent and water triangles keep their painter
  order after them (since §13 the GPU path's translucent and water draws join
  that order).

### 8. Phase 4: the parallel CPU fallback

- On the native profile the CPU draws of a batch are queued as jobs and run at
  the flush. With at least `PARALLEL_MIN_TRIS` (2048) source triangles they are
  split into contiguous chunks over `std::thread::scope` workers
  (`TRINO_PC_TNL_THREADS`, default the machine's parallelism up to 8;
  `set_tnl_threads`), each with its own scratch, and the chunks are
  concatenated in draw order. The batch's depth sort then sees the serial
  stream: `cpu_tnl::parallel_runs_emit_the_serial_stream` compares the
  `ScreenTri`s for 2, 3, 8 and 64 workers, and `gpu_tnl.rs` the pixels and
  counters of a whole frame for 1, 2 and 8.
- The console profiles keep the immediate, single-threaded path (the console
  cost model and the N64 split are theirs).

### 9. Phase 5: tooling

- `TRINO_PC_TNL=gpu|auto|cpu` (`cpu`, `0` or `off` keeps every draw on the CPU
  path) and `PcRenderer::set_hw_tnl` / `hw_tnl()`; `TRINO_POWER=low|high` picks
  the adapter on two-GPU machines for measurements.
- `FrameBudget::paths` gives each drawn entity its path per platform
  (`RenderPath::{Hardware, Cpu(reason), Impostor}`); `scene budget` prints the
  entities under each reason and writes `paths` in `--json`.
- The editor: the Model component's **Render path** row (PC / N64 / 3DS: GPU,
  RSP or CPU with the rule on hover and below), each reason in the Inspector's
  platform budget opens on the entities it keeps on the CPU (click one to
  select it), and the Game view HUD's platform lines open that section.

### 10. Phase 6: measurements

See the PR and `xtask/tests/pc_tnl_bench.rs` (castle64 hub, a Solid Eleven
match, 2000 instanced robots; 1080p and 4K; CPU vs GPU path):

Measured 2026-10-18 on one Windows machine (Ryzen 7000 series), release build,
Vulkan, through `TRINO_POWER=high` (discrete) and `low` (the CPU's iGPU):

Adapter: AMD Radeon RX 7800 XT (Vulkan), 4x MSAA, 240 measured frames per row (update + render + GPU)

| Scene | Size | T&L | Frame avg (ms) | p99 (ms) | CPU T&L (ms) | Draws | On GPU | Draw calls |
|---|---|---|---:|---:|---:|---:|---:|---:|
| castle64 hub | 1920x1080 | CPU | 0.79 | 0.96 | 0.03 | 26 | 0 | 6 |
| castle64 hub | 1920x1080 | GPU | 0.75 | 1.00 | 0.00 | 26 | 26 | 17 |
| castle64 hub | 3840x2160 | CPU | 2.08 | 2.25 | 0.03 | 26 | 0 | 6 |
| castle64 hub | 3840x2160 | GPU | 2.07 | 2.26 | 0.00 | 26 | 26 | 17 |
| Solid Eleven match | 1920x1080 | CPU | 1.78 | 2.44 | 0.67 | 234 | 0 | 10 |
| Solid Eleven match | 1920x1080 | GPU | 0.76 | 0.99 | 0.00 | 234 | 234 | 39 |
| Solid Eleven match | 3840x2160 | CPU | 3.34 | 3.78 | 0.73 | 234 | 0 | 10 |
| Solid Eleven match | 3840x2160 | GPU | 1.97 | 2.17 | 0.00 | 234 | 234 | 39 |
| 2000 robots (instanced) | 1920x1080 | CPU | 28.13 | 47.80 | 6.68 | 2001 | 0 | 1 |
| 2000 robots (instanced) | 1920x1080 | GPU | 0.46 | 0.64 | 0.00 | 2001 | 1990 | 2 |
| 2000 robots (instanced) | 3840x2160 | CPU | 25.16 | 46.50 | 6.24 | 2001 | 0 | 1 |
| 2000 robots (instanced) | 3840x2160 | GPU | 0.69 | 0.77 | 0.00 | 2001 | 1990 | 2 |

Adapter: AMD Radeon(TM) Graphics (Vulkan), 4x MSAA, 240 measured frames per row (update + render + GPU)

| Scene | Size | T&L | Frame avg (ms) | p99 (ms) | CPU T&L (ms) | Draws | On GPU | Draw calls |
|---|---|---|---:|---:|---:|---:|---:|---:|
| castle64 hub | 1920x1080 | CPU | 14.16 | 14.98 | 0.05 | 26 | 0 | 6 |
| castle64 hub | 1920x1080 | GPU | 13.91 | 14.64 | 0.00 | 26 | 26 | 17 |
| castle64 hub | 3840x2160 | CPU | 95.00 | 96.65 | 0.05 | 26 | 0 | 6 |
| castle64 hub | 3840x2160 | GPU | 92.89 | 97.81 | 0.01 | 26 | 26 | 17 |
| Solid Eleven match | 1920x1080 | CPU | 17.00 | 18.26 | 0.80 | 234 | 0 | 10 |
| Solid Eleven match | 1920x1080 | GPU | 15.87 | 16.97 | 0.00 | 234 | 234 | 39 |
| Solid Eleven match | 3840x2160 | CPU | 91.81 | 94.40 | 0.85 | 234 | 0 | 10 |
| Solid Eleven match | 3840x2160 | GPU | 91.30 | 93.10 | 0.00 | 234 | 234 | 39 |
| 2000 robots (instanced) | 1920x1080 | CPU | 40.50 | 63.16 | 7.37 | 2001 | 0 | 1 |
| 2000 robots (instanced) | 1920x1080 | GPU | 5.96 | 6.36 | 0.00 | 2001 | 1990 | 2 |
| 2000 robots (instanced) | 3840x2160 | CPU | 69.19 | 85.55 | 6.57 | 2001 | 0 | 1 |
| 2000 robots (instanced) | 3840x2160 | GPU | 15.23 | 15.68 | 0.00 | 2001 | 1990 | 2 |

- **Where the CPU path cost most, the GPU path wins most:** 2000 instanced
  robots fall from 28.1 to 0.46 ms on the discrete GPU (61×) and from 40.5 to
  6.0 ms on the iGPU; most of the CPU path's time there was not T&L (6.7 ms on
  8 workers) but sorting and uploading ~300 000 screen triangles a frame.
- **A real game:** the Solid Eleven match halves on the discrete GPU at 1080p
  (1.78 → 0.76 ms) and drops by 1 ms on the iGPU.
- **Fill-bound frames don't move:** castle64's hub (26 draws, 0.03 ms of T&L)
  and anything at 4K on the iGPU are bound by MSAA, SSAO and fill, the same on
  both paths. The GPU path issues more draw calls there (one instanced call per
  distinct mesh against a few big triangle runs) at no measurable cost.

### 11. Not done

- Scene v4 `instancing = false` per entity (optional in the issue): automatic
  instancing has no visible effect to opt out of.
- Textures that really blend stay on the CPU path (per-pixel lit draws and
  masked textures moved in §12, translucent draws and water in §13): a
  foliage card's blending needs the per-triangle order. (Where no order shows,
  they moved: §15.)
- An additive blend mode in `ModelParams` (light shafts, smoke) was left
  out then: ADR 0043 §2 added the mode, §14 its GPU path.

### 12. Per-pixel light, masked textures and off-screen draws (Bongo Kart)

A kart game on a laptop iGPU (Ryzen 5 Renoir) spent 24 ms of CPU per frame at
47 fps, and the new draw report (`TRINO_DRAW_REPORT`) said where: a chain-link
fence with an alpha texture (59 copies, 17 ms of CPU T&L), the karts and
characters every street lamp reached or that had gloss (`PerPixelLit`, 10 ms),
and track chunks wholly off screen that the CPU path transformed only to cull.

- **Off screen first:** `pc_offscreen` (the core, the CPU path's sphere test)
  runs before any other reason, so an off-screen draw that is also lit,
  translucent or alpha-textured costs nothing: counted as `Offscreen`, no job.
- **Lit pipelines on the GPU path:** `vs_mesh_lit` / `fs_mesh_lit` add the
  CPU path's surface (world position, normal, unlit color) to the vertex
  stage and shade it with `shade_lit`'s arithmetic: local lights, specular and
  wetness, from the same light sets (group 3) and per-draw mask, packed in the
  instance flags with the gloss. The oracle holds within 1/255 (`per_pixel_lit_
  draws_match_the_cpu_path`, dry and wet). Instanced calls split into a plain
  and a lit call. `PerPixelLit` is no longer a reason.
- **Masked textures:** a texture's alpha is classified at upload
  (`SpriteAlpha`: opaque, a *cutout* mask with every alpha within 16 of 0 or
  255, or *blend*): exact for RGBA and BC3, BC1 is always a mask, BC7 is read
  conservatively unless the host passes the class from the master (the PC
  runner does). A cutout draw takes the GPU path's cutout pipelines (`discard`
  below half alpha, opaque, depth-written; separate pipelines so the plain
  ones keep their early depth test). The CPU path still blends them, and the
  two differ only along filtered edges (`a_masked_texture_is_cut_on_the_gpu_
  path`). `TextureAlpha` now means a texture that really blends.
- **Blended triangles write no depth:** the CPU batch drew triangles grouped
  by texture before depth, and blended ones wrote depth, so glass drawn first
  hid what was behind it. Blended triangles now take depth-test-only
  pipelines and sort after the opaque ones, back to front across textures
  (`what_is_behind_a_translucent_draw_still_shows`).

### 13. Translucent draws and water on the GPU path (Bongo Kart)

After §12 the kart game's remaining CPU draws were its light shafts and
smoke (tinted below 255), its liquids (sea, acid, lava, lakes: `Water`) and
a few blending textures. `Translucent` and `Water` are no longer reasons.

- **Translucent draws** (`pc_translucent`: tint alpha or vertex alpha below
  255, not water) take blend pipelines: depth-tested, no depth write, the
  same blend as the CPU path's blended triangles. They are not merged with
  the opaque calls: each copy (an instanced call's copies too) is its own
  item, keyed by the view depth of its bounding sphere's center
  (`pc_sort_depth`) with the CPU path's `painter_key`, and merged back to
  front with the batch's blended CPU triangles (billboards, particles,
  `TextureAlpha` draws) into one stream: GPU runs and triangle runs
  interleave where depths cross, a triangle first on ties. Consecutive
  copies of one mesh and state stay one instanced call (the GPU blends an
  instanced call's copies in instance order). A double-sided copy draws its
  back faces then its front faces, each copy on its own: in one call a far
  copy's front would cover a near copy's back. The CPU path sorts triangles,
  the GPU path copies, so a copy's own faces keep their index order and two
  intersecting translucent copies may differ; the oracle tests hold
  (`translucent_draws_match_the_cpu_path`, `translucent_copies_sort_back_to_
  front_in_few_calls`).
- **Water** takes water pipelines (`shaders_tnl_water.wgsl`, the base T&L
  module and the shared `water.wgsl`). The vertex stage lifts the world
  position by `water_height`: the swell's two sines and the ripples with the
  core's `sin_turns`, the same formula the CPU T&L displaces with, from the
  draw's water set (its index in the instance flags' light-set bits, unused
  by water). The fragment is the CPU path's per-pixel water, `water_shade`,
  now shared by both modules (`SCENE_WGSL` = `shaders.wgsl` + `water.wgsl`),
  so the two paths shade the same pixels: the oracle holds at 0/255 mean
  with ripples, double-sided, glowing and with MSAA (`the_gpu_path_draws_
  the_water_the_cpu_path_draws`). The water set carries the texture scroll
  (the vertex stage adds it). Water calls go after the batch's CPU water,
  far to near, in segments of their own (`Segment::Meshes { water }`) so the
  depth copy is taken before them; group 3 is the water bind group of the
  pass's sample count. Skinned water is accepted too.
- **Emissive water:** the water set carries `ModelParams::emissive`, added
  to the lit color under the texture on both paths (a lava flow glowed only
  through a separate light). `emissive_makes_the_water_glow`.
- **Far water doesn't shimmer:** each wave's normal (the swell, the
  ripples, the two capillary waves) fades out where the pixel's footprint on
  the surface, from the world position's derivatives, passes a quarter of
  its wavelength, gone at half (`resolvable`). Far water at a grazing angle
  had aliased into moiré rings, turned to noise by the Fresnel term; the
  far band's mean neighbour step fell from 16.8/255 to 0.02/255
  (`far_water_does_not_shimmer`). This changed the far band of the
  `water_native` and `showcase_river` goldens (re-blessed).
- WebGL2: the water module is translated with the depth read as a float
  texture like the screen-space water; both new shaders pass the GLSL
  translation test.

### 14. Additive draws on the GPU path (#226)

ADR 0043 §2 left `Blend::Add` to the CPU T&L (`PcGpuReject::Additive`), because additive
effects were small. An effect that is a whole model, or a model drawn several times over
itself for a glow, paid the CPU T&L, the sort and the upload of every triangle, each frame.

- **The reason is gone.** `pc_gpu_check` takes an additive draw; the other reasons still
  apply to it (`Empty`, `Offscreen`, `FlatSkinned`, `TextureAlpha`, `Disabled`). The
  consoles' rules did not change.
- **Its place is its depth's.** Adding commutes with adding, not with blending over: a glow
  behind a window is dimmed by it, one in front is not. So an additive copy joins the stream
  of §13 (keyed by the view depth of its bounding sphere's center, merged back to front with
  the translucent copies and the CPU path's blended triangles). The alternative, all additive
  draws after everything else, would have saved sorting and put the glow over the window.
- **Ties.** Submission order decides only between two copies of the GPU path at the same
  depth. Level with a blended triangle of the CPU path (a billboard, a particle, a
  `TextureAlpha` draw), that triangle goes first even if it was sent last, so the glow adds
  over it. On the CPU path such a tie went by submission order.
- **The unit is the copy, and that changes pictures.** The CPU path gave each triangle of an
  additive mesh its own place. Now, as in §13, the whole copy has one, its bounding sphere's
  center: a deep additive mesh (a cone of light) that crosses a pane is wholly behind it or
  wholly in front, where before the pane dimmed only the part behind it. A game that already
  used `Blend::Add` this way sees another image, and no parameter asks for the old order.
  The way out is to split the mesh where it crosses (two models, or two submeshes drawn
  apart), so that each part has its own center.
- **One pass a copy.** `MeshPass::Add` has four pipelines (lit or not, culled or not): depth
  tested, never written, `SrcAlpha, One`. A double-sided copy is one call, not §13's back
  then front: its faces commute. There is no cut-out variant, since the cut-out exists to
  write depth.
- **Four pipelines more a set, 18 instead of 14,** for every game, additive or not: they are
  built with the rest. One set is built with the path itself (its first draw, or the
  precompile); the multisampled one and the two HDR ones (single- and multisampled) when
  first needed or precompiled, so at most 16 more in all. The four took 6 ms of a set's 414
  with the driver's shader cache off and 1.8 of 58 with it on (release, medians of five, one
  busy Linux machine; the spread was wide, 2 to 27 ms).
- An additive draw whose texture blends (`TextureAlpha`) moved later (§15).

Measured with `additive_passes` in `xtask/tests/pc_tnl_bench.rs` (release, 1280x720, each
mesh drawn eight times with `Blend::Add`, median of 120 frames, CPU milliseconds):

| Mesh, 8 additive passes | Triangles | GPU draws, before / after | CPU T&L, before / after | CPU frame, before / after |
|---|---:|---:|---:|---:|
| `models/robot` | 1 248 | 0 / 8 | 0.06 / 0.00 | 0.13 / 0.06 |
| sphere, 12 segments | 960 | 0 / 8 | 0.02 / 0.00 | 0.08 / 0.05 |
| sphere, 24 segments | 4 224 | 0 / 8 | 0.11 / 0.00 | 0.26 / 0.05 |
| sphere, 48 segments | 17 664 | 0 / 8 | 0.34 / 0.00 | 0.73 / 0.05 |

Before, the frame's CPU time grows with the triangles; now it doesn't.

Tests: `crates/platform-pc/tests/additive.rs` (the oracle over plain, textured, lit, fogged
and instanced draws; a spark behind, between and in front of translucent draws in any
submission order, and level with a CPU triangle; a glow and a pane of one mesh and texture,
one after the other; a double-sided glow from behind), `crates/core/tests/blend.rs`.

### 15. Textures that blend, where no order shows

A texture with half transparent texels kept its draw on the CPU T&L (`PcGpuReject::TextureAlpha`,
§7): there each triangle has its own place, back to front, among all that blends in the batch, and a
copy on the GPU path has one for the whole. For a card through another card that order is the picture.
For a flat screen with glowing lines there is nothing to order, and a frame with a few of those, cut
into many triangles, paid the T&L, the sort and the upload of each one.

So the question is asked of each draw (`renderer/see_through.rs`), in two parts:

- **Inside the draw:** no two of its triangles may cover one pixel. A mesh all in one plane that
  doesn't fold over itself has that from anywhere; a convex one has it from one side, so not when it is
  double-sided. The answer is worked out from the triangles once per mesh (up to 4 096) and kept until
  the mesh is written again; for a dynamic mesh, which may be another one each frame, on every draw and
  only up to 64 triangles (one that is kept, ADR 0095, is worked out once, like a model). An additive draw needs none of it: its triangles add up in any order.
- **Around the draw:** nothing else in the batch that blends may have a place *between* its triangles'
  where the two share a part of the picture. Its triangles' keys are worked out as the CPU path does
  (each one's farthest corner; the nearest point of the mesh where the T&L would cut it), and compared
  with every other translucent draw, billboard and copy: spans of the painter's order that don't meet,
  or rectangles on the picture that don't, and the order is the same on either path. Two additive draws
  never mind each other. A skinned or swelling copy may show outside its mesh's sphere, so it is
  taken to be anywhere on the picture, at its own place in the order.

The second part is known only when the batch is whole. The draw is recorded on both paths, and the
flush drops one (`PcRenderer::settle_both`): the CPU job, or the copy. What stays is counted under
`TextureAlpha` as before, and is the very frame it was; past 65 536 pairs of draws in a batch the rest
stays too. So does a draw whose copy's mesh has no room in the frame's upload budget
(`set_mesh_upload_budget`): the CPU job needs no upload, so the draw doesn't wait.

- **The picture:** where a draw moves, the order is the same and the arithmetic is the GPU path's
  (§6's tolerance): over eight screens in five looks (fog with MSAA, a lamp,
  linear light, linear blending) no channel is off by more than 1/255, and most frames are equal byte for byte.
  The same bound holds for multiplying draws, a baked mesh of 288 triangles, a render target, draws
  cut by the picture's edges and by the near plane, and sheets 12 m a side in fog: the CPU path
  divides their triangles by depth, but the pieces take the colors between the fogged corners.
- **What still stays:** meshes that cross themselves (foliage of crossed cards, a double-sided bottle),
  draws through each other or at one depth over one another (a sheet of lines laid in the plane of
  another sheet), and big dynamic meshes.
- **A way to help:** what lies over another sheet stands a little nearer than it, or gets
  `ModelParams::with_order`: draws of different orders never meet.

Measured with `see_through_cost` (release, `see_through.rs`; 24 flat screens of 1 458 triangles at rest, 480x270, wall
time from `begin_frame` to `end_frame`, 200 frames, two runs of each on a busy Linux machine):

| 24 see-through screens | On the CPU path | Frame, median | Fastest tenth | Sent a frame |
|---|---:|---:|---:|---:|
| Before (every one on the CPU path) | 24 | 28.7 and 24.6 ms | 16.5 and 14.4 ms | 10 086 912 bytes |
| After | 0 | 0.18 and 0.14 ms | 0.14 and 0.12 ms | 3 504 bytes |

Tests: `crates/platform-pc/tests/see_through.rs`, the unit tests of `see_through.rs`.

## Consequences

- The PC native profile draws most models with no per-frame vertex upload; its
  CPU T&L time falls to the rejected draws, and those run on several cores.
- The CPU path stays the reference: every native golden runs the oracle, and
  `TRINO_PC_TNL=cpu` brings the old path back for bisecting.
- The console profiles, the console goldens (ares, Azahar) and the N64 cost are
  untouched: the consoles never call the rule, and the core changed only in
  `pc.rs` (reasons) and documentation.
- `TnlStats` is three words larger on every target (Phase 1, measured then).
