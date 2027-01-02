---
name: engine-feature
description: Add or change an engine service, data format or backend capability in Trino end to end — core API, all three backends, the console self-test step, tests, format versioning, docs and the closing knowledge update. Use for "implement backlog item X", "add a feature to the engine", "change TMDL/TSCN/TFNT", or any change that touches trino-core plus a platform crate.
---

# engine-feature: the definition of done

A feature is done only when **PC, N64 and 3DS** all run it and an emulator has said
`TRINO_TEST_PASS`. Do these steps in order.

## 1. Design against the N64 first

- If the N64 cannot do it, the engine does not expose it (AGENTS.md › Design ceiling).
  Check `Caps` (`crates/core/src/caps.rs`) for the budget it spends.
- The ceiling is the **base** N64 (4 MB, no Pak). An expanded tier (`Caps::N64_EXPANDED`,
  `Caps::N3DS_NEW`, ADR 0020) may add memory, cores, crowd or particle scale, never a
  feature the base console lacks. Per-tier differences are content (`n64_expanded` /
  `n3ds_new` variants) or a branch on `platform.hw_tier()` at update time.
- Logic goes in `trino-core` (no_std, zero deps, deterministic f32 through `math3d`).
  Backends only do what needs hardware: rasterizing, audio channels, storage.
  When a backend needs no new code, the feature is in the right place
  (`render3d`, `anim`, `vis` and `physics` are all core-only).
- Data that grows goes in a **new section or field**, never in a changed layout:
  - TMDL: add a tag; unknown tags are skipped (`SUBM`, #177, ADR 0059, is the latest: it
    narrows index ranges of the one mesh, so an old reader draws the model whole).
    A section the bake writes must also be in `products::merge::MERGEABLE` (merge and
    proxy leave a model with an unknown one out) and, when a copy of the mesh must keep
    it, in `MeshData::from_tmdl` (`RLFW`, #368: a burned decal dropped it).
  - Scene RON: add an optional, defaulted field (no version bump). Removing or
    renaming a field needs a version bump plus a migration in `Scene::from_ron`.
  - TSCN: frozen at the first release (BACKLOG P0 #2). After that, every change
    bumps the version and adds a migration in `BakedScene::parse`. Reserved bytes and
    unused bits count: an older reader may read them (v12's took a metal in a filter's high
    bits for another filter). Give the scenes that use them a version of their own
    (`TSCN_MATERIAL_VERSION`), so the rest keep their bytes, and test the refusal.
  - Game API: a new `Platform`/`Game` method that changes the dylib ABI bumps
    `GAME_API_VERSION`. A new `Renderer`/`Platform` method **with a default**
    does not: the host and the dylib share `trino-core`, and a core change
    already needs a restart (rule written in `crates/game-api/src/lib.rs`;
    `second_screen` and the typed screen API followed it).
- `ModelParams`, `Camera3` and similar structs grow. Use `..ModelParams::DEFAULT` /
  `..Camera3::DEFAULT` everywhere (`Camera3` had 180 literals when it got `up` and `near`:
  the rewrite was a script that matched braces, then `cargo fmt`; check its output, it also
  "fixed" a `fn f() -> &Camera3 {` and a format string).
  A new `ModelParams` field also needs three more things:
  - **Scene codegen:** `crates/scene/src/codegen.rs` writes every field, so add it to
    the template, then regenerate `examples/showcase/src/showcase_gen.rs` with
    `cargo xtask scene export` (the `scene_codegen` guard);
  - **The draw memo:** decide it in `trino_core::memo::MemoKey::new`, which has all 16
    key words in use, so a big field must be excluded;
  - **The RSP:** decide it in `rsp_eligible_mv`. The palette (2026-10-15) did all three,
    and later moved onto the overlay (GitHub #122, ADR 0018 §9). The recipe for a
    per-vertex input on the RSP: a spare lane of the mesh copy's vertex (the slot sits in
    the normal row's fourth half, which `n · l` never reads), a second command ID with a
    longer payload in the colored and textured builds only (`TrinoCmd_DrawPal`), so the
    commands without it keep their size and the white and water overlays their bytes,
    and a flag word the copy brings into `DRAW` that the vertex loop tests per pass.
- **A fact few nodes have goes beside the nodes, not in them** (lights, ADR 0088): `SceneNode` and
  `Entity` are paid per node and per slot in console RAM. A `u16` in their padding indexes a table (a
  `LIGHTS` static, a TSCN section); `tests/props.rs` pins their sizes, so check it first.
- **Choosing the best N of many each frame needs memory:** a sort swaps two near-equal ones every
  frame. Hold what is in by a margin, break ties by id, fade the handover, drop at once what is gone,
  and test it along a camera path with a shake a plain sort fails (`core/tests/scene_lights.rs`).
  "Ranks last" is a key of its own before the weight, never a factor on it: a tenth still beat what was
  far. A limit that changes releases or opens places; it never resets what is held. Write the expected
  picks by hand: a test that sorts by the picker's own weight agrees with any weight.
- **What decoding a node looks up, every ROM pays,** with or without the feature: put the index in the
  node's reserved bytes, and let `validate_*` hold it to the section (TSCN v16's lights).
- **A field that selects part of a mesh needs every draw site that builds a `Mesh`** (the
  `submesh` byte of #177): `Mesh::from_layout(..).with_submesh(params.submesh)` in each
  backend's draw, water and shadow-free paths, resident per-mesh tables keyed
  `(model, MeshLayout::submesh_slot(sel))`, a memo key with the field, and a prologue in
  `draw_model_matrix` and the instanced draw that loops the parts when `submesh == 0` on a
  model that has them (`Mesh::submesh_draws`). The shadow is cast once, before the loop.
- A per-vertex T&L input that is unused by most draws gets resolved once per draw into
  `Setup`, and the vertex reads it through a predictable `Option` branch. Don't add a
  const generic: it would double every `tessellate_joints` body on the N64's 16 KB
  I-cache. Prove "unchanged when unused" with a bit-identical comparison test
  (`crates/core/tests/color_slots.rs`).
- **A per-vertex feature with real code (lights, varyings) goes in `render3d/lit.rs`,
  not in `tessellate_joints`.** Local lights first lived there behind never-taken
  branches: the static body grew 15.6 → 18.0 KB, past the I-cache, and every unlit draw
  got 10–35 % slower in ares. `tessellate_with` dispatches a draw to the lit copy only
  when the feature applies. After a T&L change, compare `mips64-elf-nm -S` of
  `tessellate_joints::<false, false, false>` (16 252 bytes on 2026-10-26; `build n64` fails it
  past 16 384) and the `micro-*` scenes with the
  main branch's ROM.
- **A new surface or light feature must reach the N64's RSP path too.** Most N64 draws
  skip `tessellate` and run on `rsp_trino.S` (ADR 0007), which ignores whatever it
  doesn't implement. Either exclude the feature in
  `trino_core::render3d::rsp_eligible`, which is the safe default, or implement it in
  the overlay behind the oracle and parity checks (`n64-performance` › RSP T&L).

- **A feature the consoles can't run gets a tier, not a PC-only API.** Local lights
  (ADR 0010) and ambient occlusion (ADR 0014) set the pattern:
  - a `Caps` field names the tier;
  - the `Renderer` method has a default no-op and is cleared at `begin_frame`;
  - the console tier is data the asset bake writes (vertex colors), so the consoles
    and the PC's console profiles draw the same thing;
  - the sim profiles never run the PC-only pass, so `n64_parity`/`n3ds_parity` hold.
  Shadows (ADR 0025) are the run-time variant: each console tier draws at run time
  (blobs, planar), and the PC renderer draws the same tier on the console profiles
  (`Caps::shadow_tier` of the profile), so the editor's Game view and the goldens show
  what the console shows. Place coplanar geometry by the target's depth step
  (`Caps::depth_step`, `shadow::shadow_z`), never a fixed lift.
- **A PC post pass that must spare the HUD ends the main pass after the frame's last
  3D draw**, then draws the rest with `LoadOp::Load` (`draw_commands` › `split`).
  Sprites don't write depth, so a composite at `end_frame` would darken a HUD over
  geometry.

- **A hardware T&L path gets a rule in the core, a reason enum and a histogram before
  it gets a backend** (`rsp_check`/`RspReject`, `gpu_check`/`GpuReject`,
  `pc_gpu_check`/`PcGpuReject`, ADR 0016). The enum has `ALL`, `COUNT` (a const assert
  ties them), `index`, `label`; the renderer keeps a per-frame histogram;
  `trino_scene::budget` predicts the same split and a test holds the two equal
  (`xtask/tests/scene_budget.rs::pc_budget_reports_the_gpu_split`). Phase 1 of #51
  shipped exactly that, with the CPU path still drawing.
- **Two paths that agree can share a fault** (ADR 0081): the GPU and the CPU T&L both lit a
  stretched ball by the matrix and drew a mirrored one inside out, and every oracle passed. Hold
  both to a third picture that skips the code in question: here, the mesh baked where the
  matrix puts it, with the test's own arithmetic (`crates/platform-pc/tests/any_scale.rs`). Then
  leave the comfortable shapes: a review found a 40 x 0.5 x 40 slab lit wrong, and a model gone with
  its center behind the camera, after ten matrices on a ball at the origin had passed.
- **A mode set before a draw is tested with several values in one batch** (ADR 0085). The draws are
  queued and drawn at the flush, so a mode read there is the last one set, and a test with one mode a
  frame passes. Draw three cutoffs, mirrored and not, on both paths, with the mode's shadow beside
  it. A new mode also has to reach every set of pipelines (`SCENE_PIPES`: single and multisampled,
  HDR, the linear twins, the precompile): one frame through each, against the plain one
  (`every_kind_of_target_draws_the_same_modes`).
- **Judge a fragment shader by its registers, not by the time on the GPU you have** (ADR 0084, #265).
  A lamp's shadow cost +0.11 ms on a discrete GPU and +7 on an integrated one, whose shader had gone from
  4 waves to 2. Before calling shader work done, compare `VGPRs` and `Subgroups per SIMD` before and
  after, in every variant (`docs/TESTING.md` › Registers of a shader).
- **A new set of pipelines joins the precompile in the same change** (ADR 0031, #307): a `JobKind`, a
  request field if only some games draw with it, and a test that counts `render_thread` pipelines over
  frames that draw every kind, across a change of MSAA.
- **A self-test step for the native profile alone needs its own test on the PC** (ADR 0085).
  `engine_checks` runs on the N64 and 3DS profiles there, where such a step answers `Ok(false)`: one
  that drew its card without a texture passed on the PC, and the browsers found it. Add the step to
  `xtask/tests/engine_checks.rs::the_steps_of_the_native_draws_probe_the_native_profile_only`, which
  asks for `Ok(true)` on both T&L paths.
- **Two features merged in parallel meet where neither has a test** (ADR 0084, 0085): cutouts had the
  sun's map, lamps had solid casters, and solid shadows under a lamp would have compiled and passed.
  List what each side feeds the shared code (both lists of casters, everything a cache compares) and
  test the pair: one feature on, the other's usual path off. For a cache, change each input alone,
  compare with a renderer that kept nothing, and check that the same frame again draws nothing.
- **A GPU resource a game rewrites has three paths: made, written over, replaced by another size**
  (ADR 0086). A test with one size only ever writes over. Take each through every place the handle
  goes (`runtime_texture.rs::WAYS`), with what the renderer worked out from the contents (a texture's
  opaque, cut or blended) changing on a write over, and with a destroy before and after the draw.
  A blended draw taken for opaque looks right over nothing: put a sheet behind it, drawn after it, with
  a texture whose handle is the higher one (the GPU path draws opaque models in that order).
- **A GPU path is held to the CPU path by an oracle on every golden scene, not by
  eye.** The PC's `tnl_oracle::compare` draws one frame on both paths with the same
  renderer (≤ 1/255 mean, ≤ 0.5% of pixels over 8/255) and the native goldens call
  it next to their golden check. Reproduce the CPU path's approximations (per-vertex
  fog, affine color on w = 1 triangles, its truncations and operation order), even
  where per pixel would look better: the river missed by 2.7/255 with per-pixel fog.
  Make the counters exclusive when the work moves, and update every test that summed
  them (`render_e2e`, `scene_budget`, the editor's budget test).
- **A parallel CPU path must emit the serial stream.** Split the draws into
  contiguous chunks, give each worker its own scratch, concatenate in draw order, and
  test the triangles (`cpu_tnl::parallel_runs_emit_the_serial_stream`) and a whole
  frame's pixels and counters for several worker counts. Keep the console profiles on
  the serial path.
- **Per-entity paths make a split actionable.** `FrameBudget::paths` (the entity's draw
  name, `Scene::draw_name`, and its `RenderPath`) feeds `scene budget`'s entity lists and
  the editor's Render path row; a new hardware path adds its name to
  `RenderPath::hardware_name`.
- **A new draw call with a default `Renderer` method needs no backend code** when it
  is a loop over an existing one (`draw_model_instances` over `draw_model_matrix`).
  Its self-test step compares one call with the separate draws (pixels on a probe
  grid, `models`/`tris`/`tnl`), and the mutations to try are the ones an override
  can get wrong: a copy dropped, a per-copy field ignored.
- **A draw call that takes the game's data instead of a model** (dynamic meshes, ADR
  0042) goes through `draw_model_matrix` from a renderer-owned slot: GPU and CPU T&L,
  translucency, water, light and shadows apply with no T&L change. The decision needs only
  a layout (`MeshLayout::without_vertices`); the vertices then go straight to whoever reads
  them (`GpuTnl::write_dynamic`), and the model format (`DynamicMesh::write_tmdl`) is
  written only for a reader that runs after the call: a CPU job at the batch flush, a
  planar shadow (ADR 0042 §5). Give each call of a frame its own slot, and prove the call
  byte for byte against a baked model with the same vertices on both PC paths, its shadow
  on every tier included (`crates/platform-pc/tests/dynamic_mesh.rs`), with a mutation
  that skips the GPU rewrite.
- **A utility that builds a dynamic mesh from game data is core-only** (ribbons, ADR 0058):
  a writer over the game's slices, one `&dyn Strand` entry so the geometry code exists once,
  the worst case checked against the slices and `Caps::max_dynamic_vertices` before writing
  (a refusal leaves the writer unchanged; the consoles' cap of 0 refuses everything). Prove
  it by hand-computed positions in `crates/core/tests`, goldens drawn with back faces culled
  (a wrong winding empties them; flip the index order once to see it fail) and held to the
  CPU T&L by the oracle, and a self-test step that hashes the written vertices on every
  target and compiles out on the N64.
- **A pass into another texture** (render targets, ADR 0046) is the PC renderer's second
  screen at another size. `draw_commands(Dest::Target(id))` picks the views and globals.
  The T&L reads `current_screen_size()`, and its context cache keys on that size. Its
  texture sits in `self.sprites` under a sprite handle, so every texture slot samples it,
  and a resize invalidates `tex3d`'s cached bind group. Keep such a pass first in the
  frame: the screen's own pass is split only where its passes need it. Leave out what
  would leak into the screen: shadow casters join the screen's map. What reads a copy of
  the screen's pass drops a tier: the per-pixel water's foam, so a target's water is
  per vertex on the CPU path. Prove it byte for byte
  against a screen of the same size on both T&L paths, with a mutation that drops its
  commands (`crates/platform-pc/tests/render_target.rs`).
- **A field added to `SpriteParams` (the filter: ADR 0070)** reaches the GPU through
  `make_command`, `Instance` (56 bytes, now with no spare one) and the key of
  `Segment::Sprites`; leave it out of the key and two draws share the first one's state. Prefer
  a bind group or an instance value to a pipeline: a new pipeline needs its HDR and multisampled
  twins too. Test it with an atlas whose neighbors have a color found nowhere else, and count
  `frame_times().draw_calls` for the runs.
- **A field added to a per-frame state (a light, a reflection: ADR 0069) needs four frames
  of its own:** several states that differ in it alone, the off one first and last (the
  state's comparison, the choice of pipelines); the post stack on (the HDR twins are other
  pipelines), with and without MSAA; surface layers with relief (the normal it reads); and
  an export whose value is not the default. Compare pixels with the core's reference, on
  both T&L paths (`crates/platform-pc/tests/linear_light.rs`). Break each path once: a scene
  with one state a frame lets all four through.
- **A small table replaces a fit only after its spacing is measured** (ADR 0089): the same 32
  columns gave 59/255 spaced evenly and 3.5 spaced by the cube. Sample the reference on the CPU in
  the test, try sizes there, and write the losers in the ADR. Measure the fit it replaces at its
  best (least squares), or the gain is made up. State the case it doesn't close too.
- **Something kept between frames (a lamp's shadow map: ADR 0084) is compared by all it was drawn
  from**, bit for bit: the mesh's revision, the matrix, the pose. Test every way it goes stale (moved,
  posed, rewritten, gone, in and out of reach, a parameter no matrix holds, a mesh loaded again)
  against a renderer that never kept it, and test that a still frame draws none, its draws in
  another order included.
- **A probe that answers "skipped" where there is no `read_pixel` proves nothing in a browser**: split
  it into a frame and a check (`lamp_shadow_frame`, `check_lamp_shadow`) and read the frame back in
  `apps/web/src/selftest.rs`.
- **Two branches that merge without a conflict can still break each other** (ADR 0084 and 0078): the
  lamps' casters posed a mesh by its clip where the other branch had taught every such place about
  given matrices. After a merge, look for each branch's rule in the other one's new code.
- **A second set of pipelines or passes needs one frame with every kind of draw** (ADR 0068): 14 of
  21 planted defects passed tests that drew one kind each. Draw them all, opaque and cut-out ones
  and 2D under the 3D too, by two routes that must agree
  (`a_neutral_post_stack_draws_the_same_frame`), with and without MSAA; hold effects on the insides
  of surfaces where edges may move. Then plant the defects behind one environment variable: one
  build runs them all. Never run two processes of one test file at once: they share the fixture's
  bake folder, and a failed bake reads as a caught defect.
- **A tiered surface (water, ADR 0015) keeps the geometry in the core** and lets each
  tier add what its hardware can: the PC per pixel, the 3DS a vertex program
  (`gpu_water` builds its uniforms and `crates/core/tests/gpu_water.rs` emulates the
  shader against the CPU path), the N64 the combiner. A per-vertex effect smaller than
  the vertex spacing (a ripple on a 16 × 4 ribbon) needs geometry of its own on the
  per-vertex tiers (ring decals), or it doesn't show.
- **Blended 3D must come after a batch's RSP commands on the N64** and write no depth
  on any target: the water bucket in `platform-n64/src/renderer.rs` and the 3DS's,
  `TriKind::Water` on PC.
- **Content the bake generates without a manifest entry** (the `audio/mixer`, the
  `quality/presets`, the UI's `ui/<name>` and `i18n/<lang>` blobs) touches five places:
  `asset-pipeline/src/bake.rs` (PC/Web), `xtask/src/n64.rs` and `xtask/src/n3ds.rs`
  (after the mixer: write `{id:08x}.blob` and an index line), `memory.rs` (the plan),
  `watch.rs` and `xtask/src/project.rs`'s `watch` lists (live reload). The Web pack
  takes every baked blob already.
- **Generated data a game reads can ride the UI bake:** `asset_pipeline::ui::bake` returns
  every generated blob (screens, string tables and, since #60, `access/data`), and the
  PC/Web bake, the N64 and 3DS images and the memory plan all iterate it — one function,
  no five-place edit. Count it in `xtask/tests/cli.rs::assets_pc_bakes_the_repo_manifest`.
- **A player setting with a default must take the old code path at the default**
  (ADR 0027): multiply by exactly 1.0, keep the old theme, and put the setting in any
  cache key the old path has (the UI's layout key). Every golden then stays byte-identical
  and the change can be proven by running the existing goldens unchanged.
- **A setting the player changes at run time on every platform** (accessibility): a
  `Hosted*` struct in the core held by every backend (apply now, record a change), the
  host persisting after the frame (`take_*_change`), a forced env/URL value that is never
  written back, and nothing persisted on smoke or self-test runs.
- **Content the bake generates for a language** (the `i18n/<lang>` tables and
  `i18n/languages`, issue #59) goes through `asset_pipeline::ui::bake`, which every
  platform already calls; a manifest option resolved at load (`chars = "auto"`,
  `per_language` atlases) belongs in `Manifest::load` (`asset_pipeline::i18n::resolve`)
  so the bakes, the memory plan, the reports and the editor all see the same fonts.
- **When a runtime value changes what the layout measures** (the language's font, #59),
  route the layout and the draw through one function (`ui::draw::font_of`) and test
  that both use it, or overflow checks and pixels disagree.
- **A RON format an editor round-trips denies unknown fields**
  (`#[serde(default, deny_unknown_fields)]`): with only `default`, a misspelt field
  parses as the default and the next save drops it.
- **A new `ModelParams` field costs `EntityStore` capacity times its size** in every
  game struct. Measure the N64 self-test's stack (`check_stack`) after one.

- **An upgrade of an existing look ships off by default, behind plain-`f32` settings
  whose 0 runs the old arithmetic** (contact shadows, #86: `soft_growth`,
  `fade_distance`). Guard the new shader work with a uniform branch and make the old
  path's operations identical (same tap count, same spacing, a `× 1.0`), then prove it:
  write the frames (`TRINO_SHADOW_SHOTS`) from this branch and from the base commit in
  a separate worktree with its own `target/`, on the same GPU, and compare bytes. Not
  against the goldens: they were blessed elsewhere and differ by driver noise. And not
  with PIL's `getbbox` of an RGBA difference, which reads only alpha. Opt the one game
  that wants it in, and re-bless only that game's native golden.
- **Something the host identifies (a pad's family, #86) is a pure core function over
  what the host copies out** (`PadFamily::detect(name, usb)`), fed by the PC's glue
  (`PcInput::note_pad`) and a non-wasm parser on the Web (`keys::parse_pad_id`), exposed
  as a defaulted `Platform` method (`gamepad_family`, `None` on consoles). The tests then
  need no device: a table of real id strings per browser and per OS.

- **A service a store may back (achievements, #61, ADR 0029):** the core holds the
  logic in a `Hosted*` struct every backend owns, the `Platform` methods are defaults
  over two accessors (`services()`/`services_mut()`), and the store lives in the PC
  runner behind a trait with a mock (`StoreApi`/`MockStore`). On the consoles, state the
  player earns goes into **the game's** save (`pack_for`/`restore_*`), never a region the
  engine carves out of the EEPROM (it would move the save layout of every game).

- **A per-frame effect that redraws the frame (stereo, issue #63, ADR 0032):** record
  the `Renderer` calls, not their triangles, and replay them (`trino_core::stereo::
  StereoCmd` + `replay`). The core owns the command type and the replay, with slices as
  `Span`s into arenas; the backends own the `Vec`s, because the core has no `alloc`.
  - **Every top-screen method records at its top**, and replays start from a snapshot
    of the state the recording began with.
  - **A projection change belongs in `TnlContext`** (`with_eye`: out of line, no new
    field, a zero shift returns the context unchanged). Then the CPU T&L, the PICA200's
    `gpu_screen_matrix`, water, billboards and shadows all follow with no shader edit.
  - **Prove the default path byte for byte:** compare the frame with the call against
    the frame without it (`the_slider_down_is_the_mono_frame_byte_for_byte`). Prove the
    effect by mutation: a flipped center sign, no eye move, no layer shift and a right
    eye equal to the left each fail the `stereo` step.
- **Instrument a new stage with the trace** (issue #62, the `profiling` skill):
  `trino_core::zone!("name")` at its boundary (never inside the T&L), a counter per frame
  for its work. Out-of-line code that only a `--trace` build needs goes behind
  `if trino_core::trace::ENABLED` into an `#[inline(never)]` function, so the release
  build's code doesn't change (`build n64` checks the hot symbols).

- **A full-screen pass that needs a float scene (post-processing, issue #64, ADR 0033)**
  reuses the render scale's split and scene targets (`SceneTargets` has a format) and an
  `Rgba16Float` twin of every pipeline writing the scene's color (`post::HdrSet`, built
  on first use or by a precompile job). Off, nothing is allocated: prove it with "a frame
  after a post frame equals one before it" (`post_off_is_the_old_frame_byte_for_byte`).
  Hold the shader to a no_std CPU reference per mode (`trino_core::post::tone`, both T&L
  paths), and give the consoles a Baked tier (bake-time data plus a cheap run-time
  stand-in, `Glow`) checked by the same self-test step on every target, with mutations
  for each tier's half (no LUT, an ungraded mesh, no halo sprite).
- **A per-frame effect a game drives from gameplay** (the speed blur, ADR 0033 §7) gets
  its own defaulted `Renderer` method cleared at `begin_frame`, not a field in a struct
  scenes author (`PostSettings` is in scene RON, codegen, the inspector and every game's
  literals). Put it in an existing full-screen pass rather than a new full-size target
  (an iGPU pays a full-size target like the scene); a long blur is two steps, a
  half-size gather of the longest sub-streak then a few taps of it, held to a one-pass
  CPU reference over a whole frame (`speed_blur_streaks_toward_the_center_like_the_cpu_reference`,
  with a mirrored-center reference that must miss). Measure its cost with the post
  bench's paired blocks (`post_bench::speed_blur_cost_and_shots`).
- **A pass that reads a multisampled depth many times per pixel** copies it once first (the
  occlusion, ADR 0137: an `R32Float` of the depth's size; an integrated GPU pays for
  every read of the multisampled target). One read per pixel needs no copy. Whatever holds
  a bind group over that depth joins `PcRenderer::forget_msaa_depth`. A pipeline only one
  setting draws with is not built in the pass's constructor (the post stack builds every
  effect's pass with its set): build it at first use and have the effect's precompile job
  warm it (`ao::DepthCopy`). Size such targets by the depth they read, not the frame, so
  dynamic resolution's steps allocate nothing.
- **A full-screen pass that reads the depth** (the atmosphere, ADR 0048) rides the AO's
  split (`keep_depth`, the multisampled depth's first sample, WebGL2's nearest sampler
  through `depth_as_float`) and is held to a no_std CPU reference per pixel on both T&L
  paths. On the iGPU such a pass is bound by the blend's read and write, not its math:
  `discard` the pixels it would not change. Time it with the trace's GPU zones (a
  `zone` mark per pass, `--features trino-core/trace`) and keep the GPU busy while you
  do (a wait every third frame): an iGPU idle between frames drops its clock and doubles
  every pass. A blur toward a point (sun shafts) needs a defined value for its samples
  off the picture, or a blocker crossing the edge flickers every ray; reduce such a blur's
  resolution by the 3D's allocation (`scene_extent`), never the size in use, so dynamic
  resolution doesn't switch it mid-run.

- **A feature whose output is a value the backends already consume needs no backend
  code** (issue #65, ADR 0034): an animation graph hands them an `AnimRef`, foot IK rides
  inside it and is solved in `Mesh::pose`. Grow the value (`AnimRef::over`, `::ik`) with
  always-initialized fields (no `Option` of floats on the N64) and prove the default is
  bit-identical (`IkPose::NONE`).
- **Code is RAM on the N64, and the base console (no Pak) is where it runs out.** #65's
  animation code (68 KB before its trims, 18 KB after) plus a 17 KB model at boot left the
  self-test's late `Box<ShowcaseGame>` (43 KB) without a hole: `memory allocation of 43040
  bytes failed`, then `display_init` asserts. Also look for dead data a runtime branch keeps
  linked (the showcase's PC scene table, 40 KB, until `nodes()` named only `NODES_N64` on
  the N64), and use `#[cfg_attr(any(target_os = "none", target_os = "horizon"),
  optimize(size))]` on big cold functions (stable on the consoles' nightly). Run `cargo xtask test n64 --expansion-pak both`, compare
  `mips64-elf-size` and `nm -S` with the main branch's ELF (a sibling worktree's
  `target/n64/trino.elf`), put new test-only models in their own asset group (the strider:
  `[groups.strider]`, loaded inside `selftest::asset_groups`), and read validated blobs
  with panic-free readers (`get(..).map_or(0, ..)`: no bounds-check panic site per read).

## 2. Backends, in matched pairs

- The FFI goes through the shims only: `crates/platform-n64/shim/trino_shim.c` with
  `src/ffi.rs`, and `crates/platform-3ds/shim/trino_shim_3ds.c` with `src/ffi.rs`.
  - At most 4 scalar or pointer arguments; no by-value structs; no variadics.
  - **No scalar float after an integer argument.** Pass 16.16 fixed point as `u32`,
    or a pointer to floats. On the N64 a float in that position arrives as garbage,
    with no error from the compiler or the linker. The 3DS follows the same rule so
    the backends stay symmetrical.
- Decode what a shim returns (packed bits, fixed point) in a pure module gated
  `#[cfg(any(target_os = "none", test))]` (N64) or `"horizon"` (3DS), so host
  `cargo test` covers the mapping: `crates/platform-n64/src/pad.rs` and
  `crates/platform-3ds/src/pad.rs` do it for the joypads. New data in an existing
  return value goes in unused bits (the N64's C buttons sit at bits 16..19, clear
  of the `Button` discriminants), which needs no new FFI function.
- The PC backend (`crates/platform-pc`) is the reference. Anything visual must match
  the N64 look (`build-n64` › Console output conventions).
- **The Web gets the PC renderer for free** (`crates/render-wgpu`, issue #47): a renderer
  feature is a Web feature. Check it on WebGL2 too: a shader that reads depth goes through
  `depth_as_float`, a new pipeline in the scene pass needs no `sampler2DMS` (no MSAA
  there), and `cargo test -p trino-render-wgpu webgl2` translates every shader to GLSL ES
  3.00. A new `Platform`/`Audio`/`Input` method needs its `crates/platform-web` side (the
  self-test runs in browsers: `cargo xtask test web`).
- **A shader that reads a depth texture raw breaks only on WebGL2**, at translation (naga
  has no GLSL for a depth `textureLoad`) or silently (a sampler-less read returns 0). Bind
  the view again as unfilterable float with a nearest sampler (`depth_as_float`,
  `shadow_map::map_read_as_float`), add the shader to
  `webgl2_shaders_translate_to_glsl_es_300`, and when the feature is off in every web
  golden, opt castle64 in for one local `cargo xtask test web --browsers chromium` and
  compare the WebGL2 and WebGPU frames in `target/web-test/` (then revert).
- **A setting only the PC and the Web can change** (quality presets, #55, ADR 0023): a
  default `Platform` method that returns the console's fixed value (no-op setters,
  `None` info), and one host-side struct in `crates/render-wgpu` that both `PcPlatform`
  and `WebPlatform` hold (`quality::HostedQuality`), so the two hosts can't drift. Smoke
  runs, `?frames` and the self-test pin a deterministic value (High), never the
  machine's: goldens must not depend on a bench.

- **Content that arrives late must not replay a whole warm-up** (ADR 0123). Asking every
  earlier request again when the first palette loaded built its pipelines for every setting,
  about 100 s of frames on a browser's software WebGPU. Build for the settings frames draw
  with (`PcRenderer::before_palette`, `precompile_plan`); a new request names all it wants.
- **Two families of one shader share its code in one file** (`surface_common.wgsl`). A
  function each module copies drifts in a merge with no conflict marker, and only a run
  that builds every variant sees it (`every_surface_and_palette_variant_builds`).
- **A new render pipeline on the PC/Web** (issue #101, ADR 0031):
  - **Create it through `renderer::pipes::render(device, desc)`**, never
    `device.create_render_pipeline`. That hands it the persistent pipeline cache and
    counts it (`PcFrameTimes::pipelines`, `TRINO_FRAME`'s `pipes=`). Build it under the
    renderer's `pipes::scope(&self.pipe_entry)`; an unscoped build counts as
    `unscoped`, which the precompile test holds at 0. Never key renderer state on
    `wgpu::Device ==`: the id repeats across instances.
  - **If the pass is built lazily** (on first use inside a frame), give it a
    `precompile::JobKind`, a line in `precompile_plan` and `warm_install`, and a
    `self.warm_wait(kind)` before its lazy site. Otherwise
    `precompile.rs::a_full_warm_up_leaves_nothing_to_compile_in_frames` catches the
    hitch: add the new toggle to its `toggle_everything`.
  - **A set of pipelines of one target is a `family::Family`** (ADR 0113), never an array:
    a draw builds the slot it binds (`family.get(i)`), nothing else. Don't walk its slots
    to collect references (that builds them all). Give its job `JobKind::families() ==
    true`, an arm in `families_of`, `adopt` where a built one meets a frame's, and add
    `self.unfilled(job, float)` to the plan: "the pass is there" no longer means "built". List
    its job in `family_jobs`, or a family a frame opens outside the requests is never filled.
  - **Never build it eagerly in `PcRenderer::new`**: eager creation crashed parallel
    headless tests on RADV (#94).
  - **A job builds from cloned handles (`Inputs`)**, and the render thread installs the
    result. A pass whose bind groups must match a layout creates that layout on the
    render thread first (the CVD pass).
- **Work spread over CPUs** (bakes, loads, console shader assembly; #101):
  - use the one budget (`trino_core::ThreadSetting`, `auto` = all − 1, at least 1);
  - use `asset_pipeline::par::map_ordered` (results in input order), so N threads give
    the bytes, report and errors of 1. The tests compare 1 against N.
  - GPU and audio uploads stay on the render thread, in order (`BundleLoad::step_many`
    decodes; the loader installs).
  - The per-frame CPU T&L pool is a separate knob (`TRINO_PC_TNL_THREADS`).
- **Measure shader compile time with the driver's disk cache off**
  (`MESA_SHADER_CACHE_DISABLE=true`, `__GL_SHADER_DISK_CACHE=0`), or a second run
  measures Mesa's or NVIDIA's cache (`precompile_bench`). Report naga's time apart from
  the driver's: a pipeline cache only removes the driver's.

## 3. Tests: every layer, one feature

| Layer | Where | Notes |
|---|---|---|
| Unit tests | next to the code (`#[cfg(test)]`) | core uses std in tests |
| Format round trip | bake ↔ parse, byte for byte | hand-built blobs in core tests too |
| **Console step** | `examples/castle64/src/selftest.rs` | one `TRINO_STEP:<name>`; the same code runs on PC (`xtask/tests/engine_checks.rs`), in ares and in Azahar |
| Pixels | PC goldens (`--bless` only if intended); N64 golden through `test n64` | perf-only changes must leave goldens byte-identical |
| Editor | `crates/editor/src/ui_tests.rs` for new panel flows | `widget_info` on hand-painted widgets |

- **A new binary format or player file gets a fuzz target** in the same PR (the
  `robustness` skill › Adding a format): `crates/fuzz/tests/targets.rs::
  every_binary_format_has_a_target` fails on a magic no target names. Validate at
  parse (load time), never in the hot path, and use checked arithmetic for every size
  product: the consoles' `usize` is 32 bits.
- A self-test step must **assert** what the feature does: probe pixels, read back
  bytes, compare counts. A step that only calls the API and prints proves nothing.
  Then break the feature on purpose (one line in the PC backend) and make sure the
  step fails. The first `dual screen` probes passed with a wrong projection.
- **A step that probes pixels draws through `selftest::probe_frames`** (a `ProbeScene`,
  `ProbeDraw`s with prebuilt `ModelParams`, the probes): one size-optimized copy of the
  draw-three-frames-then-read loop. A closure per step inlined it at each call and the
  three Bongo-Kart steps (`additive`, `light terms`, `lut mix`) cost 12 KB of N64 text,
  which the base console's heap paid: `memory allocation of 10168 bytes failed` at the
  micro scenes (2026-11-23). Measure a new step with `mips64-elf-nm -S --size-sort -C
  target/n64/trino.elf | grep selftest`.
- **A feature only some backends have gets a capability report, and the step holds each
  backend to it** (`Audio::audio_features`, ADR 0044): the `audio control` step checks a
  bus filter reads back exactly where `bus_filter` is true and is absent elsewhere, and
  skips nothing silently. A step that reads an `Option<f32>` from a backend whose
  default returns `None` goes through an out-of-line `plain(v, sentinel)` before any float
  math or compare (the N64's uninitialized-payload trap); compare float payloads by
  `to_bits()` when you must.
- **A capability a console refuses is a measured decision, not a silent default** (ADR 0061): time the
  only version the console could run with a throwaway probe in `apps/n64` (`runtime::now_us()` around the
  loop, printed as a `TRINO_AUDIO_COST:` line, read from CI's ares log), put the numbers in the ADR and the PR,
  and take the probe out again: the 4 MB tier has the least heap slack and code in the ROM shrinks it. The
  ADR names the pattern a game uses where the feature is false; the backend reports it in the features struct
  and the step holds it to that (`features_read_back`).
- **A value every target must reproduce is derived outside the code it checks** (the
  `sim helpers` step's `RNG_HASH` and `FIXED_STEP_HASH`, issue #182): re-implement the
  published algorithm and the hash in a few lines of Python, compute the constant there, and
  pin it. Recording it from the Rust code under test would pin a bug on every target.
- A step that times something on every target takes a clock (`now_us: u32`, wrapping) per
  frame and compares ratios with slack, not exact lengths: the browsers' frames are
  uneven and the N64 detects an end a frame late.
- A step that probes pixels must still run its logic where `read_screen_pixel` is
  `None` (the browsers): return `Ok(false)` ("probe skipped") after the non-pixel checks
  instead of skipping the whole step (`ui_layout` taps the touch screen either way).
- Tests that change the cwd or the environment (`set_current_dir`, `set_var`) race
  with other tests in the same binary. Mark them `#[ignore]` and run them alone
  with `--test-threads=1`, as the editor UI tests do, or don't touch global state.
- Tests that spawn `cargo` should reuse this workspace's `target/`
  (`CARGO_TARGET_DIR`), or they rebuild the world.
- **A new light or surface term on the PC's GPU T&L gets an oracle test on a subdivided
  mesh** (`tnl_oracle::compare`, Bongo-Kart #181's rim light). A per-vertex color that
  changes across one big triangle crossing the guard band differs between the two paths
  by design (clipped polygon vs whole triangle): a 9 m two-triangle floor read 11/255 off
  and 1 % of pixels, a 18×18 grid matched at 0.000/255. Derive a pixel probe's expected
  value from the geometry (the normal the camera sees there), never from "half".

### Tuning a deterministic game sim (Solid Eleven, issue #86)

- Fixed-seed statistical tests (`sim/balance.rs`, the AI sample) sit near their
  limits: any sim change reshuffles every seed. Measure on bigger tuning samples
  first (`cargo test -p solid-eleven --release print_big_metrics print_press_duel
  print_side_bias -- --ignored --nocapture`, 60 to 400 matches, seconds in release),
  then pick constants that pass *every* fixed-seed test at once.
- Measure a one-sided behavior (pressing, a keeper's rush) as a duel: one side
  with it, the same clubs without, sides swapped every other match
  (`press_duel`, the test-only `Match::urgency_test`). Shares that alternate by
  construction (possessions won) stay at 50 %; use territory, possession, fouls.
- Prove a "no teleport" change with a whole-match per-tick step bound and run that
  test on the old code once (a scratch `git worktree` with its own `target/`): it
  must fail there.
- Evidence for motion: a top-down trace (one dot per tick per player) shows a
  jump as a gap; `xtask/tests/solid_eleven_gameplay_shots.rs` writes them.

## 4. Verify on every platform

1. The `test-all` gates: fmt, clippy `-D warnings`, `cargo test --workspace` (with a GPU).
2. Console type-checks (the nightly commands in `test-all`). Host `cargo check`
   proves nothing for cfg-gated console code.
3. `cargo xtask test n64` and `cargo xtask test 3ds` (`run-emulator`). When render
   or T&L code changed, quote the `test n64` perf table before/after and bless the
   baselines (`n64-performance`); a change in `perf_budget`'s work counters is a
   cost decision, say so in the commit. A change that touches memory, boot or the
   asset index boots both tiers: `--expansion-pak both`, `--new3ds both` (CI does).
4. `cargo xtask scene check` when content changed.

The emulators catch what PC tests can't:
- **ABI bugs**: the float rule above was found by the audio self-test.
- **16-bit z-fighting**: the ares golden caught the showcase pond 2 cm above the ground.
- **Output mismatches**: PC rounded where the RDP truncates; the ares golden and
  `n64_parity` caught it.
- **Rasterizer semantics**: the 3DS drew 3D with citro2d's one-depth-per-triangle,
  so floors covered characters. PC/N64 z-buffers hid it; the `occlusion` step
  (pixels read back on every target) fails on it. A new backend path that changes
  depth, blending or interpolation needs a read-back step like that.
- **Stack overflows**: the N64 main stack is 64 KB. A ~22 KB game struct built by
  value inside the self-test overflowed it and hung the ROM at random; PC (8 MB
  stacks) and the 3DS (256 KB) never notice. `check_stack` fails the N64 self-test
  above 60 KB. Keep big values out of long-lived frames (`run-emulator` › N64 stack).
- **State leaking between users of a renderer**: castle64 rendered with the
  showcase's fogged light on consoles; `n3ds_parity` caught it. Games set their
  own camera and light every frame.

## 5. Record it

- **ADR:** a format, ABI or convention decision gets a section in an ADR. Extend the
  current one, or write `docs/adr/000N-*.md`.
- **`docs/BACKLOG.md`:** move the item to Done, with its commit and how it was
  verified. Write any **deviation** from the item's wording plainly, and add the
  follow-ups the work surfaced to the ranked list.
- **AGENTS.md:** the Current state section and the Commands block; add a Pitfall when
  something cost real time.
- **README:** only when the feature is user-visible.
- **Skills:** the skill a future agent would open for this kind of work. See the
  closing step.

## 6. Commit

- One commit per backlog item, so a reviewer can revert one feature cleanly. If two
  items had to share a commit, say so in the BACKLOG Done table.
- To compare against the base commit, use `git worktree`. Never `git stash` a dirty tree.
  Give the worktree its own `CARGO_TARGET_DIR`: sharing this one makes the two
  checkouts' path crates overwrite each other's rlibs (same metadata hash), and the
  branch then fails to compile until its sources are touched (2026-10-19).
- Commit locally. Push or open a PR only when the user asks.

- **A limit a platform holds in a constant is a `Caps` field, and its stack arrays follow
  the build** (issue #178): `MAX_JOINTS` stayed 32 for the consoles while the PC and the
  Web grew to 128, so every pose buffer, offset table and bit set is sized by
  `POSE_JOINTS` (a build-time constant) and typed by `JointBits`. Grep for the old constant
  across `crates`, `xtask`, `examples` and `fuzz` before the first build: the type errors
  come from places a plain `cargo check` of one crate never reaches.

## Closing: the knowledge loop (mandatory)

Before you report done, ask: *what did this cost that the next agent should not pay
again?* Then write it down:
- **A trap with an obvious-in-hindsight fix:** a Pitfall line in AGENTS.md, plus a
  line in the closest skill.
- **A procedure:** the skill that owns it (`build-*`, `run-emulator`, `ci`,
  `test-all`, …). Create a new skill in `.agents/skills/<name>/SKILL.md` when no
  skill fits.
- **Then:** `cargo xtask agents sync`, add any new skill to the AGENTS.md table
  (`agents_sync` fails CI otherwise), and rerun `cargo test -p xtask --test agents_sync`.

Each skill states facts verified in this repository, with the command that proves
them. If a skill turns out wrong, fix it in the same session.

## Physics (#66, ADR 0035)

`trino_core::physics` is core-only, so no backend code is needed. The facts below are
verified by `crates/core/tests/physics_{world,controller}.rs` and the self-test's
`physics` step.

- **Every grid query equals its scan reference** (`overlap_solids`, `raycast_solids`,
  `shape_cast_solids`):
  - ties go to the lowest index;
  - a short output buffer keeps the lowest indices;
  - a new query on `StaticWorld` gets the same equality test on the 500-solid venue.
- **`CharacterController` with every option off is `move_aabb` bit for bit**
  (`with_options_off_the_controller_is_move_aabb_bit_for_bit`). That is what moved
  castle64 onto it with no golden or perf counter moving:
  - keep the `Solid` arm of `move_body` op-for-op;
  - put a new behaviour behind an option that is off by default.
- **Meshes reach the controller as `&[&dyn MeshQuery<S>]`, never as a generic parameter.**
  A generic `M` compiled one 8 KB `step` per mesh type. Three of those, plus the rest of
  the physics code (~86 KB of `.text`, which lives in RDRAM), cost the base N64's
  self-test its last 44 KB block: `memory allocation of 44200 bytes failed` at the
  water perf scene's `ShowcaseGame` box.
- **The base N64 heap is at the edge.** Check new game-state fields and new code size
  against the base tier (`cargo xtask test n64 --expansion-pak off`), not only the
  default Pak run.
  - The gate is `check_heap`: 128 KB free after the perf scenes. Main had ~157 KB free
    on 2026-10-25.
  - Compare `TRINO_MEM: … heap_total=` with main's CI log (`gh run view --job <n64 job>
    --log`).
  - Diff the symbol sizes with a main build: `git worktree add ../main-x origin/main`,
    `cargo xtask build n64 --selftest`, then `mips64-elf-nm -S --size-sort -C` in the
    `trino-n64` image.
  - Levers that worked:
    - console `#[cfg_attr(any(target_os = "none", target_os = "horizon"),
      optimize(size))]` on cold code;
    - concrete trait impls instead of generics shared by several crates;
    - no `sort_unstable` on small buffers;
    - no big `static` templates (`ShowcaseGame::write_blank`).
- **Turned boxes (#181, ADR 0035 §16–§24):** `Solid::yaw` holds a box's turn about Y, and
  `Solid::aabb` stays its *bounds* (today's bits).
  - Every exact query moves the query into the box's frame (`Yaw::to_local`,
    `dir_to_local`), runs the aligned test and turns the normal back, **after** a bounds
    test: that cut is what keeps the grid equal to the scan, since a grid lists a solid
    by its bounds. `cast_yawed` refuses when the swept bounds do not touch the solid's.
  - `box_turn` classifies a matrix (`Aligned`, `Yawed`, `Tilted`, `Sheared`); a quarter
    turn is `Aligned` (`YAW_EPS` 1e-4: the core's `sin(π)` is ~1e-6).
  - The controller, `Surface<S>` and `cells_under` read the bounds on purpose: do not
    route a turned solid through `MeshQuery` or the controller without a new surface
    kind (it has no ceiling).
  - Penetration (`penetration.rs`): `Some` exactly when `overlaps_shape` is true; ties in a
    fixed axis order; meshes one contact each; a triangle pushes toward its front.
    `ShapeHit` stays as it is (`PHYSICS_CAST_HASH` hashes its fields).
  - The new tests compare two engine paths with `==` and analytic numbers with 2e-3, and
    the self-test's `physics` step turns the venue **in the same array** (the N64's
    stack) and fails the base console past 2x scanned / 3x gridded rays.
  - The console numbers (ADR §23) need `cargo xtask test n64|3ds`; without the toolchains
    say so in the report and leave the cells "not measured".
- **Generic over `Scalar` (`f32` / `Fx`)**: only the instantiations a game uses are
  compiled, so castle64 pays for `f32` only.
  - Range: Fx products must fit in ±32 767, so keep fixed-point levels small or scaled.
  - The course hashes are pinned in `castle64::selftest::{PHYSICS_HASH,
    PHYSICS_FX_HASH}`, and ares, Azahar (New and old) and the PC reproduce them.
  - The f32 path is cross-target exact because Rust never contracts to FMA and the
    core's `sqrt` is bit-defined. Never call `f32::sqrt` or `mul_add` in physics.


## Players, recordings, netplay (#67, ADR 0036)

- **A per-player input is a `Platform` method over a `Hosted*` struct**
  (`HostedPlayers`), never a new `update` argument. The hot-reload ABI keeps its
  signatures; player 0 is the `input` already passed. Every backend's host publishes it
  before the update, test fakes report `NONE`, and the game's requests come back to the
  input's `Seats` after the frame.
- **Prove "one player is unchanged" by construction:** with `max` 1, `Seats` folds every
  device through `InputState::merge`, which reproduces the old `merge_pad`, and the old
  input tests run unchanged.
- **The cheapest cross-platform gate is a self-test step that replays a PC recording.**
  It runs on every target CI already boots. Make the step re-record too and compare the
  bytes in the harness: that checks the console's recorder, its hashes and its channel
  in one go. castle64's `replay` step does this.
- **A `Game` method a host calls through the hot-reload boundary needs an export**
  (`trino_game_state_hash` …) and a `GAME_API_VERSION` bump. `apps/pc`'s reload build
  wraps the export in a `Game` (`HotGame`), and `headless::DynGame` forwards by hand: a
  method missing in either is silently its default.
- **A host call that lets a game write its save waits for the game's first update** on the
  player's own platform: the save is read there. Before it, or online (`Neutral` has no
  save), the state is the empty one and the write erases progress (`Game::closing`, ADR
  0072). Test it as "save 42, open, close, still 42".
- **A watchdog starts its killer before it prints:** the thread that hangs may hold stderr.
- **A std crate the hosts share but the platform crates may not depend on** (ggrs,
  sockets) gets its own name rule in `dep_graph.rs` (`trino-net`: core only) and plugs
  into `trino-runner-pc`, `apps/web` and the editor.
- **Measure what a feature would cost on a console before writing its transport.** The
  3DS local-wireless evaluation is `rollback_cost` on the hosts, logged by the football
  template's self-tests. Azahar doesn't time the 3DS's clocks, so say so beside its
  numbers.
