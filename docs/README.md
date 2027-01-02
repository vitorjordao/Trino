# Trino documentation

Start with the [README](../README.md) for the pitch, pictures of every target, the
quickstart and the feature tables. [AGENTS.md](../AGENTS.md) is the complete reference for contributors and AI
agents: every command, the repository map, the rules and the pitfalls. The pages below
explain the engine by topic and link the detailed material instead of repeating it.

## Start here

| Page | Read it when… |
|---|---|
| [LEARNING_PATH.md](LEARNING_PATH.md) | you are new: nine levels from running castle64 to changing the engine, each with commands, files to read, an exercise and a "done when" |
| [FEATURES.md](FEATURES.md) | you want to know what exists: every feature area, the API or file you touch, what each platform gets, pictures, links to the skill and the ADR |
| [COOKBOOK.md](COOKBOOK.md) | you know what you want and need the API: decision tables and recipes whose code is copied from the engine's sources (a test keeps them equal) |
| [EDITING_LEVELS.md](EDITING_LEVELS.md) | you build a level in the editor: from an empty scene to playing it in your game, with data on its entities, prefabs, many edited at once, a level in several files, and how large one can be |
| [unity/README.md](unity/README.md) | you come from Unity: what is the same in the editor (navigation, tools, menus), what each Unity concept is called here, with pictures and short clips |
| [unity/MIGRATING.md](unity/MIGRATING.md) | you have a game in Unity and want it here as it is: the steps (record references, bring the content, port the code and the tests, prove parity), what works today and what is an open issue |
| [unity/EXPORT_FORMAT.md](unity/EXPORT_FORMAT.md) | you read or write a Unity export: the neutral format (`trino-unity-export` v1) the Unity exporter writes and `cargo xtask unity check-export` validates. Installing and running the exporter: [tools/unity/README.md](../tools/unity/README.md) |
| [unity/IMPORT.md](unity/IMPORT.md) | you turn a Unity export into Trino's files: `cargo xtask unity import`, the rules file for your classes, the 1 mm audit, the report |
| [ENTITIES.md](ENTITIES.md) | you are deciding where gameplay state lives: fixed game structs, `EntityStore`, scenes as nodes, rollback and hot reload, why there is no dynamic ECS |

## Guides

| Guide | What it covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | The dependency rule, the `no_std` core, the N64 as the design ceiling, one frame from `update` to the hardware paths, how each platform runs each subsystem, the software T&L and the N64 RSP fast path, 2D in the 3D pipeline, gameplay state, authored content, hot reload |
| [ASSETS.md](ASSETS.md) | The manifest, masters and per-platform overrides, glTF to TMDL, fake objects, Blender, materials, impostors, particles, baked scenes, UI screens and string tables, validation commands |
| [ENVIRONMENT_ART.md](ENVIRONMENT_ART.md) | Making a place (a house, a street, a village): the stages from study to measured cost, what to model and what to leave to a texture, what looks wrong and why, what each target gets, what does not exist yet |
| [PLATFORMS.md](PLATFORMS.md) | PC (console looks, strict mode, live reload), Web (wasm, WebGPU/WebGL2, the browser self-test), N64 (Docker toolchain, ares), 3DS (devkitPro, Azahar), external projects |
| [PLAY_FROM_EDITOR.md](PLAY_FROM_EDITOR.md) | Running a project's own game from the editor on the open scene: the start point, live reload, Pause and Step, a command after each save; the contract for a game, and for a host of its own |
| [HARDWARE.md](HARDWARE.md) | Deploying to a real N64 (SummerCart64, EverDrive 64) or 3DS (3dslink), the debug log in the terminal, Luma3DS gdb |
| [SHIPPING.md](SHIPPING.md) | Shipping a game: achievements, stats, presence and cloud saves on every target; PC packages (AppImage, .exe, .app), Steam and itch.io, signing, crash reports, the version stamp, `deck check`, the 3DS `.cia` |
| [ACCESSIBILITY.md](ACCESSIBILITY.md) | The player's accessibility settings on every target: color vision through semantic palettes and icons, text scale and high contrast, captions, reduced motion, the flash guard, hold-to-toggle; `access check` and the editor's simulation |
| [TESTING.md](TESTING.md) | The kinds of tests, coverage, and the feature-to-test matrix that a guard test keeps current |
| [BACKLOG.md](BACKLOG.md) | The ranked roadmap and the record of what each pass delivered |
| [SOLID_ELEVEN.md](SOLID_ELEVEN.md) | Solid Eleven, the football demo and `football` project template: playing it, its rules, AI and career, its art pipeline, performance on each console, tests, and customizing it |
| [OLD_STREET.md](OLD_STREET.md) | The reference place of the environment art work (issue #361): a crooked street from one kit of parts, six fixed cameras on each target, its budgets against its measures, and what hurt, issue by issue |
| [art/lamplighter](art/lamplighter/README.md) | The reference character of the model art work (issue #405): the same person built again as the tools change, with numbers, pictures on each platform and the list of what is wrong |

## Skills (step-by-step workflows)

The skills in [`.agents/skills/`](../.agents/skills/) are written for AI agents, and
they read just as well for people. Each one is the most detailed source for its topic.

| Skill | Topic |
|---|---|
| [add-asset](../.agents/skills/add-asset/SKILL.md) | Every asset kind: manifest entries, formats, baking, live reload |
| [blender-asset](../.agents/skills/blender-asset/SKILL.md) | Modeling, coloring, rigging and exporting within Trino's limits |
| [environment-art](../.agents/skills/environment-art/SKILL.md) | Houses, streets and rooms in stages with gates: kit, grey blockout, models, assembly, dirt, light, measures |
| [scene-authoring](../.agents/skills/scene-authoring/SKILL.md) | Scenes, prefabs and materials as text; `scene check`, `scene export` |
| [animation](../.agents/skills/animation/SKILL.md) | Animation graphs, blend spaces, layers with joint masks, clip events, root motion, foot IK, crowds; `anim check`, `anim simulate` |
| [ui-authoring](../.agents/skills/ui-authoring/SKILL.md) | Menus, HUDs and dialogs as `ui/*.ui.ron` screens; `ui check`, `ui shot`, driving a screen from game code |
| [localization](../.agents/skills/localization/SKILL.md) | String tables, plurals and locale formats, fonts with each language's glyphs; `i18n check`, `i18n pseudo`, CSV for translators |
| [accessibility](../.agents/skills/accessibility/SKILL.md) | Semantic palettes, captions, text scale and high contrast; `access check`, `access shot`, the editor's simulation |
| [netplay](../.agents/skills/netplay/SKILL.md) | Local players, `TREC` recordings and replays, rollback and lockstep netplay, the lobby and relay |
| [editor](../.agents/skills/editor/SKILL.md) | Running and driving the editor, its hooks, its code map |
| [build-n64](../.agents/skills/build-n64/SKILL.md), [build-3ds](../.agents/skills/build-3ds/SKILL.md), [build-web](../.agents/skills/build-web/SKILL.md) | How the console and browser builds work and how to fix them |
| [run-emulator](../.agents/skills/run-emulator/SKILL.md) | ares and Azahar: runs, the self-test harness, goldens, watch loops |
| [hardware](../.agents/skills/hardware/SKILL.md) | Real-console deploys and how they are wired |
| [n64-performance](../.agents/skills/n64-performance/SKILL.md) | Measuring the N64 frame, the perf gates, the cost model |
| [profiling](../.agents/skills/profiling/SKILL.md) | Timeline traces from every target: zones, `trace collect\|report\|diff`, Perfetto, Tracy, the editor's Profiler |
| [robustness](../.agents/skills/robustness/SKILL.md) | The fuzz targets, adding one for a new format, triaging a crash, the A/B save slots |
| [engine-feature](../.agents/skills/engine-feature/SKILL.md) | Adding an engine service end to end on every backend |
| [shipping](../.agents/skills/shipping/SKILL.md) | Achievements and stats, `package pc`, Steam, crash reports, `deck check`, the `.cia` |
| [new-project](../.agents/skills/new-project/SKILL.md) | `cargo xtask new`, standalone projects, `trino.toml` |
| [gameplay-state](../.agents/skills/gameplay-state/SKILL.md) | Where a game's state lives: fixed structs, `EntityStore`, scene nodes, snapshots and hashes |
| [test-all](../.agents/skills/test-all/SKILL.md), [ci](../.agents/skills/ci/SKILL.md) | The local gates and the GitHub Actions jobs |

## Architecture decision records

| ADR | Decision |
|---|---|
| [0001](adr/0001-defer-transform-gizmo.md) | Defer the viewport transform gizmo (superseded) |
| [0002](adr/0002-n64-abi-o32-staticlib.md) | N64: Rust as an o32 staticlib, linked against o64 libdragon through a narrow C shim |
| [0003](adr/0003-software-tnl-3d.md) | 3D through software T&L in the core; backends only rasterize triangles |
| [0004](adr/0004-authored-content.md) | Scenes, prefabs, materials, fake objects, rigid animation |
| [0005](adr/0005-backlog-pass-formats-and-services.md) | Engine services, data formats and console rules |
| [0006](adr/0006-performance-and-visual-gates.md) | Performance and visual gates, 3DS per-vertex depth, renderer state |
| [0007](adr/0007-n64-rsp-tnl.md) | N64: vertex T&L on the RSP |
| [0008](adr/0008-external-console-projects.md) | Console packaging for external projects |
| [0009](adr/0009-platform-aware-authoring.md) | Platform-aware authoring in the editor |
| [0010](adr/0010-local-lights-per-tier.md) | Local lights, one API with a quality tier per platform |
| [0011](adr/0011-texture-filter-and-detail.md) | Texture filtering per draw and a detail layer |
| [0012](adr/0012-console-hardware-paths-and-honest-n64-timing.md) | GPU vertex T&L on the 3DS, N64 text in runs, N64 timings over code layouts, hang diagnostics |
| [0013](adr/0013-hardware-paths-round-two-and-frame-breakdowns.md) | Fog on the PICA200, why some draws stay on the CPU, the PC's first frame breakdown, an N64 change held back |
| [0014](adr/0014-ambient-occlusion-per-tier.md) | Ambient occlusion per tier: SSAO on the PC, baked into vertex colors on the consoles |
| [0015](adr/0015-water-surfaces-per-tier.md) | Water surfaces: one material with a tier per platform |
| [0016](adr/0016-pc-hardware-tnl.md) | PC hardware T&L: the GPU path, instancing on every target, the CPU oracle |
| [0017](adr/0017-texture-formats.md) | Texture formats: 3DS hardware formats, `auto`, PC BCn, the Web's KTX2 |
| [0018](adr/0018-n64-rsp-coverage-and-water.md) | N64: the RSP takes fog, colored light, textures, rigid skeletons, palettes and water |
| [0019](adr/0019-web-target.md) | The Web target: one renderer for PC and browsers, WebGPU with a WebGL2 fallback |
| [0020](adr/0020-console-hardware-tiers.md) | Console hardware tiers: the Expansion Pak and the New 3DS, one ROM per game, the 3DS's second core |
| [0021](adr/0021-audio-pipeline.md) | Audio: a codec per platform (VADPCM, DSP-ADPCM, Vorbis), streaming, buses and ducking |
| [0022](adr/0022-asset-groups-and-memory.md) | Asset groups, `TBND` bundles, compression per platform, loading in time slices, a RAM budget per console tier, cell streaming |
| [0023](adr/0023-quality-presets.md) | Quality presets for the PC and the Web: Low to Ultra, render scale, dynamic resolution, frame pacing, an auto-detect bench |
| [0024](adr/0024-ui-system.md) | A declarative UI system for every target: `ui/*.ui.ron` screens, safe areas and the 3DS touch screen, pad/mouse/touch focus, budgets, `ui check` |
| [0025](adr/0025-shadows-per-tier.md) | Shadows per tier: blobs on the N64, planar shadows on the 3DS, a shadow map on the PC and the Web |
| [0026](adr/0026-localization.md) | Localization: string tables, glyph subsets per language, plurals and locale formats |
| [0027](adr/0027-accessibility.md) | Accessibility on every target: semantic palettes per color-vision mode, icons, captions, text scale and high contrast, motion and flash guards |
| [0028](adr/0028-gamepad-families.md) | Gamepad families and button glyphs |
| [0029](adr/0029-shipping-services-packaging.md) | Shipping games: platform services, packages, crash reports |
| [0030](adr/0030-unified-profiler.md) | One trace format from every target: zones, export, Perfetto, Tracy, the editor's Profiler |
| [0031](adr/0031-shader-precompilation-and-thread-budget.md) | Shader precompilation and the CPU thread budget |
| [0032](adr/0032-stereoscopic-3d.md) | Stereoscopic 3D on the 3DS top screen |
| [0033](adr/0033-post-processing-stack.md) | Post-processing per tier (HDR on PC/Web, baked grading and glow halos on the consoles), and the daltonization filter |
| [0034](adr/0034-animation-graphs-and-clip-data.md) | Animation 2.0: graphs, clip events, root motion, compressed clips, foot IK |
| [0035](adr/0035-physics-2.md) | Physics 2.0: a broadphase, shape casts, triggers, a character controller, ramps and mesh colliders, a fixed-point mode; physics per cell (2.1) |
| [0036](adr/0036-players-replays-netplay.md) | Local players, `TREC` input recordings checked by state hashes on every target, rollback netplay over ggrs (UDP, WebRTC, a lobby) |
| [0037](adr/0037-robustness-fuzzing-and-save-recovery.md) | Fuzzing every parser, save slots and recovery, sanitizers in CI |
| [0038](adr/0038-performance-instrumentation.md) | Performance instrumentation: backend counters, the RSP cost per command, a CPU sampler, A/B over code layouts |
| [0039](adr/0039-animation-layers-2d-blend-inertialization.md) | Animation layers: joint masks, additive layers, 2D blend spaces, inertialized transitions, tiered per platform |
| [0040](adr/0040-graph-tables-and-crowd-instances.md) | Animation graphs for crowds: tables decoded once, instances sized by the game, synced layers, one graph per rig family |
| [0041](adr/0041-netplay-follow-ups.md) | Netplay follow-ups: local seats, spectators, NAT traversal and a relay, the consoles' lockstep over the 3DS's local wireless, snapshot recordings |
| [0042](adr/0042-dynamic-meshes.md) | Dynamic meshes: geometry the game rewrites every frame (`Renderer::draw_mesh`), drawn through the model path from a TMDL blob in a per-frame slot; the PC and the Web now, the consoles later |
| [0043](adr/0043-bongo-kart-render-study.md) | What Bongo Kart's study asked of the renderer: mipmap chains on the PC and the Web, additive blending, a two-color ambient with rim light, a mix of two grading LUTs |
| [0044](adr/0044-bongo-kart-audio-study.md) | What Bongo Kart's study asked of the audio: per-voice pitch, positional voices with a budget and doppler (`VoicePool`), music pause/position/crossfades/layers, bus low-pass filters |
| [0045](adr/0045-bongo-kart-platform-study.md) | What Bongo Kart's study asked of the platform: a wall clock (`unix_seconds`, the N64 RTC), rumble with a 0–100 % setting and no placebo (`rumble_support`), `rebind_key` and the Web's rebinding, `ActionMap` for a game's own actions, key taps shorter than a frame, `save_image` |
| [0046](adr/0046-render-targets.md) | Render targets: a small scene drawn into a texture (`Renderer::begin_target` / `end_target`) a sprite or a model samples — mirrors, monitors, stadium screens; the PC and the Web, targets before the screen's first draw, one plain pass; the consoles later |
| [0049](adr/0049-entity-and-gameplay-state-model.md) | The entity and gameplay-state model: fixed state and caller-owned stores, no dynamic ECS |
| [0050](adr/0050-headless-test-mode.md) | Headless test mode: a game without a window on the run's own clock, its frames and mix on disk |
| [0051](adr/0051-fixed-step-and-seeded-rng.md) | A fixed-step accumulator (`FixedStep`, integer microseconds, capped catch-up, an `alpha` for drawing) and a seeded SplitMix64 `Rng` for ported simulations |
| [0052](adr/0052-core-math-curves-gradients.md) | Core math for ports: quaternions and Euler orders, scalar helpers, keyframe `Curve`s and color `Gradient`s; f32-exact trig beside the coarse one |
| [0053](adr/0053-scene-props.md) | Scene props: typed game data on entities (a kind and fields, with references to other entities), a separate TSCN section (v10, only for scenes that have props) and the same bytes as a Rust table |
| [0054](adr/0054-camera-roll-near-plane-world-to-screen.md) | `Camera3` roll (an `up` vector), a configurable near plane with a floor for depth precision, and `world_to_screen` with the T&L's own projection |
| [0055](adr/0055-skeleton-tier.md) | The skeleton tier: up to 128 joints and four weights per vertex on the PC and the Web; the consoles keep 32 and two and refuse a bigger model at bake time |
| [0056](adr/0056-unity-import.md) | Unity import: an audited (1 mm), deterministic, incremental conversion of the neutral export; engine-coordinate models, prefab instances kept only when their overrides fit, a rules file for the project's classes |
| [0057](adr/0057-model-markers-and-joint-bounds.md) | Model markers and per-joint bounds: glTF empties baked as named markers on a joint (`MRKR`), an opt-in box per joint (`JBND`), and a posed joint's or marker's world matrix from the renderer (`joint_world`, `marker_world`, `joint_bounds`) |
| [0058](adr/0058-ribbons.md) | Ribbons: lines, trails and ropes written into the game's buffers as dynamic meshes (`RibbonWriter`, `Trail`, `Rope`): width and color along the length, camera-facing or flat, round corners and ends; the PC and the Web draw them |
| [0059](adr/0059-tmdl-submeshes.md) | Submeshes: several materials per model (TMDL `SUBM`, up to 8 index ranges with their own texture, a draw per range on every platform, `ModelParams::submesh`, `Renderer::draw_model_submeshes`, TSCN v12 surfaces, the manifest's `submeshes = true`) |
| [0060](adr/0060-host-services.md) | Host services: the display density in logical pixels (`display_density`, `density::picture_px`), `can_quit`/`request_quit` and `can_open_url`/`open_url` (an address check shared by both hosts, the PC's launcher without a shell, the Web's user-gesture rule); documented no-ops on the consoles |
| [0061](adr/0061-audio-bus-followups.md) | Audio follow-ups: high-pass and band-pass bus filters (PC, Web; refused on the consoles, with the measured cost), `pause_bus`, the music's pan, a 0.25 to 4 pitch range where the backend has it, and `.ogg` masters shipped as they are |
| [0062](adr/0062-2d-text-scissor-triangles.md) | Per-glyph text (`text_glyphs`, `draw_text_fx` with turn, poses and an eight-copy outline), a 2D scissor (`set_scissor`, replaced not stacked, `Scroll` clips on it) and 2D triangles (`draw_triangles_2d`); on the PC and the Web, declared off in the consoles' `Caps` |
| [0063](adr/0063-multi-touch.md) | Multi-touch: up to five fingers in `InputState` with ids that never repeat, the pointer's source, a press taken away without a click, focus in `Platform`, and one field in `TREC`; the N64 refuses a recording with fingers |
| [0064](adr/0064-bake-record.md) | The bake record: a development run bakes only the assets something changed for, by content hash; `--full` / `TRINO_BAKE=full` |
| [0065](adr/0065-emissive-strength-and-metal.md) | Emissive strength and metal: an emissive past white for the bloom and highlights of the surface's color, two bytes a draw, PC and Web; the consoles draw what they drew |
| [0066](adr/0066-texture-scroll-decals-and-wrap.md) | Scrolling textures, decals and clamped textures on every target: one integer offset for all paths, a decal moved by the target's depth steps and the triangle's slope, wrap as a property of the draw |
| [0067](adr/0067-linear-light-tier.md) | A linear-light tier on the PC and the Web: sun, ambient (flat, three colors, second-order harmonics) and lamps per pixel, the shadow map removing the sun alone; the CPU reference `lit::shade_linear`; off by default |
| [0068](adr/0068-linear-blending.md) | Blending in linear light on the PC and the Web: translucent 3D, 2D and text, each its own switch; an sRGB view of the picture, or a copy on WebGL2; the post stack's float scene holds linear light itself; additive and premultiplied sums defined in `lit`; off by default |
| [0069](adr/0069-linear-environment-reflection.md) | What surfaces mirror under the linear-light tier: three colors by height, blurred by gloss with a fit to the GGX lobe, in a metal's color or by Fresnel at grazing angles; a strength per scene, 0 = off |
| [0070](adr/0070-sprite-filter.md) | A texture filter per sprite (`SpriteParams::filter`): bilinear held inside the region, the filter in the batch key; the PC and the Web, ignored on the consoles |
| [0072](adr/0072-closing-call.md) | The game's last call before it ends (`Game::closing`): the PC's window under a three-second limit, a page hidden or left on the Web (best effort, may repeat), never on the consoles |
| [0073](adr/0073-stylized-liquids.md) | Stylized liquids (slime, lava, cartoon water, a fall): one mask read up to four times, summed and cut into flat tones with foam and streaks, in one pass over a static model; an id in the field of the surface layers, the mean color on the consoles |
| [0074](adr/0074-stereo-music.md) | Stereo music and stingers on the PC and the Web, a track as a voice, the music's width: `[music.*]` keeps a master's two channels, sound effects and the consoles take the average as before (the same bytes); interleaved, the `TSN2` header's channel byte, a pan is a balance |
| [0075](adr/0075-output-device-and-voice-position.md) | The PC's output device reopened where the sound was; a voice's position read and set; music layers replaced with a fade |
| [0076](adr/0076-audio-clock-and-scheduled-starts.md) | The mixer's clock, and voices and music layers that start on a sample of it |
| [0077](adr/0077-decoded-clips-in-16-bits.md) | Clips decoded whole kept in 16 bits on the PC: half the memory, the mix within a step a voice |
| [0078](adr/0078-joint-poses.md) | Poses the game gives as joint matrices (`Renderer::push_joint_pose`): an answer that goes where a clip goes, the cull and the shadow following the pose, refused whole on bad data; the PC and the Web, refused on the consoles |
| [0079](adr/0079-save-capacity-and-backup.md) | Real save capacity (`"T3"` versioned slot files for > 64 KB on PC and Web, consoles untouched) and one preserved copy of a corrupted save (`<save>.corrupted` / `<key>.corrupted`, `Platform::save_corrupted_backup`) |
| [0080](adr/0080-cursor-control.md) | Mouse cursor control (`Platform::set_cursor`, `CursorMode`, `Caps::cursor_control`): show, hide or lock on PC and Web, restored immediately on focus loss or panic; documented no-op on consoles |
| [0081](adr/0081-any-scale-and-mirror.md) | Draws under any scale and any mirror on the PC and the Web: normals along the inverse transpose where the matrix needs it, mirrored draws rewound, the consoles as they were (`Caps::any_scale`) |
| [0082](adr/0082-blend-and-order.md) | Which draws blend and in what order: `DrawFlags::BLEND` at full alpha, `ModelParams::with_order` before the distance, the frame's limit of dynamic meshes and what it left out; the PC and the Web (`Caps::draw_order`) |
| [0083](adr/0083-measured-rim-and-metal-highlights.md) | Under the linear-light tier, a stronger rim for what surfaces mirror (`Reflection::grazing`, the law measured in #247) and the glTF model's highlights on metals (`LinearLight::metal_shine`); both 0 = the frame as before |
| [0084](adr/0084-shadows-of-marked-lamps.md) | Shadow maps for one or two local lights the game marks (`set_light_shadows`), under the linear-light tier on the PC and the Web: six faces a point light, one a narrow spot, drawn again only when what they show changed |
| [0085](adr/0085-cutoff-back-faces-multiply.md) | An alpha cutoff per draw that the shadow map follows, the back faces alone for inverted hulls, `Blend::Multiply` with a fog that fades to white; the PC and the Web (`Caps::draw_modes`) |
| [0086](adr/0086-runtime-textures.md) | Textures a game writes while it runs (`Renderer::write_texture`): one call a frame with a version, shown the same frame, ceilings and refusals that say why, a destroy that waits for the frame; the PC and the Web (`Caps::max_runtime_textures`) |
| [0087](adr/0087-tuning-tables.md) | Typed tuning tables (`[tuning.*]`): a RON file with its own types becomes `const` Rust, a build that stops at the line when they differ, `tuning check`, `export` and `diff`, live on the PC and the constants everywhere else |
| [0088](adr/0088-scene-lights.md) | Point and spot lights as a component of scene entities (scene v10, TSCN v16 only where used), and `LightPicker`: which of them a frame gets on each target, steady from frame to frame, with faded handovers |
| [0089](adr/0089-reflected-sky-table.md) | Under the linear-light tier, a reflected sky as a table by height and gloss (`SkyTable`, `push_sky`), the curve a spot's cone fades by (`LinearLight::cone`), and translucent draws that receive shadows (`set_translucent_shadows`) |
| [0090](adr/0090-cost-of-a-linear-frame.md) | What a frame in linear light costs on the PC and the Web: a post stack in 32 bits by choice, the occlusion darkening in place, opaque draws near to far, a dynamic vertex uploaded once, warm-ups that queue |
| [0091](adr/0091-web-memory.md) | The memory a page holds: a refused allocation is seen and answered with a smaller picture or a message, a lost context comes back, a mesh goes to the GPU with its first draw, no copy nor target without a user |
| [0092](adr/0092-props-schema-and-instance-overrides.md) | A project's schema for `props` (type, default, range, unit, gizmo), the Inspector and the Scene view that follow it, saves that change only the lines that changed, and what a prefab instance overrides (scene v11, prefab v9) |
| [0093](adr/0093-package-sizes.md) | A package holds one form of each texture: KTX2 on the Web, BC blocks on the PC; what a browser or an adapter without them gets; what each kind of asset weighs in the zip |
| [0095](adr/0095-kept-dynamic-meshes.md) | A dynamic mesh the game names with an id and a version stays on the GPU: it is not compared nor sent again until the version changes; the PC and the Web |
| [0096](adr/0096-exact-rotation.md) | A transform's exact rotation, a quaternion kept bit for bit beside the angles; a file says the lowest version that holds it; `authored`, the scene as written for a project's own bake |
| [0097](adr/0097-several-blocks.md) | Several blocks of props on an entity, in order, a kind more than once, each on or off; an entry per block in the baked section (TSCN v17); an instance changes a block by kind and occurrence |
| [0098](adr/0098-more-types-of-props.md) | Enumerations, flags, structures and lists of them, references to a block and curves in props: names in the scene, positions in the blob (TSCN v18), a schema a tool can write, what the reader weighs |
| [0099](adr/0099-large-scenes-in-the-editor.md) | The editor on scenes of ten thousand entities: a scene that notes where it is written, undo steps that hold the edit, one entity resolved again in place, marks kept as a picture, and a budget test that counts the work of a frame |
| [0100](adr/0100-play-the-game-on-the-open-scene.md) | The editor plays the project's game on the open scene: `Platform::play_link` (what to open, the files that changed, Pause and Step) as plain data, variables and a control file for a host, and a project's command after a save that runs only once the person allows it |
| [0101](adr/0101-transform-tools.md) | The editor's transform tools: local axes and pivot, steps of the project and the session, the absolute grid, vertex and surface snap, a selection as one body and what a transform cannot hold of it, view modes |
| [0102](adr/0102-shape-tool.md) | The editor's Shape tool: dots on colliders, lights, the sun and a schema's gizmos that change the numbers the Inspector shows; a gizmo's offset, scale, color, arrow and label in `props.schema.ron` |
| [0103](adr/0103-prefab-changes-and-variants.md) | What an instance changes in its prefab, one thing at a time: a part's model and light, parts removed and added, one given to the prefab or taken back; variants, a prefab with a `base`; an instance in the place of an entity; parts, overrides and variants in the editor, and what an undo of an apply undoes |
| [0104](adr/0104-tags-problems-autosave.md) | An optional list of the project's tags; `scene check` as a library whose problems lead to their entity; the Problems tab; unsaved edits kept on the side and offered after a crash |
| [0105](adr/0105-levels-in-several-files.md) | A level in several files: a scene lists its parts, `Scene::load` joins them into what one file would be, and `scene check` says each problem in the file it is in |
| [0106](adr/0106-materials-and-folders.md) | A material dropped on a surface in the Scene view, a slot for each submesh, folders in the asset browser; why the Scene view does not run a project's own shading |
| [0107](adr/0107-effects-and-cameras-on-entities.md) | A particle effect and a camera on an entity: tables beside the nodes (TSCN v19), a player of effects with fixed arrays, a `far` that leaves whole models out |
| [0108](adr/0108-paths.md) | Paths through points, straight or a centripetal Catmull-Rom curve: one sampler in `trino-core` that the editor and a game share, by segment and by distance; its points moved, added and deleted in the Scene view |
| [0109](adr/0109-several-entities-at-once.md) | The Inspector on several entities: the difference of one edit written to all, field by field; mixed values; what a default is; one searchable picker for every reference; lists put in order by dragging; values on the clipboard |
| [0110](adr/0110-hierarchy-clipboard-and-search.md) | Copies, moves and searches in the Hierarchy: what a reference in a copy names, where a dropped row goes, the grammar of the search |
| [0111](adr/0111-projects-of-thousands-of-assets.md) | The editor on projects of thousands of assets: the Assets tab lays out the cards in view and keeps its list, pictures are made when shown, and meshes go to the graphics card when a view draws them |
| [0112](adr/0112-references-follow-renames-and-moves.md) | A rename or a move takes the references along, in one undo step; what is ambiguous is refused; other files are named, not written |
| [0113](adr/0113-pipelines-at-first-use.md) | A pipeline is built by the first draw that binds it, not with its whole family; the Web's warm-up hands over one step after a frame and waits for the browser; the Web asks for what the current settings draw |
| [0114](adr/0114-helper-and-spring-joints.md) | Helper joints (`TMDL HLPR`, twist and bend correctives after foot IK on PC and Web) and spring joints (`TMDL SPRG`, `Springs<N>`, `Renderer::pose_springs`, presentation-only Verlet chains with body colliders on PC, Web and 3DS) |
| [0115](adr/0115-toon-ramp-and-hull-outline.md) | Toon look: bands of light and hull outlines along smooth normals on PC and Web (TMDL `TOON`, TSCN v21), a baked shell on the consoles |
| [0116](adr/0116-standard-humanoid.md) | One humanoid skeleton with VRM 1.0's names on three tiers, weights by rule, clips by code; `anim fit` takes a clip to other proportions with the feet planted; nothing at run time |
| [0117](adr/0117-faces.md) | Faces: joints on PC and Web, eye and mouth cells on the consoles, one `Face` API (`TFAC`) |
| [0118](adr/0118-old-street.md) | The old street: one reference place for the environment art (#381), one scene for every target, six cameras that never move, budgets and when its goldens are blessed |
| [0119](adr/0119-debug-views.md) | Debug views: what a surface is made of, drawn in a second pass of values and read at a pixel; a material's preview at its real size |
| [0120](adr/0120-texel-density.md) | Texel density (texels over surface) in `texel_density::triangle`, targets per project, a texture budget for the PC and the Web counted with its mips |
| [0121](adr/0121-surface-maps.md) | Surface maps on the PC and the Web: normal, occlusion / roughness / metalness and height textures as data (`kind`, BC4/BC5/BC7, linear KTX2), one interned `Surface` per draw or submesh with the layers in it, `maps` and `layers` in material files, TSCN v23, `bake_light` for the consoles |
| [0122](adr/0122-parallax-occlusion.md) | Parallax occlusion mapping on the PC and the Web: depth from a surface's height in metres, a fade by distance, the relief's own shadow, optional written depth, a level per quality preset, the `steps` debug view |
| [0123](adr/0123-surface-palettes.md) | Surface palettes: up to 16 surfaces in two texture arrays, picked per vertex and blended by height on the PC and the Web, mean colors on the consoles; a fourth, projected and waterline-wet ground layer |
| [0124](adr/0124-relief-that-breaks-the-outline.md) | Relief that breaks the outline: `relief_edges` on a model has the bake cut a strip along its sharp edges and push it in by the material's height; kit borders and sockets hold, levels of detail are cut without it, a console has none unless named |
| [0125](adr/0125-trim-sheets.md) | Trim sheets: one layout of strips in text (`*.trim.ron`) read by the check, `model inspect`, the editor and Blender; a sheet swaps for another of its layout |
| [0126](adr/0126-modular-kits.md) | Modular kits: `*.kit.ron` over prefabs, sockets as `snap.*` markers, checks of the baked parts, runs along a path, seeded loosening; nothing new on a console |
| [0127](adr/0127-building-helpers.md) | Building helpers in Blender: foundations, crooked beams, worn edges, roof edges, masks as `_ENTRY`, `_DIRT`, `_OCCL`, `_WET`; the same bytes twice |
| [0128](adr/0128-painted-masks-per-instance.md) | Painted masks per placed instance: `.tpnt` files (entry, dirt, occlusion, wet), automatic masks from the placed scene, one mesh and a `TPNM` mask per painted copy on the PC and the Web (TSCN v25), recolored model copies on the consoles, a brush in the Scene view and `cargo xtask paint` |
| [0129](adr/0129-projected-decals.md) | Projected decals: a projector cut against the static triangles when the scene is resolved, one mesh per order, material and cell on every target; `Burn` paints it into vertex colors |
| [0130](adr/0130-foliage.md) | Wind and foliage rules: a per-species sway on PC and Web, plants scattered from a rules file (`TFOL` patches drawn instanced and thinned on PC and Web, merged patches on the consoles), a species may cast shadows |
| [0131](adr/0131-ground-in-blender.md) | Proposed: the ground stays a mesh made in Blender, with `conform` and `road`; a terrain of the engine's own is the owner's decision |
| [0132](adr/0132-levels-of-detail-made-by-the-bake.md) | Levels of detail made by the bake: our own simplifier, `lod: Auto` from an error in pixels, 10 % to come back, a dissolve on the PC and the Web |
| [0134](adr/0134-static-merging-and-proxies.md) | Static pieces merged into clusters at the bake, proxies for buildings seen from afar, decided by cost per platform; collision, names and props unchanged |
| [0135](adr/0135-sun-shadow-cascades.md) | The sun's map in up to four cascades on the PC and the Web: one atlas, maps kept while they hold, one map (the default) as before |
| [0137](adr/0137-ambient-occlusion-under-msaa.md) | Under MSAA the ambient occlusion reads one single-sampled copy of the depth (its first sample) and leaves open pixels alone; a switch of MSAA forgets the old depth |
| [0133](adr/0133-house-interiors.md) | Houses with interiors: the street as a cell, portals that open and shut with rooms loaded before their door does, cells turned about Y, an environment per cell, TSCN v22 chunks |
| [0136](adr/0136-story-scenes.md) | Story scenes: painted panels with camera moves, captions, voice and music as `*.story.ron` (`TSTO`), timed by `dt` alone, covering an asset group's load; two layers on the N64 |

## Plans and history

- [plans/n64-throughput.md](plans/n64-throughput.md): the N64 throughput plan, with each
  item's measured result.
- [PLANO_ENGINE_TRINO.md](../PLANO_ENGINE_TRINO.md) and
  [PLANO_EXECUCAO_TRINO.md](../PLANO_EXECUCAO_TRINO.md) (Portuguese): the original
  architecture plan and the phase roadmap the engine was first built from. They are
  historical: the engine has since grown past them, and their 2D-first sequencing no
  longer describes the current design.
