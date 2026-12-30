# Feature tour

A section per feature area: what it is, what you touch (the API or the file), what each
platform gets, a picture where one exists, and where to read more. For the "which one do I
use" questions see [COOKBOOK.md](COOKBOOK.md); for an order to learn them in see
[LEARNING_PATH.md](LEARNING_PATH.md). The numbers come from `Caps`
([`crates/core/src/caps.rs`](../crates/core/src/caps.rs)) and the ADRs linked in each
section.

Platform columns use these names: **PC** (the native profile of `trino-platform-pc`),
**Web** (the same renderer in a browser), **N64** (with **+Pak**, the Expansion Pak's
8 MB tier) and **3DS** (with **New**, the New 3DS tier). The PC can also draw any
console's look (`TRINO_SIM=n64|3ds|n64x|3dsnew`); those console profiles follow the
console's column, not the PC's.

**Contents:** [Rendering](#rendering-the-software-tl-and-the-hardware-paths) ·
[2D](#2d-sprites-text-billboards-particles-two-screens) ·
[Models and animation](#models-animation-and-animation-graphs) ·
[Scenes](#scenes-prefabs-materials-fake-objects) · [Editor](#the-editor) ·
[Physics](#physics) · [Audio](#audio) · [UI](#ui-screens) ·
[Localization](#localization) · [Accessibility](#accessibility) ·
[Asset groups](#asset-groups-and-memory) · [Quality and post](#quality-presets-and-post-processing) ·
[Lights, shadows, AO, water](#local-lights-shadows-ambient-occlusion-water) ·
[Stereo 3D](#stereoscopic-3d) · [Netplay and replays](#players-replays-and-netplay) ·
[Profiling](#profiling) · [Robustness](#robustness) · [Shipping](#shipping) ·
[Web](#the-web-target)

---

## Rendering: the software T&L and the hardware paths

Trino transforms and lights 3D itself: `trino_core::render3d` is a deterministic software
T&L that runs on every target, and the backends rasterize its screen-space triangles. Each
platform then moves as many draws as it can onto its own hardware, decided per draw by a
check in the core that names a reason when a draw stays on the CPU. A surface is plain data,
`ModelParams` (tint, emissive, `Shading::{Gouraud, Flat, Unlit}`, double-sided, texture,
palette, pose, scrolling texture, decal…; on the PC and the Web also an emissive past white and metal): there are no free shaders, because the N64 could not run them.

**You touch:** `Renderer::draw_model`, `draw_model_matrix`, `draw_model_instances`,
`set_camera`, `set_light`, `ModelParams`; `[models.*]` in `assets/manifest.toml`.

**The camera** is `Camera3`: `eye`, `target`, `fov_y`, an `up` vector (roll; `Camera3::rolled(radians)`
banks it, a positive angle raising the horizon on the right) and a `near` plane (clamped to
0.025..1.0). The roll shows on every target. A near plane other than the default 0.05 gives a
finer z-buffer (on the N64 at 100 m: 0.13 m under 0.3, 0.76 m under 0.05) but keeps every draw
off the N64's RSP (`RspReject::CustomNear`), whose overlay bakes 0.05.
`Camera3::world_to_screen(point, screen)` is the T&L's own projection of a world point, for HUD
markers and speech balloons: `None` behind the near plane, a point (maybe off the picture) in
front of it, and `world_to_screen_visible` for on-picture only. [ADR 0059](adr/0054-camera-roll-near-plane-world-to-screen.md).

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Hardware vertex path | WGSL vertex stage, instanced (`pc_gpu_check`) | the same, on WebGPU or WebGL2 | Trino's RSP microcode, four overlays (`rsp_check`) | PICA200 vertex shader for static meshes (`gpu_check`) |
| CPU T&L for the rest | up to 8 workers past 2048 triangles | one thread | the 93 MHz VR4300 | the ARM11 (268 MHz, New: 804 MHz) |
| Depth buffer | `Depth32Float` | `Depth32Float` | the RDP's z (18 bits, compressed) | 24-bit (`DEPTH24_STENCIL8`) |
| Texture memory | no limit | 1 GB | 4 KB TMEM | 6 MB |
| Texture formats | BC1/BC3/BC7 | KTX2 (Basis) | CI4/CI8/I4/I8/RGBA16/RGBA32 | ETC1, ETC1A4, RGBA4… |

<img src="media/diagrams/platform-paths.svg" width="760" alt="Diagram: one draw_model call goes to a per-platform check; accepted draws run on the N64's RSP overlay, the 3DS's PICA200 shader or a WGSL vertex stage on the PC and the Web; rejected draws run the core's CPU T&L." />

*Where one `draw_model` call runs on each machine. Hand-written SVG
(`docs/media/diagrams/platform-paths.svg`).*

<img src="media/scene-shot-platforms.png" alt="The showcase river scene rendered three times from the same camera: the PC's native profile at 1280x720, the N64 profile at 320x240 and the 3DS profile at 400x240." />

*One scene file, three looks. Produced by `cargo xtask scene shot scenes/showcase.scene.ron
--platform pc|n64|3ds` (`--platform web` gives the PC's frame byte for byte) and placed
side by side with ImageMagick. The real console frames, from ares and Azahar, are in the
[README](../README.md#one-scene-three-machines).*

A draw takes any matrix. One that stretches unevenly, shears or mirrors is lit and culled as
the mesh baked that way on the PC and the Web (`Caps::any_scale`,
[ADR 0081](adr/0081-any-scale-and-mirror.md)). The N64 and the 3DS light a stretched curve by
the matrix and show a mirrored model's inside: bake those at their size. A game that rewound
mirrored triangles by hand keeps that for the consoles alone ([CHANGELOG](../CHANGELOG.md)).

Translucent draws sort by distance. On the PC and the Web a game can say otherwise
(`Caps::draw_order`, [ADR 0082](adr/0082-blend-and-order.md)): `ModelParams::with_order` puts a
draw under or over the others of its batch (a 2D draw, any `set_camera` and a `set_linear_blend`
that changes the scene end one), and `DrawFlags::BLEND` makes one blend at full alpha.
`set_dynamic_mesh_limit` raises the 256 `draw_mesh` calls a frame, and `dropped_meshes` says
which ones drew nothing.

Three more modes there (`Caps::draw_modes`, [ADR 0085](adr/0085-cutoff-back-faces-multiply.md)):
`set_alpha_cutoff` picks the alpha a leaf is cut at, in the picture and in its mapped shadow (the
sun's, or a marked lamp's); `set_back_faces` draws only the faces that turn away, for an outline by
an inverted hull, mirrored or not; and `Blend::Multiply` darkens or tints what is behind, fading to
nothing in fog. The consoles cut at one half, draw front faces and take a multiply as an ordinary
blend.

A frame in linear light can cost half its color memory
([ADR 0090](adr/0090-cost-of-a-linear-frame.md)): `PostSettings::precision` at `Bits32` draws the
post stack's scene and its bloom in 32 bits a pixel where the adapter can, with coarser steps.
Opaque draws go from near to far, and `with_order` puts a sky or a sea after them.

Under `linear_light` surfaces can mirror a sky of any shape by height, thin bright horizon included
(`SkyTable`, `push_sky`), a spot fades by the curve the game picks (`LinearLight::cone`), and glass
or smoke can take the shadows that fall on it (`set_translucent_shadows`): PC and Web,
[ADR 0089](adr/0089-reflected-sky-table.md).

A game can write its own textures while it runs, on the PC and the Web
([ADR 0086](adr/0086-runtime-textures.md)): a canvas, a player's emblem, a minimap.
`write_texture` takes a handle, the pixels and a version; the same version uploads nothing, a new
one shows in the same frame, and the handle goes wherever a sprite's does. The consoles refuse it
(`Caps::max_runtime_textures`).

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#rendering), ADRs
[0003](adr/0003-software-tnl-3d.md) (software T&L), [0007](adr/0007-n64-rsp-tnl.md) and
[0018](adr/0018-n64-rsp-coverage-and-water.md) (N64 RSP),
[0012](adr/0012-console-hardware-paths-and-honest-n64-timing.md) (3DS PICA200),
[0016](adr/0016-pc-hardware-tnl.md) (PC GPU path and instancing),
[0017](adr/0017-texture-formats.md) (texture formats),
[0042](adr/0042-dynamic-meshes.md) (dynamic meshes, PC and Web),
[0058](adr/0058-ribbons.md) (lines, trails and ropes over them),
[0046](adr/0046-render-targets.md) (render targets, PC and Web);
skills [`add-asset`](../.agents/skills/add-asset/SKILL.md),
[`n64-performance`](../.agents/skills/n64-performance/SKILL.md).

## 2D: sprites, text, billboards, particles, two screens

2D draws in the same renderer and the same frame as the 3D. Screen-space draws
(`draw_sprite`, `fill_rect`, `draw_text` with bitmap fonts) make HUDs; world-space
billboards (`draw_billboard`) are z-tested and fogged with the 3D and carry particles
(`ParticleSystem`, `*.particles.ron`) and impostors (a model pre-rendered into an atlas).
`Renderer::on_screen(Screen::Bottom)` sends the next draws, 2D and 3D, to the 3DS touch
screen; single-screen targets return `false` so the game skips them.

For titles and free-form HUDs, `draw_text_fx` turns a block of text, poses every letter
and outlines it (`text_glyphs` hands out the laid-out glyphs to a game that wants to draw
them itself), `set_scissor` cuts the 2D draws to a rectangle, and `draw_triangles_2d`
draws colored or textured triangles in screen space (panels of any shape, speech bubbles,
gauges). The PC and the Web have the three (`Caps::text_effects`, `scissor`,
`triangles_2d`); the consoles draw plain text, nothing clipped and no triangles.
`SpriteParams::filter` smooths a sprite that is turned or drawn at another size, without
showing its neighbors in the atlas (`Caps::sprite_filter`: the PC and the Web). Its outline is
smooth only with a transparent texel around the shape, inside the region ([ADR 0070](adr/0070-sprite-filter.md)).

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Sprites per frame (strict mode) | no limit | no limit | 512 | 4096 |
| Largest texture side | 4096 | 4096 | 256 | 1024 |
| Glyph effects, scissor, 2D triangles | yes | yes | no | no |
| Filter per sprite | yes | yes | no | no (always bilinear) |
| Second screen | simulated by the 3DS profile | — | — | the 320x240 touch screen |
| Particle caps | `particle_scale` of the quality preset | same | the effect's N64 cap | the 3DS cap, ×2 on a New 3DS |

<img src="media/readme/3ds-two-screens.png" width="640" alt="Both 3DS screens captured from Azahar: castle64 with a map, counters and touch buttons on the bottom screen; Solid Eleven with a radar and substitution tiles below." />

*Both 3DS screens of castle64 and Solid Eleven, framebuffers dumped from Azahar by
`cargo xtask test 3ds`.*

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#2d-in-the-same-pipeline),
[ADR 0005](adr/0005-backlog-pass-formats-and-services.md) (fonts, billboards, particles),
[ADR 0009](adr/0009-platform-aware-authoring.md) (impostors); the legacy 2D-only examples
are `examples/platformer` and `examples/hello-sprite` (a redesigned 2D system is on the
[BACKLOG](BACKLOG.md)).

## Models, animation and animation graphs

glTF masters (or placeholder "fake objects") bake to TMDL, the engine's mesh format: a
rigid skeleton of up to 32 joints (each vertex follows one, the N64-era limb model) or
opt-in smooth skinning (two weights; the PC and the Web take up to 128 joints and four weights
with `skinning = "smooth4"`, [ADR 0055](adr/0055-skeleton-tier.md)), clips sampled at `anim_fps`, color slots a palette recolors per
draw, LOD chains and impostors. Character logic is data: an animation graph
(`assets/anim/<name>.anim.ron`) has states, 1D and 2D blend spaces, transitions, layers
with joint masks, clip events and root motion, and returns an `AnimRef` every backend
already draws.

**You touch:** `ModelParams::anim` (`AnimRef`), `trino_core::anim::{AnimGraphInstance,
GraphBlob, GraphTables, GraphInstance}`, `Renderer::{push_pose, push_joint_pose}`; manifest keys `events`,
`root_motion`, `anim_compression`, `ik`, `joint_bounds`; `Renderer::marker_world`,
`joint_world`, `joint_bounds`; `cargo xtask model inspect`, `anim check|simulate`.

**A pose from code.** On the PC and the Web a game that has its own animator gives the
joints' matrices and the renderer does the rest:
`params.anim = renderer.push_joint_pose(model, &joints, None)`, once a frame, for any draw of
that model. The model needs a skeleton, not clips.
[ADR 0078](adr/0078-joint-poses.md).

**Markers and joint boxes.** A glTF empty (a hand socket, a hinge, a pin) bakes as a named
marker on the joint it follows, so a thrown object starts at the hand:
`renderer.marker_world(model, "hand_r", anim, &transform.matrix())` is its world matrix for
the draw's `AnimRef` and model matrix, from the pose the renderer draws with (layered poses and
foot IK included), and it works in a headless run. `joint_bounds = true` adds an AABB per joint
(`renderer.joint_bounds(model, joint)`) for hit tests against a part. A model without empties
bakes byte for byte as before. [ADR 0057](adr/0057-model-markers-and-joint-bounds.md).

| `Caps::anim_layers` (layers / clip samples per pose) | PC | Web | N64 | +Pak | 3DS | New |
|---|---|---|---|---|---|---|
| | 4 / 12 | 4 / 12 | 1 / 3 | 2 / 6 | 2 / 6 | 4 / 12 |
| Foot IK by default (`Caps::anim_ik`) | yes | yes | no (`FootIk::force`) | no | yes | yes |

<img src="media/editor-animation-walk.png" width="760" alt="The editor's Animation tab playing the robot's walk clip, with playback controls and measurements that warn about foot slide and a foot below the floor." />

*The editor's Animation tab on the showcase robot (`cargo xtask editor .`, Animation
tab).*

Read more: [ADR 0004](adr/0004-authored-content.md) (rigid animation),
[0034](adr/0034-animation-graphs-and-clip-data.md),
[0039](adr/0039-animation-layers-2d-blend-inertialization.md),
[0040](adr/0040-graph-tables-and-crowd-instances.md),
[0057](adr/0057-model-markers-and-joint-bounds.md) (markers); skills
[`animation`](../.agents/skills/animation/SKILL.md),
[`blender-asset`](../.agents/skills/blender-asset/SKILL.md).

## Scenes, prefabs, materials, fake objects

Levels are text: `scenes/*.scene.ron` (nested entities, transforms in degrees, models,
materials, colliders, sounds, cells and portals, environment), `prefabs/*.prefab.ron`
(linked instances with overrides), `assets/materials/*.material.ron` and `*.prim.ron`
fake objects (box, sphere, ramp…, baked like any glTF). The editor and any agent edit the
same files, and a running editor or scene player reloads them. An entity's `platforms`
block swaps its model, material or scale per target, or leaves it out. An entity can also
carry typed game data, `props` (a kind and fields, with references to other entities),
baked next to the nodes and read without allocation with `BakedScene::props(node)`
(ADR 0053); `assets/props.schema.ron` gives each field a type, a range, a unit and a gizmo in
the editor (ADR 0092), which its Shape tool drags (ADR 0102), and a field can be a choice, flags, a
structure, a list of structures, a reference to one block of another entity or a curve (ADR 0098). A prefab
instance can move a part, change one key of its props, its model, light,
shadow or collider, take parts out and add its own, and still follow its prefab; a prefab variant is a
prefab that follows another one the same way (ADR 0103). A model baked with `submeshes = true` keeps one range per glTF material (up to
8, a texture each) and an entity gives each range a material with `materials: [..]`
(ADR 0059).

**You touch:** the RON files; `cargo xtask scene check|export|budget|shot`; at run time a
`[scenes.*]` bake read by `BakedScene` or `scene export` output read as
`trino_core::SceneNode` data, usually spawned into an `EntityStore<N>`
(see [ENTITIES.md](ENTITIES.md)).

<img src="media/scene-variants-platforms.png" width="420" alt="The same scene as the PC, the N64 and the 3DS draw it, with per-platform variants: a model swapped and one left out on a console." />

*Per-platform variants of one scene, from the editor's Game view (ADR 0009).*

Read more: [ASSETS.md](ASSETS.md), [ADR 0004](adr/0004-authored-content.md),
[0009](adr/0009-platform-aware-authoring.md), [0053](adr/0053-scene-props.md),
[0092](adr/0092-props-schema-and-instance-overrides.md),
[0098](adr/0098-more-types-of-props.md), [0102](adr/0102-shape-tool.md),
[0055](adr/0059-tmdl-submeshes.md); skill
[`scene-authoring`](../.agents/skills/scene-authoring/SKILL.md).

## The editor

`cargo xtask editor` opens a project launcher; `cargo xtask editor .` opens the engine's
own scenes. Scene and Game views run the real renderer: the Game view draws the scene as
a chosen target does (PC, Web, N64, +Pak, 3DS, New 3DS) with that target's budget HUD.
Hierarchy, Inspector, Assets, prefabs, per-platform variants, LOD and impostor baking,
particles, Animation, UI, Localization, Accessibility, Mixer, Memory, Profiler and Net
tabs. With several entities selected the Inspector edits what they share, shows what they differ in, and
marks what is not at its default ([ADR 0109](adr/0109-several-entities-at-once.md)).
Every action writes a text file, so `git diff` shows it and an agent can do the same.
A scene of ten thousand entities opens in a tenth of a second and saves in a third; a frame
of a drag of one entity takes 4 ms of processor time, and 20 to 38 ms when the drag moves the whole
level ([ADR 0099](adr/0099-large-scenes-in-the-editor.md#measures) has the table). A project of
5,000 models opens drawing only the pictures of the cards in view, and the Assets tab costs what those
cards cost ([ADR 0111](adr/0111-projects-of-thousands-of-assets.md)).

<img src="media/editor-budget-960x600.png" width="760" alt="The editor with the Game view simulating the N64 and its budget HUD: CPU versus RSP time and the reasons draws leave the RSP." />

*The Game view's platform budget at 960x600, captured with the editor's screenshot hook
(`TRINO_EDITOR_SCREENSHOT`, the [`editor`](../.agents/skills/editor/SKILL.md) skill).*

Read more: [ADR 0009](adr/0009-platform-aware-authoring.md); skill
[`editor`](../.agents/skills/editor/SKILL.md).

## Physics

`trino_core::physics` is core-only and deterministic: the same bits on every target, so
recordings and lockstep agree. A `StaticWorld` grid (in buffers the caller owns), raycasts
and overlaps with layer masks, sphere/capsule/box casts exact against boxes, ramps and
triangle meshes, `TriggerTracker` (Enter/Stay/Exit), and `CharacterController<S>` with
steps, snap-down, slopes, one-way and moving platforms, coyote time and jump buffering,
in `f32` or the Q16.16 `Fx`. Mesh colliders bake from the manifest (`collision = ...`)
to `TCOL`; `CellWorld` streams physics per portal cell. A box turned about Y is exact in
rays, casts, overlaps and triggers (a tilted one collides as its bounds), and
`penetration` says how deep a shape overlaps a solid or mesh and which way is out.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Mesh-collider triangles per level (`Caps::max_collision_tris`) | 1 000 000 | 1 000 000 | 4096 | 16 384 |
| Character body | a box on every tier (`capsule_bodies` false: one result everywhere) | | | |

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#physics-issue-66-adr-0035),
[PLATFORMS.md](PLATFORMS.md#physics-on-each-platform-adr-0035),
[ADR 0035](adr/0035-physics-2.md); the worked example
`scenes/physics_playground.scene.ron`; `cargo xtask physics check|query|layers` (`query --penetration` too).

## Audio

One WAV master per sound bakes to the codec each platform's hardware plays best;
music streams everywhere. Mixing (master × bus × duck) is core arithmetic, so every
backend mixes alike. `Audio::play_sound`, `play_sound_with` (positional voices),
`play_music`, `set_bus_volume`; `assets/audio.toml` is the project's mix.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Codec | Ogg Vorbis (lewton) | Ogg Vorbis | VADPCM (Trino's encoder; Opus opt-in) | DSP-ADPCM |
| Streaming | worker thread + lock-free ring | 8192-sample chunks ≤ 1 s ahead | wav64 from the cartridge | RomFS chunks, an audio thread on the worker core |
| Bus filters | low-pass, high-pass, band-pass | the same, as `BiquadFilterNode`s | none | none |
| `pause_bus` | yes | yes | no | yes |
| Stereo music (`[music.*]`) | yes | yes | averaged to mono | averaged to mono |
| A stereo track as a voice (`play_music_voice`), the music's width (`set_music_width`) | yes | yes | no | no |
| Music pan | yes (a stereo track: balance) | the same | yes | yes |
| Pitch range | 0.25..=4 | 0.25..=4 | 0.5..=2 (at most 44.1 kHz) | 0.5..=2 |

`Audio::audio_features()` says which of these a backend does. A `.ogg` master ships as it is on the
PC and the Web.

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#audio-issue-53),
[ADR 0021](adr/0021-audio-pipeline.md), [ADR 0044](adr/0044-bongo-kart-audio-study.md)
(pitch, voice pools, music layers, filters), [ADR 0061](adr/0061-audio-bus-followups.md)
(high-pass and band-pass filters, `pause_bus`, the music's pan, a wider pitch range, Ogg masters); skill
[`add-asset`](../.agents/skills/add-asset/SKILL.md); `cargo xtask audio
inspect|report|preview|mix`.

## UI screens

Menus, HUDs and dialogs are `ui/<name>.ui.ron` screens: virtual units against a 320x240
reference, a whole-pixel scale per output, the root inside the target's safe area,
`screen: Bottom` nodes on the 3DS touch screen, focus by pad, mouse or touch. The core
(`trino_core::ui`, `no_std`, no allocation) lays out and draws with `fill_rect`,
`draw_sprite` and `draw_text`, so every backend runs it. Every new project starts with
title, pause, options and controls screens.

**You touch:** `ScreenBlob`, `Ui<N>`, `UiEnv`, `UiEvent`; `cargo xtask ui
check|shot|export|list`; the editor's UI tab.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| UI nodes / 2D draws per screen | 512 / 16 384 | 512 / 16 384 | 128 / 384 | 128 / 2048 |
| Safe area | none | the page's (a phone's notch) | 16x12 px (TV overscan) | none |

| PC | N64 | 3DS |
|---|---|---|
| <img src="../tests/golden/pc/ui_title_pc.png" width="300" alt="The starter title screen at 1920x1080 on the PC: the game's name and Play, Achievements, Options, About buttons." /> | <img src="../tests/golden/pc/ui_title_n64.png" width="240" alt="The same title screen at 320x240 on the N64, inside the TV-safe area." /> | <img src="../tests/golden/pc/ui_title_3ds.png" width="200" alt="The same title screen on the 3DS: the name on the top screen and the buttons on the touch screen." /> |

*The starter title screen on three targets: goldens of
`xtask/tests/ui_goldens.rs::starter_screens_match_their_goldens_on_every_profile`; render
any screen with `cargo xtask ui shot <screen> --platform pc|n64|3ds|web`.*

Read more: [ASSETS.md](ASSETS.md#ui-screens), [ADR 0024](adr/0024-ui-system.md); skill
[`ui-authoring`](../.agents/skills/ui-authoring/SKILL.md).

## Localization

String tables (`assets/i18n/<lang>.ron`) with a fallback chain, CLDR plurals and locale
formats (numbers, money in minor units, dates) written into a `TextBuf` with integers
only, so every target prints the same digits. Fonts with `chars = "auto"` bake exactly the
glyphs the shipped languages use, per language if asked (`per_language`), within the
N64's TMEM.

**You touch:** `trino_core::i18n::Localizer` (`load`, `pick`, `tr`, `tr_fmt`, `plural`),
`Platform::system_language`; `cargo xtask i18n check|pseudo|export|import|stats|fonts`;
the editor's Localization tab.

| System language | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| | `TRINO_LANG`, else the OS | `?lang=`, else `navigator.language` | none: the game's default, then the saved choice | the system setting |

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#localization-issue-59),
[ADR 0026](adr/0026-localization.md); skill
[`localization`](../.agents/skills/localization/SKILL.md).

## Accessibility

The player's settings (`AccessSettings`: color-vision mode, text scale 100–200 %, high
contrast, captions, reduced motion, the flash guard, hold-to-toggle) and the pieces that
honor them with no backend code. Color vision is content: semantic colors in
`assets/palettes.ron` carry an alternative per mode, and the game passes the mode's color
as the tint or palette it already draws with, so the N64 pays nothing extra.

**You touch:** `Platform::access`/`set_access`, `AccessBlob`, `Captions`, `CameraFx`,
`ScreenFlash`, `HoldToggle`, `UiEnv::with_access`; `cargo xtask access check|shot`; the
editor's Accessibility tab.

| Color vision off | Deuteranopia simulated |
|---|---|
| <img src="../tests/golden/pc/access_palettes.png" width="320" alt="Semantic palette swatches for each color-vision mode (off, protan, deutan, tritan, gray) and a caption box." /> | <img src="../tests/golden/pc/access_cvd_deuteranopia.png" width="320" alt="The same swatches through a deuteranopia simulation: each mode's alternatives stay apart." /> |

*Palettes per mode and the same frame as a deuteranope sees it: goldens of
`xtask/tests/access_goldens.rs`; `cargo xtask access shot <screen|scene.ron> --view
deuteranopia` renders your own.*

Read more: [ACCESSIBILITY.md](ACCESSIBILITY.md), [ADR 0027](adr/0027-accessibility.md);
skill [`accessibility`](../.agents/skills/accessibility/SKILL.md).

## Asset groups and memory

Assets load in groups: `boot` at boot, the rest when the game calls
`Platform::load_group`, each a `TBND` bundle compressed with what the platform decodes
cheaply. Loading never blocks a frame: the host pumps the loader for
`Caps::load_budget_us` before the update. One memory plan per console tier drives strict
mode, `cargo xtask assets report|check` and the editor's Memory tab.

| | PC | Web | N64 | +Pak | 3DS | New |
|---|---|---|---|---|---|---|
| RAM a game plans for (`Caps::ram_bytes`) | no budget | no budget | 4 MB | 8 MB | 64 MB (a `.3dsx`) | 64 MB |
| Load time per frame (`load_budget_us`) | 8 ms | 8 ms | 4 ms | 4 ms | 6 ms | 6 ms |
| Compression | LZ4 | LZ4 (TPAK) | libdragon `mkasset` levels | same | LZ4, decoded on the worker core | same |

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#asset-groups-and-memory-issue-56),
[ADR 0022](adr/0022-asset-groups-and-memory.md); skill
[`add-asset`](../.agents/skills/add-asset/SKILL.md).

## Quality presets and post-processing

The consoles have one hardware table each; a PC or a browser can be a phone or a desktop
GPU. `trino_core::quality` names Low, Medium, High and Ultra (render scale, dynamic
resolution, MSAA, AO cap, shadow and post levels, LOD bias, particle scale, frame limit),
picked by a calibration bench on first launch. `Renderer::set_post` asks for exposure, a
tonemap, bloom, a grading LUT, vignette and grain: a full HDR stack on the PC and the Web,
grading baked into colors and glow billboards on the consoles.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Quality | Low…Ultra, auto-detected (Steam Deck preset) | Low…Ultra, phones start Low | fixed Low | fixed Low (New: Medium) |
| Post tier (`Caps::post_tier`) | Full (HDR) | Full | Baked | Baked |

| Quality Low (PC) | Post stack (PC) |
|---|---|
| <img src="../tests/golden/pc/quality_low.png" width="320" alt="A test scene at the Low preset: a sphere and boxes at a reduced render scale." /> | <img src="../tests/golden/pc/post_native.png" width="320" alt="Color cards with bloom and grading through the PC's HDR post stack." /> |

*Goldens of `crates/platform-pc/tests/quality.rs` and `crates/platform-pc/tests/post.rs`;
`cargo xtask scene shot <scene.ron> --post on|off|bloom` renders a scene through them.*

Read more: [PLATFORMS.md](PLATFORMS.md#quality-presets),
[ADR 0023](adr/0023-quality-presets.md), [ADR 0033](adr/0033-post-processing-stack.md),
[ADR 0043](adr/0043-bongo-kart-render-study.md) (mipmaps, additive blending, two-color
ambient).

## Local lights, shadows, ambient occlusion, water

One API each, a tier per platform from `Caps`: you author once and each machine draws the
best it can afford.

| | PC / Web | N64 | 3DS |
|---|---|---|---|
| `LocalLight` (`set_local_lights`) | per pixel, 8 a frame, highlights and wet floors | per vertex, 2 (a lit draw leaves the RSP) | per vertex, 4 |
| Lights in scenes (the `light` component, `LightPicker`) | the best 8 from the camera, 2 of them with a shadow | the best 2, when the game calls the picker | the best 4 |
| Effects in scenes (the `particles` component, `EffectPlayer`) | each effect's cap × the quality's | each effect's N64 cap, or off | each effect's 3DS cap |
| `ModelParams::shadow` | a shadow map with PCF | a blob per caster, 2 planar casters a frame | planar, stencil-merged |
| Ambient occlusion | screen-space (`set_ambient_occlusion`) | baked into vertex colors (`ao = {..}` in the manifest) | baked |
| `ModelParams::water` | per pixel: Fresnel, glint, foam | per vertex, the RDP's two-cycle blend, its own RSP overlay | a PICA200 vertex program |

<img src="media/readme/tiers.png" width="760" alt="Local lights, water and shadows as the PC, N64 and 3DS draw them: per-pixel lights vs per-vertex; per-pixel water vs the RDP's blend vs a PICA200 program; a shadow map vs a blob vs a planar shadow." />

*The same three features on three tiers, from the PC's native, N64 and 3DS profiles
(goldens `lights_*`, `water_*` and `shadows_*` in [`tests/golden/pc`](../tests/golden/pc)).*

Read more: ADRs [0010](adr/0010-local-lights-per-tier.md), [0088](adr/0088-scene-lights.md),
[0025](adr/0025-shadows-per-tier.md), [0014](adr/0014-ambient-occlusion-per-tier.md),
[0015](adr/0015-water-surfaces-per-tier.md), [0011](adr/0011-texture-filter-and-detail.md)
(texture filter and detail layer).

## Stereoscopic 3D

The 3DS top screen draws one picture per eye while the slider is up; the game still draws
its frame once. `Renderer::set_stereo` (before the first top-screen draw) records the top
screen and replays it per eye through an off-axis camera; `set_layer_depth` and UI nodes'
`depth` float 2D. A governor falls back to mono when a frame misses its budget. The N64
and the Web have no stereo screen (no-ops); the PC's 3DS profile previews it.

<img src="../tests/golden/pc/stereo_anaglyph.png" width="400" alt="An anaglyph preview of a stereo frame from the PC's 3DS profile: red and cyan fringes around objects at different depths." />

*The PC's 3DS-profile stereo preview as an anaglyph (`TRINO_STEREO=anaglyph`), golden of
`crates/platform-pc/tests/stereo.rs`.*

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#stereoscopic-3d-issue-63),
[ADR 0032](adr/0032-stereoscopic-3d.md).

## Players, replays and netplay

`Platform::players()` gives every local player's input (four seats). `trino_core::replay`
records what each update was given (`TREC`) with the game's `state_hash` every few frames,
and a replay names the first frame that differs, on any target. `trino-net` runs the whole
session under ggrs rollback (`Game::save_state`/`load_state`) over UDP, WebRTC or a
simulated network, with a lobby, NAT punching, a relay and spectators; two 3DS run delay
lockstep over local wireless. How to shape the game's state for this:
[ENTITIES.md](ENTITIES.md). A simulation tuned at a fixed step uses `FixedStep` (integer
time, capped catch-up, an `alpha` for interpolated drawing) and a seeded `Rng` (SplitMix64,
hashed with `Rng::hash_into`): the cookbook has the recipes for a fixed-step loop, timers
and sequences as data, and checkpoints as a copy of plain state. Rotations (`Quat`, `EulerOrder`), the scalar helpers a port
needs (`scalar::lerp`, `smooth_damp`, `move_towards`…), keyframe `Curve`s authored as
`*.curve.ron`, and color `Gradient`s are in the core; a particle effect reads them through
`ParticleLook`. The balance is a typed table (`[tuning.*]`, [ADR 0087](adr/0087-tuning-tables.md)): RON
checked by line, constants on every target, changed in the running game on the PC.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| Local players | up to 4 (keyboard, pads) | up to 4 | 4 controller ports | 1 |
| Record / replay | `TRINO_RECORD` / `TRINO_REPLAY` | `?record` / `?replay=` | the debug channel | the debug channel |
| Online | rollback over UDP | rollback over WebRTC | — | lockstep over local wireless (two Azahar instances) |

Read more: [PLATFORMS.md](PLATFORMS.md#players-recordings-and-netplay-on-each-platform-adr-0036-adr-0041),
ADRs [0036](adr/0036-players-replays-netplay.md), [0041](adr/0041-netplay-follow-ups.md);
skill [`netplay`](../.agents/skills/netplay/SKILL.md).

## Profiling

`zone!("name")`, `trace::counter` and frame marks record into a ring the host installs,
compiled out unless `trino-core/trace` is on. Every target prints the same `TRINO_TRACE:`
lines over the debug channel it has; `cargo xtask trace collect|report|diff` turns them
into Perfetto JSON, statistics and diffs; the PC can feed Tracy; the editor has a
Profiler tab. The N64 adds backend counters, per-command RSP cost (`--prof rsp`), a CPU
sampler (`--prof sample`) and `perf ab` over eight code layouts.

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#timeline-traces-adr-0030), ADRs
[0030](adr/0030-unified-profiler.md), [0038](adr/0038-performance-instrumentation.md);
skills [`profiling`](../.agents/skills/profiling/SKILL.md),
[`n64-performance`](../.agents/skills/n64-performance/SKILL.md).

## Robustness

Every parser has a fuzz target (37 of them, `crates/fuzz`): `cargo test` replays the seeds
and every crash reproducer on each PR, libFuzzer with ASan runs nightly with Miri. Saves live in two slots with sequence numbers and checksums (the N64 EEPROM's halves,
`.a`/`.b` files, two `localStorage` keys), so a cut write falls back to the other slot;
`Platform::save_status` says what the read found, and `Game::migrate_save` brings old
versions forward. On the PC and the Web, saves past 64 KB use the versioned `"T3"` slot
header up to the full 1 MiB capacity, and when both slots are unreadable one copy is kept
aside (`<save>.corrupted` / `<key>.corrupted`, reported by `Platform::save_corrupted_backup`)
before the next write replaces them (ADR 0079).

| Save medium (`Caps::save_bytes`) | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| | file, 1 MiB (`T2`/`T3`) | `localStorage`, 1 MiB (`T2`/`T3`) | 16 Kbit EEPROM, 2048 bytes (2032 B usable) | SD card, 64 KB (65 520 B usable) |

Read more: [ARCHITECTURE.md](ARCHITECTURE.md#robustness-fuzzing-and-saves-issue-68-adr-0037),
[ADR 0037](adr/0037-robustness-fuzzing-and-save-recovery.md),
[ADR 0079](adr/0079-save-capacity-and-backup.md); skill
[`robustness`](../.agents/skills/robustness/SKILL.md).

## Fingers, focus and mobile

`InputState::touches()` is every finger on a touch screen, each with an id that never comes
back, a position in game pixels and a phase (began, moved, stationary, ended, cancelled).
A tap shorter than a frame still begins and ends; a lost focus, a turned screen or a
changed window size cancels. The oldest finger is also the pointer, and
`InputState::pointer_source()` says so. What is cancelled never clicks: the frame says
`InputState::pointer_cancelled()`, and the engine's UI drops the press. `TREC` records the
fingers. `Platform::focused()` tells the game it has the keyboard: the PC and the Web release
what is held when they lose it, and every loss is read for a frame at least.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| fingers at once | 5 | 5 | none | 1 (the touch screen) |
| `has_touch_screen` | after the first finger | `maxTouchPoints > 0` | no | yes |
| `is_mobile` | no | phones and tablets | no | no |
| `focused` | the window's | the page's | always | always |

A netplayed game reads no fingers (the wire format has no room for them), and an N64
refuses a recording that has them.
[ADR 0063](adr/0063-multi-touch.md), [COOKBOOK.md](COOKBOOK.md#several-fingers).

## Shipping

Achievements, stats, rich presence and a cloud hint are one `Platform` API on every
target (`assets/achievements.ron`); the consoles keep the state in the game's save. `cargo
xtask package pc` builds what players get per OS (AppImage, zip with the `.exe`'s icon,
`.app`/`.dmg`, SteamPipe and butler layouts, signing); crash reports upload only with
consent; `package 3ds --cia` builds the installable 3DS title.

**Host services** (issue #200) are three small questions a shipped PC or Web game asks the
machine. `Platform::display_density()` is the physical pixels under one logical (CSS) pixel,
and `density::picture_px(logical, density, pixel_scale)` sizes a touch target so a finger is
the same size on every screen. `can_quit()`/`request_quit()` back a "Quit" entry.
`can_open_url()`/`open_url(address)` open a feedback form or a store page. Ask `can_*` to
decide whether to show the entry; the calls themselves are safe everywhere.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| `display_density` | the window's scale factor | `devicePixelRatio`, read every frame | 1 | 1 |
| `request_quit` | ends the run after the frame | no-op (`can_quit` is false: a page can't close its tab) | no-op | no-op |
| `open_url` | the default browser, through the OS launcher with no shell | a new tab, only on a click, key or tap (`NeedsGesture` otherwise) | `Unsupported` | `Unsupported` |
| `set_cursor` (`Caps::cursor_control`) | `Normal`, `Hidden`, `Locked` (`Locked`→`Confined` on X11; clamped virtual pointer from `DeviceEvent::MouseMotion`, real OS pointer restored on unlock; unbounded 360° delta in #285); restored on focus loss and panic | CSS `cursor` + Pointer Lock (clamped virtual pointer, external locks left alone); restored on `blur`/hidden/Escape/panic | no-op (`false`) | no-op (`false`) |

**The last call** (issue #221): `Game::closing(platform)` runs before the game ends, to write
what changed since the last `save_write`.

| | PC | Web | N64, 3DS |
|---|---|---|---|
| `Game::closing` | the close button, `request_quit`; once, at most three seconds | the page hidden or left, best effort; the game may go on and get it again | never |

Never before the game's first update (it reads its save there), online, in a replay or after a
smoke run. The game may go on after it on the Web: change nothing that enters `state_hash`.
[ADR 0072](adr/0072-closing-call.md), with what a host of your own must add.

**The frame time limit** (issue #245): a frame's `dt` is cut to 0.1 s. A game that bounds its
own catch-up sets `RunConfig::max_dt` (PC) or `WebConfig::max_dt` (Web), for example to
`1.0 / 3.0`; `Platform::frame_seconds(dt)` is the uncut time, for menus and timers outside
the simulation (not recorded; `dt` itself on the consoles, online and in a replay). The first frame
after a hidden tab or a minimized window lasts all the time away, so it reaches the game as
one frame of `max_dt`.

Only `http` and `https` addresses with a host, plain ASCII and no credentials pass
(`trino_core::url::check`); anything else is `Invalid`, on every platform that can open one.
Call `open_url` in the update that sees the press: a browser spends one tab per gesture.
[ADR 0060](adr/0060-host-services.md).

<img src="../tests/golden/pc/services_toast_pc.png" width="400" alt="The engine's achievement popup: 'Achievement unlocked — First coin' at the top of the screen." />

*The engine's unlock popup, golden of `xtask/tests/services_goldens.rs` (the N64 and 3DS
versions sit beside it in `tests/golden/pc`).*

Read more: [SHIPPING.md](SHIPPING.md), [ADR 0029](adr/0029-shipping-services-packaging.md),
[ADR 0045](adr/0045-bongo-kart-platform-study.md) (wall clock, rumble, `ActionMap`),
[ADR 0060](adr/0060-host-services.md) (density, quit, open a link); skill
[`shipping`](../.agents/skills/shipping/SKILL.md).

## The Web target

The PC's renderer in a browser tab: `trino-platform-web` draws with `trino-render-wgpu`
on a canvas, WebGPU where the browser has it and WebGL2 elsewhere. Input by
`KeyboardEvent.code`, pointer lock, several fingers and standard-mapping pads; Web Audio with an
autoplay unlock; `localStorage` saves; one asset pack per game with KTX2 textures. `cargo
xtask test web` runs the self-test in Chromium (WebGL2 and WebGPU), Firefox and WebKit.

| | WebGPU | WebGL2 |
|---|---|---|
| MSAA | yes | no (GLSL ES 3.0 can't sample a multisampled depth) |
| Depth reads (SSAO, water foam, shadows) | direct | through a nearest sampler (`depth_as_float`) |
| CPU T&L threads | one | one |

Read more: [PLATFORMS.md](PLATFORMS.md#web-webgpu--webgl2), [ADR 0019](adr/0019-web-target.md);
skill [`build-web`](../.agents/skills/build-web/SKILL.md).

## Console hardware tiers

One ROM or `.3dsx` serves both variants of each console, detected at boot
(`Platform::hw_tier`): the Expansion Pak doubles the N64's RAM (not its speed); the New 3DS
runs at 804 MHz with a second application core (crowds and particles ×2). Content says what
it wants on the bigger tier as data (`n64_expanded` / `n3ds_new` keys in scenes,
prefabs, particle caps, LOD starts, the manifest). The base tables stay the design
ceiling.

Read more: [ADR 0020](adr/0020-console-hardware-tiers.md),
[ARCHITECTURE.md](ARCHITECTURE.md#one-api-four-platforms); skills
[`build-n64`](../.agents/skills/build-n64/SKILL.md),
[`build-3ds`](../.agents/skills/build-3ds/SKILL.md),
[`run-emulator`](../.agents/skills/run-emulator/SKILL.md),
[`hardware`](../.agents/skills/hardware/SKILL.md).
