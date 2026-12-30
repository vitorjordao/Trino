# Architecture

This page explains how Trino is put together and why. The decisions behind each part are
in the [ADRs](adr/); the full rules and pitfalls are in [AGENTS.md](../AGENTS.md).

New here? [LEARNING_PATH.md](LEARNING_PATH.md) is an order to learn the engine in,
[FEATURES.md](FEATURES.md) a tour of what it does, and [COOKBOOK.md](COOKBOOK.md) which
API to use for what.

## Layers and the dependency rule

<img src="media/diagrams/dependency-rule.svg" width="760" alt="Diagram: the game crate depends only on trino-core; render-wgpu depends on trino-core; platform-pc and platform-web depend on render-wgpu and trino-core; platform-n64 and platform-3ds depend on trino-core; trino-net depends on trino-core and is used only by hosts; apps glue a game to a platform." />

*Arrows point from a crate to what it depends on. Hand-written SVG
(`docs/media/diagrams/dependency-rule.svg`); `xtask/tests/dep_graph.rs` enforces it.*

```
game ──► trino-core ◄── trino-platform-{pc,n64,3ds,web}      apps/* glue them together
                  ▲
                  ├──── trino-render-wgpu ◄── trino-platform-{pc,web}
                  └──── trino-net ◄── runner-pc, apps/web, the editor, xtask
```

| Crate | Role |
|---|---|
| `crates/core` (`trino-core`) | Traits (`Game`, `Renderer`, `Platform`, `Audio`, `Input`), math, the software T&L, physics, text, scenes as data. `no_std`, zero dependencies |
| `crates/game-api` | The stable boundary for hot-reloadable game dylibs on PC (`export_game!`) |
| `crates/platform-pc` | winit window, cpal audio, gilrs pads, the save file; draws with `trino-render-wgpu` |
| `crates/render-wgpu` | The wgpu renderer the PC and the Web share: the console-simulation profiles, strict mode, the CPU and GPU T&L paths, WebGPU and WebGL2 ([ADR 0019](adr/0019-web-target.md)) |
| `crates/platform-web` | The browser backend (`wasm32-unknown-unknown`): canvas, Web Audio, keyboard/pointer/touch/gamepad input, `localStorage` saves, asset packs, KTX2 transcoding |
| `crates/platform-n64` | libdragon backend through a C shim, and the RSP overlay (`shim/rsp_trino.S`) |
| `crates/platform-3ds` | libctru, citro2d and citro3d backend through a C shim |
| `crates/asset-pipeline` | Bakes masters into each platform's formats; glTF and fake objects into TMDL |
| `crates/scene` | Scenes, prefabs and materials (RON): load, migrate, resolve per platform, export to code |
| `crates/editor` | The egui editor |
| `crates/runner-pc` | A ready-made PC host for standalone projects |
| `crates/golden` | Golden images: compare with a committed PNG, bless; shared by xtask and games' tests |
| `crates/net` (`trino-net`) | Rollback sessions over ggrs: UDP, WebRTC, a simulated network, the lobby. Hosts use it; games see only `Platform::players` ([ADR 0036](adr/0036-players-replays-netplay.md)) |
| `crates/trace` (`trino-trace`) | Host-side trace tools: `TRINO_TRACE` logs to Perfetto JSON, statistics, diffs ([ADR 0030](adr/0030-unified-profiler.md)) |
| `apps/{pc,n64,3ds,web}` | Thin binaries that join a game to a backend (`apps/web` is a wasm module and its page) |
| `xtask` | The single entry point for building, running, testing and baking |

The rule that holds it together:

- `trino-core` has **zero dependencies** and stays `no_std`, so it compiles for MIPS bare
  metal (N64) and ARM (3DS) unchanged.
- Game crates depend only on `trino-core` (and `trino-game-api`). No external crates.
  A game that builds for PC therefore builds for both consoles.
- Platform crates may use external crates, but within the workspace only `trino-core` and
  the renderer the PC and the Web share (`trino-render-wgpu`, which itself depends only on
  `trino-core`). libdragon, libctru, wgpu and web-sys types never appear in the core or in
  game code.

`xtask/tests/dep_graph.rs` checks this on every `cargo test --workspace`. Game crates
start with `#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]`: std
exists on PC only for the dylib's panic handler, and game code never calls std APIs.

Console FFI goes only through the C shims (`crates/platform-{n64,3ds}/shim/` with the
matching `src/ffi.rs`), with at most four scalar or pointer arguments per call. On the N64
that is an ABI requirement: Rust compiles to o32 and libdragon to o64
([ADR 0002](adr/0002-n64-abi-o32-staticlib.md)).

## The N64 is the design ceiling

If a feature cannot work on the N64, the engine does not expose it. Two things follow:

- **No free shaders.** The pipeline is chosen by `Material::{Sprite, VertexLit}`, and a 3D
  surface is plain data, `ModelParams`: tint, emissive, `Shading::{Gouraud, Flat, Unlit}`,
  double-sided, texture (scrolling, clamped), filter, detail layer, gloss, decal, animation
  pose, a palette for color slots. The engine evaluates it the same way on every target. A few fields refine the
  picture only where there is the hardware for it (surface layers, emissive strength, metal)
  and leave the consoles' frame as it is.
- **Budgets are explicit.** `Caps` in `crates/core/src/caps.rs` holds each console's limits
  (the N64's 4 KB TMEM, its 2 KB EEPROM save, the local-light tier). The PC's strict mode
  (`TRINO_STRICT=1` or `PcRenderer::set_strict`) panics with an actionable message when
  content exceeds the simulated console's `Caps`, including the estimated N64 3D time.
- **One console, two hardware tiers.** The N64 with the Expansion Pak and the New 3DS
  have tables of their own (`Caps::N64_EXPANDED`, `Caps::N3DS_NEW`), detected at boot
  (`Platform::hw_tier`). One ROM or app carries both tiers' resolved content; the design
  ceiling stays the base console ([ADR 0020](adr/0020-console-hardware-tiers.md)).

Where a platform can do more, it does it behind the same API, chosen by its tier. Local
lights are the example: per pixel on PC, per vertex on the 3DS and the N64, with fewer
lights on the N64 ([ADR 0010](adr/0010-local-lights-per-tier.md)).

## One frame

Every host (the `apps/*` binaries, `trino-runner-pc`, the console hosts behind
`n64_main!` and `n3ds_main!`, the Web's `run_game`) drives the same loop. It pumps the
asset loader for `Caps::load_budget_us`, polls input, calls `Game::update_with` (the
simulation) and then `Game::render`, where the game talks only to the `Renderer` trait.
Consecutive 3D draws form a depth-sorted batch; at each flush the core decides, per draw,
which path it takes on this machine, and the backend rasterizes and presents.

<img src="media/diagrams/frame-lifecycle.svg" width="760" alt="Diagram of one frame: the host loads and polls, the game updates, the game renders through begin_frame, camera and light, 3D and 2D draws and end_frame; the batch flush picks a path per draw; the backend rasterizes and presents. Notes list the per-frame rules and the path checks per platform." />

*One frame and the rules it carries. Hand-written SVG
(`docs/media/diagrams/frame-lifecycle.svg`).*

The path a 3D draw takes is decided in the core, by one function per platform, so the
editor, `cargo xtask scene budget` and strict mode predict it without the hardware:

<img src="media/diagrams/platform-paths.svg" width="760" alt="Diagram: one draw_model call goes through rsp_check on the N64, gpu_check on the 3DS and pc_gpu_check on the PC and the Web; accepted draws run on the RSP overlay, the PICA200 vertex shader or a WGSL vertex stage, rejected draws on the core's CPU T&L." />

*Where one `draw_model` call runs. Hand-written SVG
(`docs/media/diagrams/platform-paths.svg`).*

## One API, four platforms

The game calls the same traits everywhere; what runs underneath is each machine's own
hardware. Numbers are from `Caps` ([`crates/core/src/caps.rs`](../crates/core/src/caps.rs))
unless a source is named.

| Subsystem | PC (native) | Web | N64 | 3DS |
|---|---|---|---|---|
| 3D vertex work | WGSL vertex stage for most draws; the rest on up to 8 CPU workers past 2048 triangles ([ADR 0016](adr/0016-pc-hardware-tnl.md)) | the same renderer; the CPU T&L on one thread ([ADR 0019](adr/0019-web-target.md)) | Trino's RSP overlays for most draws, the rest on the 93 MHz CPU ([ADR 0007](adr/0007-n64-rsp-tnl.md), [0018](adr/0018-n64-rsp-coverage-and-water.md)) | the PICA200's vertex shader for static meshes, the rest on the ARM11 ([ADR 0012](adr/0012-console-hardware-paths-and-honest-n64-timing.md)) |
| Rasterizer, depth | wgpu (Vulkan, Metal, DX12; OpenGL where there is none, without MSAA), `Depth32Float`, opt-in 4× MSAA | WebGPU or WebGL2 (no MSAA on WebGL2) | the RDP, 16-bit z buffer (18-bit z compressed), 16-bit color | citro3d, 24-bit depth, per-vertex depth |
| Picture | the window, over the quality preset's render scale | the canvas | 320x240 | 400x240 top + 320x240 touch screen |
| Local lights | per pixel, 8 | per pixel, 8 | per vertex, 2 | per vertex, 4 |
| Shadows | shadow map | shadow map | blobs, 2 planar casters a frame | planar, stencil-merged |
| Ambient occlusion | screen-space | screen-space | baked into vertex colors | baked |
| Post-processing | HDR stack (`Full`) | `Full` | baked grading, glow billboards | baked |
| Animation per pose (`anim_layers`) | 4 layers / 12 clips | 4 / 12 | 1 / 3 (Expansion Pak: 2 / 6) | 2 / 6 (New 3DS: 4 / 12) |
| Audio decode | Ogg Vorbis in software | Ogg Vorbis, Web Audio | VADPCM on the RSP, libdragon's mixer ([ADR 0021](adr/0021-audio-pipeline.md)) | DSP-ADPCM on the DSP, free of CPU |
| Asset bundles | LZ4, 8 ms of loading a frame | LZ4 bundles beside the game's pack, 8 ms | libdragon `mkasset` levels, 4 ms | LZ4 decoded on the worker core, 6 ms |
| Saves | two slot files, 1 MB | two `localStorage` keys, 1 MB | the EEPROM's two halves, 2048 bytes | two slot files on the SD card, 64 KB |
| Threads | the thread budget (`auto` = all CPUs − 1, [ADR 0031](adr/0031-shader-precompilation-and-thread-budget.md)) | one (the engine doesn't use wasm threads) | one CPU | one core, plus the worker (`trino_platform_3ds::worker`): a 30 % share of core 1 on an old 3DS, core 2 on a New 3DS |
| Quality | Low…Ultra, auto-detected | Low…Ultra, phones start Low | fixed | fixed (New 3DS: Medium) |
| Stereo | preview in the 3DS profile | — | — | the top screen, per eye |

What each machine brings, and where it stops:

- **N64.** 4 MB of RDRAM (8 MB with the Expansion Pak, the same speed) holds code,
  framebuffers and the heap together: on the base console a feature's code comes straight
  out of the self-test's free heap (AGENTS.md › Pitfalls). Textures go through 4 KB of
  TMEM, half of it a palette's for CI formats, and the largest side is 256. The RSP is
  the strength: Trino's own microcode transforms and lights most draws (castle64's hub
  went from 38.0 to 13.1 ms in the same ROM, [ADR 0007](adr/0007-n64-rsp-tnl.md)); the
  93 MHz CPU affords roughly 550–650 source triangles of CPU T&L in a 30 fps frame, and
  strict mode caps the estimated 3D time at 50 ms. The main stack is 64 KB and the
  I-cache 16 KB, which the build guards (`check_stack`, the `tessellate_joints` size
  check). A 16 Kbit EEPROM is the save. The TV-safe area keeps UIs 16x12 px in.
- **3DS.** 64 MB of application memory for a `.3dsx` and a 6 MB texture budget make RAM
  the easy part; the ARM11 at 268 MHz is the limit, which is why static meshes go to the
  PICA200's vertex shader. The New 3DS runs at 804 MHz with a 2 MB L2 and a second
  application core (the worker that decodes bundles and streams audio), so crowds and
  particles double (`Caps::N3DS_NEW`, [ADR 0020](adr/0020-console-hardware-tiers.md)).
  Two screens (the bottom one touch), a stereoscopic top screen
  ([ADR 0032](adr/0032-stereoscopic-3d.md)) and a DSP that decodes audio for free.
- **PC.** No budget of its own: the GPU path, per-pixel lights, SSAO, a shadow map, HDR
  post, quality presets with dynamic resolution, worker threads for the CPU T&L and the
  bakes. Its console profiles (`TRINO_SIM=n64|3ds|n64x|3dsnew`) draw what a console draws,
  and strict mode (`TRINO_STRICT=1`) fails content that would not fit, at development
  time.
- **Web.** The PC's renderer and tiers on a phone-sized budget (1 GB of texture memory,
  a 1 000 000-triangle strict-mode warning, 1 MB of `localStorage` save). WebGL2 loses
  MSAA and reads depth through a sampler; wasm runs the CPU T&L on one thread, so the GPU
  path matters more there.

## Rendering

### Software T&L in the core

`trino_core::render3d` transforms, lights, culls and clips every 3D draw on the CPU with
deterministic `f32` math and its own `sin`/`cos`/`sqrt`
([ADR 0003](adr/0003-software-tnl-3d.md)). Backends only rasterize screen-space
triangles: a wgpu vertex pipeline on PC, the RDP on the N64, citro3d on the 3DS.

- **Coordinates:** world space is **Y-up, left-handed** (+X right, +Y up, +Z forward — the
  same frame as Unity). `Mat34::look_at` places +X on the right half of the screen when
  looking down +Z with +Y up, and projection flips Y into Y-down screen space. Front faces
  wind clockwise as seen from the camera. Because glTF is right-handed, `[models.*]
  mirror_x = true` mirrors a glTF across X on bake (see [ASSETS.md](ASSETS.md)).
- Meshes come from TMDL, the engine's portable mesh format (see [ASSETS.md](ASSETS.md)).
- Whole meshes outside the frustum are culled from a baked bounding sphere; back faces
  are rejected before clipping.
- Triangles are clipped against the near plane and a 1.5x guard band, so coordinates
  stay inside the RDP's fixed-point range.
- Occlusion is z-buffered on every target, with per-vertex depth. Consecutive model draws
  also form a depth-sorted batch.
- Because the same code runs everywhere, the T&L work counters on PC equal the ones in
  the N64 ROM, and a test pins them (`tests/perf/castle64_work.toml`).

### The N64 RSP fast path

On the N64 most draws skip the CPU T&L and run on Trino's own RSP microcode, an rspq
overlay in `crates/platform-n64/shim/rsp_trino.S` ([ADR 0007](adr/0007-n64-rsp-tnl.md)).
It takes static, opaque, untextured, unclipped Gouraud or Unlit draws. On castle64's hub
that cut the emulated frame from 38.0 ms to 13.1 ms in the same ROM.

`trino_core::render3d::rsp_check` decides per draw and returns an `RspReject` reason when
a draw must stay on the CPU (fog, translucency, textures, a colored light, a local light,
a palette, skinning, a draw that needs clipping, and so on). The editor's budget HUD and
`cargo xtask scene budget` report those reasons per draw. The CPU path stays the reference:
an oracle and CPU-vs-RSP pixel checks gate the overlay.

A new surface or light feature must either reach the overlay behind those checks or be
excluded in `rsp_check`, because the overlay ignores what it does not implement.

### The 3DS GPU path

On the 3DS, static untextured meshes skip the CPU T&L too: the PICA200's vertex shader
(`crates/platform-3ds/shim/tnl3d.v.pica`) transforms, lights and projects them from a
copy in linear memory ([ADR 0012](adr/0012-console-hardware-paths-and-honest-n64-timing.md)).
`trino_core::render3d::gpu_check` decides per draw, with its own rules: the PICA clips in
hardware and lights in floats, so it takes colored lights, emissive, double-sided and
fogged draws (the shader fogs per vertex from the view depth). It returns a `GpuReject`
reason for the draws that keep the CPU path (translucency, textured meshes, skeletons,
palettes, flat shading, local lights, anything crossing the near plane); the 3DS
`TRINO_FRAME` lists them as `off_gpu=`. The `gpu tnl` self-test step compares two frames
(castle64's hub, the showcase's fogged first frame) with the CPU path's, and
`tests/perf/castle64_work_3ds.toml` pins the split per scene.

### The PC GPU path and instancing (issue #51)

The PC native profile (and the Web target after it, #47) gets the same kind of per-draw
decision: `trino_core::render3d::pc_gpu_check` (with `pc_gpu_mesh_check` once per mesh)
names, as a `PcGpuReject`, what the WGSL vertex stage won't take: flat-shaded skeletons and
textures with transparent texels (decided by the renderer); offscreen draws count as
culled. Translucent and additive draws are taken copy by copy, sorted back to front with
the CPU path's blended triangles ([ADR 0016](adr/0016-pc-hardware-tnl.md) §13, §14).

An accepted draw costs no CPU vertex work: its mesh is resident on the GPU from
`upload_mesh` (`renderer/gpu_tnl.rs`), and `shaders_tnl.wgsl` repeats the CPU path per
vertex — model-view transform, rigid joints and `SKW2` / `SKW4` skinning from the CPU's pose,
Gouraud / Flat / Unlit, palette, tint, emissive, per-vertex fog — with the CPU path's
depth (`1 − NEAR/z`) and near plane. At each batch flush the GPU draws sharing a mesh,
texture, context and pose become one instanced call, whether they came from
`draw_model_instances` or from separate `draw_model` calls. The rejected draws run the CPU
T&L as before, split over worker threads past 2048 triangles (`renderer/cpu_tnl.rs`) with
their output concatenated in draw order, so the triangle stream is the serial one.

The CPU path stays the reference: `trino_platform_pc::tnl_oracle` draws a frame on both
paths, and every native PC golden holds the GPU frame within 1/255 mean and 0.5% of
pixels over 8/255 of the CPU frame. `TRINO_PC_TNL=cpu` (`PcRenderer::set_hw_tnl(false)`)
puts every draw back on the CPU path. The counters are exclusive like the consoles':
`TnlStats::pc_gpu_draws`/`pc_gpu_tris` for the GPU, `verts`/`emitted` for the CPU. The
split shows in the PC's `TRINO_FRAME` line (`pc_gpu_draws=`, `off_pc_gpu=`), `cargo xtask
scene budget` (each reason with its entities; `paths` in `--json`) and the editor (the
Inspector's Render path row, clickable reasons, the Game view HUD). The console profiles
never take it.

`Renderer::draw_model_instances` (and `_with`, a palette table) draws many copies of one
mesh in one call: a matrix, a tint multiplied over the call's and a palette index per
`Instance`. The default implementation loops over `draw_model_matrix`, so the N64 and the
3DS draw instances with no backend code; the PC draws the accepted copies as one instanced
call (`TnlStats::instanced` counts them). The `instancing` self-test step holds one call
to the separate draws' pixels and counters on PC, in ares and in Azahar.

### The Web: the PC renderer in a browser (issue #47)

`trino-platform-web` draws with the same `PcRenderer` as the PC (`crates/render-wgpu`), on
a canvas: WebGPU where the browser gives an adapter, WebGL2 otherwise. Everything above
— the CPU and GPU T&L paths, instancing, per-pixel lights, SSAO, water — runs unchanged
on WebGPU. WebGL2 differs in three places, all inside the renderer: no MSAA (GLSL ES 3.0
can't sample a multisampled depth), depth read through a nearest sampler
(`depth_as_float`: naga can't `textureLoad` a depth texture to GLSL, and wgpu leaves a
depth texture's GL filter incomplete), and the water's depth copy drawn instead of copied
(`renderer/depth_blit.rs`). The engine doesn't use wasm threads, so the CPU T&L runs on
the page's one thread there. `SimProfile::Web` is the native picture with `Caps::WEB`;
the browser goldens (`tests/golden/web/`) hold all three engines and the PC renderer
(`xtask/tests/web_parity.rs`) to one picture. Details in
[ADR 0019](adr/0019-web-target.md) and [PLATFORMS.md](PLATFORMS.md#web-webgpu--webgl2).

### Quality presets on the PC and the Web (issue #55)

The consoles have one hardware table each; a PC or a browser can be anything from a
phone to a desktop GPU. `trino_core::quality` (`no_std`, zero deps) names the settings a
host may change — render scale, dynamic resolution, MSAA, an AO cap, LOD bias, particle
scale, anisotropy, sharpening, the frame limit — and four presets (Low, Medium, High,
Ultra). A game asks through five default `Platform` methods, so the consoles keep their
fixed quality and the N64 ceiling is untouched. The shared renderer
(`crates/render-wgpu`) applies them: the 3D at the render scale in its own targets,
upscaled and sharpened under a HUD drawn at the output resolution; a PI controller that
moves the scale to hold a frame-time target; a present mode and limiter per frame cap;
and a calibration bench that times each preset on a built-in scene to pick the first
launch's. `HostedQuality` is the host side both `PcPlatform` and `WebPlatform` use — the
start order (forced, saved, the machine, the project default) and the player's file.
High is the frame the PC always drew. Details in [ADR 0023](adr/0023-quality-presets.md)
and [PLATFORMS.md](PLATFORMS.md#quality-presets).

### Ambient occlusion and water per tier (issues #42, #49)

Both follow the local lights' pattern: one API, a tier per platform from `Caps`.

- **Ambient occlusion** (`Caps::ao_tier`, [ADR 0014](adr/0014-ambient-occlusion-per-tier.md)):
  the PC and the Web run a screen-space pass over the depth buffer
  (`Renderer::set_ambient_occlusion`); the consoles and the PC's console profiles get
  occlusion baked into the vertex colors at bake time (`ao = { .. }` on a `[models.*]`
  entry: rays against the model's own BVH), so it costs nothing at run time.
- **Water** (`Caps::water_tier`, [ADR 0015](adr/0015-water-surfaces-per-tier.md)):
  `ModelParams::water` is one material. The core displaces every target's surface (two
  sines and up to four ripple rings); the PC shades it per pixel (normals, Fresnel, glint,
  depth foam), the 3DS runs a PICA200 vertex program with a TexEnv layer blend, and the
  N64 blends two scrolled layers in the RDP's two-cycle combiner, with its own RSP overlay
  for the vertices ([ADR 0018](adr/0018-n64-rsp-coverage-and-water.md)).

### Shadows per tier (issue #57)

A game describes each draw's shadow once, `ModelParams::shadow: ShadowCast`
(`None`, `Blob { radius }`, `Mesh`, `Auto { blob_radius }`), and each target draws the
best it can afford (`Caps::shadow_tier`):

- **N64 (`Blob`):** a soft textured disc on the receiver under the caster, built after the
  batch's opaque draws (~111 µs each on ares). Up to two `Mesh` casters a frame are
  projected flat instead.
- **3DS (`Planar`):** the caster's mesh flattened onto the receiver along the light by the
  GPU T&L, drawn once per pixel through the stencil.
- **PC native and Web (`Map`):** a `Depth32Float` map fitted over the camera's first
  meters, compared in a fullscreen composite with PCF taps sized by the quality preset.

`Renderer::set_shadows` tunes them (best tier, distance, softness, color) and
`set_shadow_receivers` names the surfaces blobs and planar shadows land on: the tops of
boxes. Blob and planar triangles sit a few steps of the target's own depth buffer toward
the camera (`Caps::depth_step`, the RDP's compressed z on the N64), so they never
z-fight. Scenes carry the settings and per-entity casters and receivers, the budget
counts them per platform, and the editor previews every tier. Details in
[ADR 0025](adr/0025-shadows-per-tier.md) and [PLATFORMS.md](PLATFORMS.md#shadows).

### Stereoscopic 3D (issue #63)

The 3DS top screen shows a picture per eye. The game still draws its frame once:
`Renderer::set_stereo` (before the first top-screen draw) makes a backend with a stereo
screen (`Caps::stereo`) record the top screen's calls (`trino_core::stereo::StereoCmd`)
and replay them per eye when the frame moves to the bottom screen or ends. Each eye's
3D projects through `TnlContext::with_eye`: an off-axis eye with zero parallax at the
convergence depth. The CPU T&L, the PICA200 path, water, shadows and billboards all read
that context, so no backend shader changed. 2D floats by `set_layer_depth` and UI nodes'
`depth`. The slider at 0 is the mono path at the mono cost. The N64 and the Web have no
stereo screen, and the defaults are no-ops there. The PC's 3DS profile replays the same
way and composes a preview (anaglyph, side by side, one eye, a flip). Details in
[ADR 0032](adr/0032-stereoscopic-3d.md).

### The linear-light tier (issue #185)

`Renderer::set_linear_light` (cleared at `begin_frame`, a no-op by default) lights every
opaque, cut-out and translucent model per pixel in linear light where `Caps::linear_light`
is set (the PC's native profile, the Web): the sun, a flat, three-color or harmonic ambient,
the lamps with either falloff. `trino_core::lit::shade_linear` is the reference the shaders
(`renderer/linear*.wgsl`) are held to. The shadow map is then drawn before the scene and
scales each fragment's own sun term, so the composite that darkens the finished frame does
not run. The consoles keep `set_light`. Details in [ADR 0067](adr/0067-linear-light-tier.md).
`LinearLight::reflection` adds what surfaces mirror of a three-color surroundings
(`trino_core::reflection`, [ADR 0069](adr/0069-linear-environment-reflection.md)); `Reflection::grazing` and
`LinearLight::metal_shine` strengthen its rim and give metals GGX highlights
([ADR 0083](adr/0083-measured-rim-and-metal-highlights.md)).

`Renderer::set_light_shadows` marks up to two of the lamps (`Caps::max_shadowed_lights`): each gets
a depth map (six faces a point light, one a narrow spot, `renderer/lamp_map.rs`) that scales its own
term, read as `trino_core::lamp_shadow::LampMap` says. A face is drawn again only when a caster it
sees, or the lamp, changed ([ADR 0084](adr/0084-shadows-of-marked-lamps.md)).

In the place of the three colors a light may mirror a `SkyTable` (`trino_core::sky_table`): what each
roughness gathers around each height, baked once on the CPU, eight a frame in one small texture
(`renderer/sky.rs`), read once per pixel. `LinearLight::cone` picks the curve a spot fades by, and
`Renderer::set_translucent_shadows` lets translucent draws take the shadows opaque ones do
([ADR 0089](adr/0089-reflected-sky-table.md)).

### Linear blending (issue #238)

`Renderer::set_linear_blend` (cleared at `begin_frame`, a no-op by default) puts the translucent
3D, the 2D or the text in linear light where `Caps::linear_blend` is set (the PC's native
profile, the Web). The command stream carries a marker where the space changes, and
`record_runs` draws each stretch in its own pass: through an sRGB view of the 8-bit picture, or
through a copy of it where no such view exists (WebGL2). The pipelines are twins of the usual
ones whose fragments decode their color (`renderer/blend.rs`). There, opaque pixels, the clear
and the MSAA resolve stay encoded. Under the post stack, asking for `scene` instead makes the
whole float scene
hold linear light from its clear to the composite: one pass of twins, no copy. The occlusion
multiplies it where it lies; the shadow map and the atmosphere read the scene and write their sum
into a second target (`SceneTargets::turn`). `trino_core::lit::{over, add}` are the reference. Details in [ADR 0068](adr/0068-linear-blending.md).

### Post-processing per tier (issue #64)

`Renderer::set_post` (cleared at `begin_frame`, a no-op by default) asks for exposure, a
tonemap (none, Reinhard, ACES, AgX, Khronos PBR Neutral), bloom, a grading LUT, vignette and grain. On the
`PostTier::Full` tier (the PC's native profile, the Web) the 3D up to the frame's last 3D
draw goes into an `Rgba16Float` scene target (`Rg11b10Ufloat` by choice, `PostSettings::precision`,
[ADR 0090](adr/0090-cost-of-a-linear-frame.md)) with an HDR twin of every scene pipeline;
bloom (a dual-filter chain) and one composite write the picture the HUD draws on. On the
`Baked` tier (N64, 3DS, the PC's console profiles) nothing runs at frame time: the bake
grades the colors of the assets that name a LUT (`grading`) and a scene's environment
(`bake_grading`), and `Glow` billboards stand in for bloom. The CPU math in
`trino_core::post` is the shader's reference. The same CVD pass also draws the players'
daltonization filter (`AccessSettings::cvd_filter`). `Renderer::set_speed_blur` (also
cleared at `begin_frame`) adds a radial speed blur to the same composite on the Full tier:
streaks toward a center past an inner radius, gathered at half size and read along the
streak, with no full-size target; the Baked tier ignores it. Details in
[ADR 0033](adr/0033-post-processing-stack.md).

### Animation: graphs, events, root motion, compression, foot IK (issue #65)

`trino_core::anim` turns character logic into data. A graph (`TANG`, baked from
`assets/anim/*.anim.ron`) is played by an `AnimGraphInstance`: parameters in, the first
transition whose condition holds, events on the clips' timelines, root motion summed, and
a pose out as an `AnimRef` of up to three clips (`blend`, `over`) — which every backend
already draws, so no backend code. Clips can be compressed (`ANMC`: error-bounded keyed
tracks decoded in `Mesh::pose`), and a pose can carry foot IK (`AnimRef::ik`, solved in
`Mesh::pose_world` out of line, by `Caps::anim_ik`: off on the N64 unless forced).
Everything is `no_std`, fixed size and deterministic: the self-test's pose hash is the same
on the PC, in ares and in Azahar. Details in
[ADR 0034](adr/0034-animation-graphs-and-clip-data.md).

### Animation layers and crowds (issues #112, #138)

Past the three clips of an `AnimRef`, `trino_core::anim::pose` describes a layered pose:
up to four layers of override or additive clips under joint masks, 2D blend spaces and
inertialized transitions. `Renderer::push_pose` folds it to what the target affords
(`Caps::anim_layers`: one layer of three clips on the base N64, two on the Expansion Pak
and the 3DS, four on the New 3DS, the PC and the Web) and hands back an `AnimRef`, so
backends still need no animation code. `PoseCache` keeps the per-joint work of
transitions and additive clips across frames
([ADR 0039](adr/0039-animation-layers-2d-blend-inertialization.md)).

`Renderer::push_joint_pose` is the other table, for a pose no clip describes: the game's own
joint matrices, on the PC and the Web. The answer is an `AnimRef` too
([ADR 0078](adr/0078-joint-poses.md)).

For crowds, `GraphTables` decodes a graph once (or is exported as static Rust), and a
`GraphInstance<L, I, E>` sized by the game plays it: a Solid Eleven player's instance is
about 220 bytes on the N64. Blob and tables give the same poses, events and digests, and
the `graph crowd` self-test step holds 22 players to one hash on every target
([ADR 0040](adr/0040-graph-tables-and-crowd-instances.md)).

### 2D in the same pipeline

2D is not a separate engine path. The same `Renderer` draws it in the same frame as the
3D:

- **Screen space:** `draw_sprite`, `fill_rect` and `draw_text` (bitmap fonts built on
  sprite regions) draw HUDs and interfaces over the world. A 2D draw flushes the current
  model batch, so draw order is submission order. `draw_text_fx`, `set_scissor` and
  `draw_triangles_2d` add per-glyph text, a clip rectangle and free-form triangles on
  the PC and the Web; the consoles say so in `Caps` (ADR 0062). `SpriteParams::filter`
  reads a sprite between texels there, held inside its region (ADR 0070).
- **World space:** `draw_billboard` draws a sprite as a camera-facing quad, z-tested and
  fogged like the 3D around it. Particle systems and impostors (a model pre-rendered into
  an atlas and drawn as one billboard, chosen by the camera's angle) build on it.
- **Two screens:** `Renderer::on_screen(Screen)` sends the next draws, 2D and 3D, to the
  3DS top or bottom screen. Single-screen targets return `false` for the bottom so the
  game can skip those draws.

### Interfaces: the UI system (issue #58)

Menus, HUDs and dialogs are data. `trino_core::ui` (`no_std`, no allocation) lays a
screen out for the picture it gets — virtual units against a reference size, a
whole-pixel scale (×4 at 1080p, ×9 at 4K, ×1 on the consoles) with the anchors at the
real edges of a 21:9 monitor, inside `Renderer::safe_area` (the N64's overscan, a phone's
notch), with `screen: Bottom` nodes on the 3DS touch screen — moves the focus with the
pad, the mouse or touch, and draws with `fill_rect`, `draw_sprite` and `draw_text`, so
every backend runs it unchanged. A screen is `ui/<name>.ui.ron`, baked into a `TUIL`
blob on every target (or exported to static Rust), with string tables from
`assets/i18n/`. `cargo xtask ui check` proves per target that the pad reaches every
control and that the screen fits `Caps::max_ui_nodes` and `max_ui_draws`; the editor's
UI tab edits the same files. Details in [ADR 0024](adr/0024-ui-system.md) and
[ASSETS.md](ASSETS.md#ui-screens).

### Accessibility (issue #60)

`trino_core::access` holds the player's settings (`Platform::access`: color vision, text
scale, high contrast, captions, reduced motion, the flash guard, hold-to-toggle) and the
pieces that honor them with no backend code. Color vision is **content**, not a shader:
semantic colors in `assets/palettes.ron` carry an alternative per mode, baked into the
`access/data` blob, and a game passes the mode's color as the tint or palette it already
draws with — the same draw on the N64, the 3DS and the PC. The UI scales its text in
whole glyph pixels and swaps in a high-contrast theme (`UiEnv::with_access`); `Captions`
wraps the game's `Audio` and draws a caption box (on the 3DS touch screen if asked);
`CameraFx`, `ScreenFlash` and `HoldToggle` follow the motion, flash and input settings.
The PC renderer adds a simulation view for review (`set_cvd_view`, `TRINO_CVD`) and warns
on raw strobes in strict mode. `cargo xtask access check` validates palettes, the theme,
captions and every screen at 200 %. Details in [ADR 0027](adr/0027-accessibility.md) and
[ACCESSIBILITY.md](ACCESSIBILITY.md).
### Localization (issue #59)

`trino_core::i18n` holds a game's languages (`Localizer`): string tables with a fallback
chain, CLDR plural forms and locale formats (numbers, money, dates) written into a
`TextBuf` with integers only, so every target prints the same digits. Each language's
baked table also names the fonts it draws with: a glyph-subset atlas per language
(`chars = "auto"`, `per_language`) or a font for its script. The UI measures and draws
through that remap (`UiStrings::font`) in one function, so overflow checks and pixels
agree. `Platform::system_language()` reports the OS, browser or 3DS setting (the N64 has
none). `cargo xtask i18n check` holds every language to its keys, placeholders, fonts and
UI boxes on every target; the editor's Localization tab edits the same RON files. Details
in [ADR 0026](adr/0026-localization.md) and [ASSETS.md](ASSETS.md#localization).

### Legacy 2D

The 2D-only path the engine started with (the `hello-sprite` and `platformer` examples)
is legacy. A redesigned 2D sprite and tile system is planned for a future release
([BACKLOG.md](BACKLOG.md)).

### Console looks on PC

`SimProfile::N64` emulates the console's output on PC: 3-point filtering, RGBA5551
quantization with the RDP's dither rule, and the Video Interface's dedither pass. The N64
shim enables the same dither and filter, and `xtask/tests/n64_parity.rs` compares the PC
frame with the ares golden. `SimProfile::N3ds` uses the 3DS resolution, bilinear sampling
and both screens, held to the Azahar golden by `n3ds_parity`.

## Audio (issue #53)

One WAV master per sound bakes to what each platform's hardware plays best
([ADR 0021](adr/0021-audio-pipeline.md)), mono but for music on the PC and the Web, which
keeps a stereo master's sides ([ADR 0074](adr/0074-stereo-music.md)): VADPCM on the N64 (the RSP decodes it in
libdragon's mixer), DSP-ADPCM on the 3DS (the DSP decodes it, free of CPU), Ogg Vorbis on
the PC and the Web (lewton, pure Rust, also in the wasm). The encoders are the engine's
own (`asset_pipeline::audio`), and one `encode()` serves every bake, `cargo xtask audio`
and the editor, so the tools measure the bytes that ship. Music streams on every target:
a decoder thread and a lock-free ring on the PC, chunks scheduled ahead on the Web, RomFS
chunks refilled by an audio thread on the 3DS, the cartridge on the N64.

The mixing arithmetic is in the core (`BusMixer`: master × bus × duck, mutes, duck ramps),
so every backend mixes buses the same way; the `Audio` trait's bus methods have defaults
that map onto the old master and music volumes. The project's mix (`assets/audio.toml`)
bakes to a `TMIX` blob each host applies at start, and the player's own volumes persist
per platform (`BusSettings`).

## Asset groups and memory (issue #56)

Assets load in groups ([ADR 0022](adr/0022-asset-groups-and-memory.md)): `boot` at boot,
every other group when the game calls `Platform::load_group`, freed by `unload_group`. The
bake writes one `TBND` bundle per group and platform (`trino_core::bundle`), compressed with
what each platform decodes cheaply: libdragon's `mkasset` levels on the N64 (decoded by
`asset_load` as it reads), LZ4 elsewhere (`trino_core::lz4`, on the 3DS's worker core).
Loading never blocks a frame: each host pumps its loader for `Caps::load_budget_us` before
the game's update, and the shared bookkeeping (`trino_core::group::GroupTable`: requests,
progress, refcounts for assets two groups share) is in the core. `Platform::memory()`
reports heap used, peak and total and the resident assets by category on every backend.

One memory plan (`trino_asset_pipeline::memory`: each asset's bytes once loaded per console
tier, against the RAM left after the engine's reserve and the game's state) drives strict
mode, `cargo xtask assets report|check` and the editor's Memory tab. Scenes list the groups
they need (`requires`) and portal cells the groups of their rooms, which
`trino_core::CellGroups` streams as the camera moves. `trino_core::mem` gives `no_std`
arenas (per frame, per level) for data that dies together, so it never fragments the heap.

## Platform services (ADR 0029)

Achievements, stats, rich presence and the cloud hint are one `Platform` API with
defaults over a `HostedServices` every backend holds (`trino_core::services`); the core
applies stat thresholds, so every target agrees. Stores stay out of the core: the PC
runner forwards each frame's changes to a `StoreApi` (Steam behind a feature), merging
both ways at start. Consoles keep the state for the session and the game's save holds
it. The popup and the list are core code drawn with 2D calls.

## Timeline traces (ADR 0030)

`trino_core::trace` records zones (`zone!`), counters and frame marks into a ring the host
installs, timed by the host's microsecond clock; the instrumentation compiles out unless
`trino-core/trace` is on, so a release build is the same code. Each target prints the
ring as `TRINO_TRACE:` lines (`TTRC` packets in base64, numbered and checked) over the
debug channel it already has; the host crate `trino-trace` turns any log of them into
Chrome/Perfetto JSON, statistics and diffs, for `cargo xtask trace` and the editor's
Profiler tab. The renderers mark their stages (N64, 3DS, wgpu) and the wgpu renderer adds
GPU pass zones from timestamp queries; the PC can also feed Tracy (`tracy` feature), the
Web `performance.measure`. The `profiling` skill is the how-to.

## Performance instrumentation (ADR 0038)

The N64's hard numbers come from tools, not hand edits. An instrumented ROM (`--trace` or
`--prof scopes|rsp|sample`) adds zones on the renderer's hot paths, backend counters (memo
hits, RSP commands, overlay switches, texture uploads), the cost of each RSP command alone,
or a sampled CPU profile; a plain build links none of it. Every `test n64` writes a
report per perf scene, `cargo xtask perf ab` compares two revisions over eight code
layouts with a no-op control arm, and `cargo xtask rsp count` pins the overlays'
instruction counts. The editor's Profiler tab reads the same reports.

## Shader precompilation and the thread budget (ADR 0031)

Nothing compiles at run time on the consoles: the RSP overlays and the PICA200 shaders are
assembled by the build. On the PC and the Web, `Renderer::precompile` builds the
renderer's lazily created passes ahead of need (on worker threads; in the browser, one
pipeline after a frame, once the last one is compiled) behind a loading bar, through a
persistent pipeline cache. The families of pipelines (scene, GPU T&L, linear light, their
twins) are built one pipeline at a time, at the first draw that binds it (ADR 0113). One thread budget
(`auto` = all CPUs but one; `--threads`, `TRINO_THREADS`, `trino.toml [threads]`) drives
the parallel bakes, bundle decoding, the PC start's sound decoding and the console builds.

## Physics (issue #66, ADR 0035)

`trino_core::physics` is core-only: no backend code, the same bits on every target.

- **Queries:**
  - `StaticWorld`: a uniform XZ grid over the level's solids, in two `u16` buffers the
    caller owns;
  - `World`: the grid plus a scanned dynamic list;
  - raycasts and overlaps with layer masks, and sphere/capsule/box shape casts, exact
    against boxes.
  Every grid query returns what a scan returns.
- **Triggers:** `TriggerTracker` reports Enter / Stay / Exit in a fixed order.
- **`CharacterController<S>`**, the body a game walks:
  - it moves one axis at a time like `move_aabb`, and is `move_aabb` itself with its
    options off;
  - the options are steps, snap-down, a slope limit for `Ramp` surfaces and triangle
    meshes (`MeshInstance` over a baked `TCOL`), one-way platforms, moving platforms
    (`carry`), coyote time and jump buffering;
  - it is generic over `Scalar`, `f32` or the Q16.16 `Fx`, for sims and netcode that need
    integer determinism.
- **Who uses it:**
  - castle64's player runs on it;
  - the showcase's scene runtime switches to it when a scene gives the hero a
    `character` body;
  - the editor's Play here draws its debug overlay.
- **The `physics` self-test step** pins its course hashes to the PC's on every target.

### Physics 2.1 (issue #115)

- **Exact casts against everything static:** sphere, capsule and box casts and overlaps
  against triangle meshes, ramps and one-way platforms, each equal to its brute-force scan.
- **Fixed-point meshes:** `FxMesh` is a mesh in Q16.16, so a `CharacterController<Fx>`
  walks the same level a float one does, for lockstep sims.
- **Physics per cell:** `CellWorld` keeps each portal cell's solids and triggers apart and
  steps only the loaded ones, so physics streams with the level's asset groups. `TSCN` v9
  carries every cell's solids and baked grid.

### Physics 2.2 (issue #181)

- **Turned boxes:** a box turned about Y is exact in rays, casts, overlaps and triggers;
  `Solid::aabb` stays its bounds (the grid and the controller read it), and every exact
  test is cut by it. `TSCN` v10 stores each turned box's axis and halves.
- **Penetration:** `penetration` says how deep a shape overlaps a solid or mesh and which
  way is out; a game resolves several contacts with `deepest` in a loop.

## Players, recordings and netplay (issue #67, ADR 0036)

- **Players.** `Platform::players()` gives every local player's `InputState` (four
  seats). Player 0 is the `input` every update already receives.
  - Hosts fold their devices into seats with `trino_core::players::Seats`: the N64's
    four ports, the 3DS's one, and the PC's and the Web's keyboard and pads (all on
    player 0 until a game asks for more with `set_player_setup`).
  - `Join` is the assignment screen.
- **Recordings.** `trino_core::replay` records what each update was given (`TREC`:
  `dt` and every player's input as raw bits, delta-coded) with the game's
  `state_hash` every few frames. A replay feeds a fresh game the same frames and names
  the first frame whose hash differs.
  - Every target can record and replay: the PC by `TRINO_RECORD` / `TRINO_REPLAY`, the
    Web by `?record` / `?replay=`, the consoles through their debug channel and the
    image's file system.
  - The `replay` self-test step plays a recording made on the PC on every target, and
    each target sends it back byte for byte.
- **Netplay.** `trino-net` runs the whole session under ggrs's rollback: remote players
  sit in their seats, `save_state` / `load_state` snapshot the game, `state_hash`
  catches desyncs.
  - Transports: UDP on the PC, WebRTC on the Web, and an in-process network for tests.
  - The core keeps the game-facing contract. The transport stays in the hosts, because
    `trino-net` is `std` and not a dependency of the platform crates.
- **Portability.** A recording or a session runs against `replay::Neutral`: no save, the
  default settings. So nothing one machine keeps changes the sim.

### Netplay follow-ups (issue #117, ADR 0041)

- **Spectators and up to four peers**, and `Platform::local_seats` so each machine shows
  only its own player's guides.
- **NAT traversal:** peers meet by room code, punch through NATs where they can and fall
  back to the lobby's relay otherwise; `trino_net::natsim` tests it against simulated
  NAT behaviors.
- **Console lockstep:** `trino_core::lockstep` (`no_std`, no I/O) runs delay-based
  lockstep over the 3DS's local wireless (`uds`); `cargo xtask net 3ds` plays it in two
  Azahar instances. Not yet run on two physical units.
- **Snapshot recordings:** `TREC` v2 starts from a game's `portable_state`, so a crash
  report's last minute replays to the crash.

## Robustness: fuzzing and saves (issue #68, ADR 0037)

- **Every parser has a fuzz target** (`crates/fuzz`): a body that parses and then does
  what callers do with the result (draws the mesh, lays the screen out). libFuzzer runs
  them nightly with ASan and overflow checks; `cargo test` replays the seeds, every crash
  reproducer and a mutation run on every PR. Validation happens at parse (load time):
  indices against the vertex count, every size product checked (the consoles' `usize` is
  32 bits), allocations bounded by the bytes that could fill them. The hot paths stay as
  they were, with one bound: `SPLIT_BUDGET` caps a draw's depth bisections.
- **Saves never brick a game.** Every medium holds two slots (the N64 EEPROM's halves;
  `<save>.a`/`.b` files on the PC and the 3DS; two `localStorage` keys on the Web), each
  with a sequence number and a checksum over its header and data. A write goes to the
  slot that doesn't hold the newest intact save; a read returns the newest intact one and
  says what it found (`Platform::save_status`). Games version their saves
  (`save::write_versioned`, `Game::migrate_save`).

## Gameplay state and entities

A Trino game keeps its simulation in plain data it owns: fields and fixed-size arrays in
the `Game` struct (castle64's player and enemies), and, for objects that come from an
authored scene, a caller-owned `EntityStore<N>` of `Entity` slots with generational
handles. There is no dynamic, Bevy-style ECS: no allocator on the consoles, a state that
`save_state` copies and `state_hash` reads field by field for replays and rollback, a
layout hot reload can keep, and every byte paid in console RAM is visible in the struct.
[ENTITIES.md](ENTITIES.md) explains the model and when to use which, the
[`gameplay-state`](../.agents/skills/gameplay-state/SKILL.md) skill is the how-to, and
[ADR 0049](adr/0049-entity-and-gameplay-state-model.md) records the decision.

## Authored content

Scenes, prefabs, materials, particle effects and fake objects are versioned RON files
([ADR 0004](adr/0004-authored-content.md)). The editor reads and writes them, any tool or
agent can edit them, and the editor and the PC scene player reload them live. An entity
can swap its model, material or scale per platform, or be left out on one
([ADR 0009](adr/0009-platform-aware-authoring.md)).

Games reach that content two ways, both `no_std` on every target:

- `cargo xtask scene export` writes a scene as Rust data (`trino_core::SceneNode`).
  `examples/showcase` is built this way, and `xtask/tests/showcase_render.rs` proves it
  renders like the scene file.
- A `[scenes.*]` manifest entry bakes a scene into a `TSCN` blob that `BakedScene` parses
  at run time.

UI screens (`ui/*.ui.ron`) follow the same two ways: `cargo xtask ui export` writes
static Rust, and the bake turns every screen into a `ui/<name>` blob with no manifest
entry ([ADR 0024](adr/0024-ui-system.md)).

## Hot reload and determinism

- **PC:** with the `reload` feature, `cargo xtask watch pc` rebuilds the game dylib on a
  source change and swaps it under the running state; saving a master rebakes and
  re-uploads that asset under the same handle (a `boot` asset at once, a grouped one the
  next time its group loads, ADR 0022). Saving a UI screen or a string table rebakes
  its blob, and `ScreenBlob` re-parses it on the next frame. The boundary rules (no generics in exports,
  no statics in the dylib, no layout change between reloads) are in
  `crates/game-api/src/lib.rs` and AGENTS.md.
- **Consoles:** `watch n64` and `watch 3ds` rebuild and relaunch the emulator on save.
- **Handles** are the FNV-1a hash of a logical asset path, so they stay stable across
  reloads and platforms.
- **Determinism:** the math, physics and T&L give the same results on the three targets.
  The console self-tests and the bot that plays castle64 in ares and Azahar depend on it,
  and the `replay` step proves it on every build: a PC recording replays hash for hash
  in ares, Azahar and the browsers (ADR 0036). What differs between CPUs is subnormals
  (the N64 and the 3DS flush them) and NaN bits; the `strict-determinism` feature of
  `trino-core` turns either into a named panic when it reaches a state hash.

## Testing

Every feature has a test through the public API and a row in [TESTING.md](TESTING.md).
The console self-test (`castle64::selftest`) has a step for every engine service and runs
the same code on PC, in ares and in Azahar. The commands are in
[PLATFORMS.md](PLATFORMS.md) and the `test-all` and `run-emulator` skills.
