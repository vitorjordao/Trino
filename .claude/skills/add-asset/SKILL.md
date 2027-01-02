---
name: add-asset
description: Add an asset to a Trino game — sprite, sound, music, 3D model (glTF or a fake-object placeholder, textured or not), material, bitmap font, data blob or baked scene — master placement, manifest declaration, per-platform formats, baking, validation and live reload.
---

# add-asset

Masters live under `assets/shared/<category>/`; `assets/manifest.toml` declares each one
under a **logical path** whose FNV-1a hash is the handle (`SpriteId::from_path("sprites/x")`).
A file at `assets/<platform>/<same path>` overrides the master for that platform only.

## Sprites, sounds, music

```toml
[sprites.enemy]
file = "sprites/enemy.png"      # PNG RGB/RGBA
formats = { n64 = "CI4", 3ds = "ETC1A4" }  # n64 REQUIRED: CI4, CI8, RGBA5551, I4, I8 (TMEM 4 KB), or auto
                                # 3ds optional (default auto): RGBA8, RGB565, RGBA5551, RGBA4,
                                # LA8, L8, A8, ETC1, ETC1A4 — see "Texture formats"
                                # pc optional (default auto): RGBA8, BC1, BC3, BC7
# kind = "normal"               # normal | orm | height | mask: numbers, not a color ("Data maps")
# quality = "high"              # auto's threshold: low 30, normal 35 (default), high 40 dB
# min_psnr = 38                 # overrides quality; also checks an explicit format

[sounds.jump]
file = "sounds/jump.wav"        # PCM 16-bit or float; stereo is averaged for sounds,
                                # kept for [music.*] on the PC and the Web (ADR 0074)
# loop = true                   # looping SFX (scene `sound` sources / voices); default false
# codec = "pcm"                 # or per platform: { n64 = "vadpcm", 3ds = "dspadpcm", pc = "vorbis" }
                                # auto (default): N64 VADPCM, 3DS DSP-ADPCM, PC/Web Vorbis;
                                # also n64 "opus"; "pcm" everywhere
# quality = 6                   # Vorbis 0..10 (default 6)
# sample_rate = { n64 = 22050 } # resample per platform
# bus = "ui"                    # sfx (default for sounds), music, voice, ambience, ui
# stream = true                 # decode while playing instead of loading whole

[music.theme]
file = "music/theme.wav"        # loops; streams by default (stream = false to load whole)
# mono = true                   # a stereo master baked as mono on the PC and the Web: half the bytes

[music.fanfare]
file = "sounds/win.wav"
loop = false                    # a stinger: Audio::play_stinger, music ducks under it
```

The project mix — each bus's starting volume and duck rules — lives in
`assets/audio.toml` (`version = 1`, `[buses] music = 0.8`, `[[duck]] trigger = "voice"
target = "music" level = 0.4 attack_ms = 150 release_ms = 300`); `cargo xtask audio mix`
validates it. Check a sound with `cargo xtask audio inspect sounds/jump` (codec, bytes,
SNR, RAM per platform), the whole project with `cargo xtask audio report`, and listen to
each platform's decode with `cargo xtask audio preview sounds/jump` (WAVs under
`target/audio-preview/`). Noise-like sounds lose the most (24 dB ADPCM, 15 dB Vorbis
waveform SNR): listen before shipping them.

On the N64 every length becomes whole 16-sample blocks (libdragon's VADPCM loops need
it): a one-shot gains up to 15 samples of silence, a loop drops up to 15 (shorter ones
repeat until they fit). Masters above 44.1 kHz bake at 44.1 kHz. A sound plays on one
channel at a time: re-triggering restarts it. `codec = { n64 = "opus" }` links libopus
(+99 KB of ROM) and costs ~4.6 ms of a 60 Hz frame while it plays; keep it for long music.

**Ogg masters** (ADR 0061): `file = "sounds/x.ogg"` works like a WAV, and with `codec = "auto"` the PC
and the Web ship the file's bytes unchanged (no second lossy pass); `codec = "vorbis"`, `"pcm"` or a
`sample_rate` other than the master's bake from the decoded samples, and so do the consoles.
`audio inspect` says "shipped as it is". **Filters and holds** are runtime calls, not assets:
`set_bus_filter(bus, LowPass | HighPass | BandPass)` and `pause_bus` are the PC's and the Web's (the 3DS
holds a bus; the N64 neither), `set_music_pan` is everywhere; ask `audio_features()` first. A stereo
stinger over music the game ducks itself is `play_music_voice` (a voice: volume, no duck), and
`set_music_width` narrows a stereo track toward its average: PC and Web (ADR 0074 §8).

**Pitched sounds** (`SoundParams::pitch`, ADR 0044): an engine loop, skids or coins that
vary by pitch. The N64 plays a channel at most at the output's 44.1 kHz, so bake them
with `sample_rate = { n64 = 22050 }` to keep the full 2× there (a 44.1 kHz sound can only
go down). Streamed sounds (music) ignore pitch on every target: give a pitched loop
`stream = false`. On the N64 several pooled emitters of one sound restart each other (one
channel per sound): give each kart its own copy (`[sounds.engine_2]` with the same `file`).
Check a backend with `Audio::audio_features()`; hear the features with
`cargo test --release -p trino-platform-pc --test audio_evidence -- --ignored`.

```rust
pub const ENEMY: SpriteId = SpriteId::from_path("sprites/enemy");
pub const JUMP: SoundId = SoundId::from_path("sounds/jump");
pub const THEME: MusicId = MusicId::from_path("music/theme");
```

## 3D models

```toml
[models.robot]
file = "models/robot.glb"   # glTF 2.0 (.glb/.gltf), Y-up, meters
mirror_x = true             # optional (default false): mirror right-handed glTF into Trino's left-handed world
joint_bounds = true         # optional (default false): a box per joint (TMDL JBND), for hit tests on a part
anim_fps = 20               # optional: clip sampling rate (default 15)
platforms = ["pc"]          # optional: bake only for these (pc, n64, 3ds); default all
once = ["wave"]             # optional: clips that play once (default: loop)
ao = { strength = 0.8, ground = true }   # optional: bake ambient occlusion (below)
collision = "visual"        # optional: its triangles as a mesh collider (or "auto-hull",
                            # or a simplified master "models/robot_col.glb"), issue #66
```

- **Collision** (`collision`, ADR 0035) bakes the `collision/<name>` blob (`TCOL`: welded
  triangles and a BVH) on **every** target, whatever `platforms` says, because collision
  is gameplay. Scenes use it as `collider: Some((shape: Mesh("models/<name>")))`.
  - Budget: `Caps::max_collision_tris` (N64 4096, 3DS 16 384). `cargo xtask physics
    check` counts it.
  - `auto-hull` refuses a flat mesh. Use `"visual"` there.

- **Handedness (`mirror_x = true`)**: glTF is right-handed (+Z toward the viewer) while
  Trino's world is left-handed (+X right, +Y up, +Z forward). Default `false` keeps
  existing models byte-identical (drawn mirrored); `mirror_x = true` reflects X
  (`S = diag(-1, 1, 1)`) across positions, normals, triangle winding, inverse-bind
  matrices (`S·M·S`), joint translations and rotations (`(x, -y, -z, w)`), clips, root
  motion, bounds, AO, impostors and collision meshes so the model draws as Blender shows
  it. Each `[models.*]` entry bakes alone: every level of a LOD chain and every console
  variant needs the key too. A `.prim.ron` ignores it (it is built in the engine's
  frame), and a `model pose` export is written already mirrored (declared without it).
  Proof: `cargo test -p trino-asset-pipeline --test mirror_x`.
- **Several materials (`submeshes = true`, issue #177, ADR 0059)**: by default a glTF's
  materials merge into one batch. `submeshes = true` keeps one range per glTF material
  (TMDL `SUBM`, at most 8, ascending by material index, the default material last;
  more is a bake error). `textures = { wall = "sprites/brick", "#1" = "sprites/tile",
  "#default" = "sprites/plain" }` bakes a texture per range: key by material name,
  `#<index>` or `#default`, each a sprite of the manifest (`textures` needs `submeshes`).
  A material left out takes the model's `texture`, else its vertex colors. `maps = { wall = {
  normal = "sprites/wall_n", orm = "sprites/wall_orm" } }` gives the materials data maps by
  the same names (*Data maps* below). One material used
  writes no section. `cargo xtask model inspect` lists the ranges. A scene gives each range a
  material with `materials: [..]` on the entity's `model` (see `scene-authoring`); code draws
  a range with `ModelParams::only_submesh(i)` or all with `draw_model_submeshes`. Each range
  is a batch: on the N64 keep the textures TMEM-sized, and expect the draw count to go up by
  one per range (`scene budget` counts them). Proof: `cargo test -p trino-asset-pipeline
  --test submeshes`.
- **Markers (#180, ADR 0057)**: a named glTF empty (Blender: Add > Empty) with no mesh,
  camera or mesh below it, and not a bone, bakes as a marker (TMDL `MRKR`): its joint
  and its matrix in that joint's space at the rest pose. Names are unique (≤ 63 bytes), at
  most 64 a model; a model without empties bakes byte for byte as before. In code:
  `renderer.marker_world(model, "hand_r", anim, &transform.matrix())`, `joint_world(model, j,
  anim, &matrix)`, `joint_bounds(model, j)`. Animated empties are not tracked (animate a bone);
  a stray light/helper empty in the export becomes a marker, so drop it. `cargo xtask model
  inspect` lists markers and (`--joint-bounds`, or the manifest key) the boxes. Proof:
  `cargo test -p trino-asset-pipeline --test markers`, `-p trino-core --test model_markers`.
- **Colors**: by default the color is baked into the vertices, from COLOR_0, else the
  base-color texture sampled at the vertex UV, else the base-color factor.
- **Textures**: add `texture = "sprites/<tex>"` and the mesh keeps its UVs and draws
  with that sprite (TMDL `TXUV`/`TXID`). One texture per draw, power-of-two, and it
  must fit TMEM on the N64 (`formats = { n64 = "CI8" }` for 32×32 or 64×32 tiles).
  Fake objects get planar UVs (one repeat per meter). A material's `texture` overrides
  it per draw.
- **Skeletons**: animated files bake a rigid skeleton (≤ 32 joints, heaviest weight
  wins). `skinning = "smooth"` keeps a second joint per vertex (TMDL `SKW2`) for meshes
  that crack. That costs ~3% CPU per draw; check with `model inspect --smooth`.
  **Past 32 joints or two weights (PC and Web only, issue #178, ADR 0055):** up to 128
  joints bake as they are, and `skinning = "smooth4"` keeps four weights per vertex (TMDL
  `SKW4`). A console's bake of a model over 32 joints fails naming the model, the limit and
  the variant key: put `platforms = ["pc", "web"]` on the big model and give the console a
  reduced one as a per-platform variant (ADR 0009). `smooth4` on a model of at most 32
  joints bakes the console's two strongest weights, so one entry serves every target.
- **Color slots:** a glTF custom attribute `_SLOT` (one scalar per vertex, 0..4, float
  or integer) bakes to TMDL `SLOT`. Draw with
  `ModelParams { palette: Some([c1, c2, c3, c4]), .. }` and each slotted vertex's color
  is multiplied by its entry, before tint and lighting. Slot 0 keeps its color. One
  character model then gives a whole crowd. Paint slot regions white, and keep slot
  borders on split vertices (Blender: `paint_slots`, FACE domain). Without `_SLOT`,
  the bake output is byte-identical to before. `model inspect` reports the vertices
  per slot. On the N64 a palette draw stays on the RSP (GitHub #122), never memoized.
- **Ambient occlusion (baked):** `ao = true` or `ao = { strength = 0.8, distance = 0.5,
  rays = 64, ground = true }` darkens the vertex colors where the model hides the sky
  from itself (ADR 0014). This is how the N64 and 3DS get AO: free at run time and the
  same on every target.
  - `distance` 0 (the default) = a fifth of the bounding-box diagonal.
  - `ground = true` adds a floor at the model's lowest point, for contact shading
    under props.
  - A convex model without `ground` has nothing to occlude, so it bakes byte-identical.
  - Occlusion comes from the model alone. A crate on a separate floor model needs
    `ground`; contacts between models are the PC's SSAO (`scene-authoring`).
  - Editor: Assets › model › Ambient occlusion (baked), which writes the same line.
  - Check the result in `cargo test -p xtask --test ao_shots -- --ignored`
    (`baked_*.png`), or draw the model unlit.
- Full rules and the Blender workflow: the `blender-asset` skill.
- **Gate:** `cargo xtask model inspect assets/shared/models/robot.glb [--json]` — bakes
  like the engine and reports tris, joints, clips, size and an **N64 cost estimate per
  draw** (calibrated `trino_core::perf::N64_COST`; warns above 25% of a 30 fps frame;
  `--json` has `n64_draw_us` and `n64_frame_percent`). The N64 budget is CPU time, not
  a triangle count: the 1068-tri KayKit door read "27% of budget" under the old
  triangle cap and cost ~64 ms (two frames) on the N64's CPU T&L. It was
  rebuilt in Blender at 75 tris (`blender-asset` › "Pay only for faces a camera can
  see").
  Adding a model to castle64 changes `tests/perf/castle64_work.toml` (bless it,
  `n64-performance`).
- Code: `ModelId::from_path("models/robot")`; animate with
  `ModelParams { anim: Some(AnimRef { clip: ClipId::from_name("walk"), time }), .. }`.

## Texture formats (issue #52, ADR 0017)

- **Leave it to `auto` first** (the PC and 3DS default): every format of the platform
  is measured against the master and the smallest that keeps the threshold wins. Raise
  `quality` (or set `min_psnr`) for art where blocks show (faces, UI text on
  gradients); lower it for distant or busy textures. `cargo xtask texture report`
  shows every texture's pick and the totals; it fails if any texture fails.
- **An explicit format is your call:** only `min_psnr` checks it, and a miss fails the
  bake with the formats that pass and what `auto` would pick.
- **PC BCn:** `BC1` (opaque, 4 bpp), `BC3`/`BC7` (alpha, 8 bpp; BC7 is the better
  one). Sides must be multiples of 4, or it stays RGBA8. `TRINO_BC=0` uploads them
  decoded (a GPU without BC); `TRINO_TEXTURES:` at smoke exit gives the VRAM.
- **N64:** `I4`/`I8` sample as (i, i, i, i); a gray mask is staged by its coverage
  (`texture::n64::stage`), so a white glow stays soft. Opaque gray art wants `CI8`.
  `CI4`/`CI8` are measured only when the master fits the palette losslessly.
- **Web (#47):** `KTX2-ETC1S` (smallest download), `KTX2-UASTC` (a byte a texel, close to
  the master) or `RGBA8`; `auto` takes the smallest download that keeps the threshold.
  The browser transcodes to BC, ETC2 or ASTC. `formats = { web = "KTX2-UASTC" }` for art
  ETC1S blurs. The Web takes `assets/pc/` overrides and PC-only models unless it has its
  own (`assets/web/`, `platforms = ["web"]`).
- **The editor:** Assets › Texture shows the four platforms side by side and writes
  format, `quality` and `min_psnr` back to the manifest.
- Evidence pictures for `auto`/BC/N64 staging: `cargo test -p xtask --test
  texture_shots -- --ignored` (`target/evidence/texture_auto/`).

### On the 3DS

- Pick by content: opaque art `ETC1` (4 bpp, 8× less than RGBA8, 4×4 blocks), cutouts
  and soft alpha `ETC1A4`, flat UI with alpha `RGBA4`, hard cutouts `RGBA5551`, gray
  `L8`/`LA8`, tinted masks (fonts, glows) `A8`. `A8` draws **white** with its alpha on
  every target (the shim fixes the PICA200's black A8), `L8` is the Rec. 709 luminance.
- **See it before the console:** `TRINO_SIM=3ds cargo run -p trino-app-pc` (or the
  editor's Game view in 3DS) draws each sprite's decoded 3DS format — the PC bake writes
  it as `<id>.3ds.sprite` (`preview_3ds`). Fonts get it too.
- **Measure it:** `cargo xtask texture inspect sprites/x [--platform 3ds] [--json]`:
  bytes, PSNR vs the master (alpha-premultiplied; < ~25 dB is visible, > ~35 dB is not),
  TMEM share on the N64, texture-memory share on the 3DS; `psnr_tex3ds` when devkitPro
  is installed (the real encoder, decoded).
- The PC bake validates the 3DS format too: a typo fails `cargo xtask assets pc` with
  the supported list, before any console build.
- Evidence pictures: `cargo test -p xtask --test texture_shots -- --ignored`
  (`target/evidence/texture_formats/`: every format of a photo-like master, and
  Azahar's frame vs the PC's).

## Texel density and the texture budget (issue #363, ADR 0120)

- **Declare the target in the manifest** and the tools judge against it (without
  `[art] texel_density` nothing is said about density):
  ```toml
  [art]
  texel_density = { pc = 512, web = 256, n3ds = 64, n64 = 32 }  # pixels per metre
  tolerance = 0.25                                              # the default
  max_texture = { pc = 1024, web = 1024 }
  texture_budget_mb = { pc = 512, web = 192 }                   # MiB, mips included
  ```
  A model with a reason to differ (held in the hand, a far backdrop) sets its own:
  `[models.sword] texel_density = { pc = 1024 }`; what it leaves out is the project's.
- **The number:** px/m = texture pixels along a metre of surface. A 1 m face with one
  repeat of a 512² texture is 512; the same face at scale 2 in a scene is 256; two
  repeats on it is 1024.
- **Read it:** `cargo xtask model inspect models/x` (per submesh and platform: median,
  5th to 95th percentile, U/V stretch), `scene check` (warnings) and `scene budget`
  (a line per model's submesh and texture off target, worst first by area on screen,
  with what size or tiling would fix it and how many surfaces it stands for; `scene
  budget --json` lists every surface), `texture report` (mip chains, `max_texture`, textures no scene camera
  can use, and boot, each group and each scene against the budget; it fails over
  budget), and the editor's Inspector on a selected model.
- **Palette models** (ADR 0123) are measured a surface at a time on the PC and the
  Web: tune a surface with its `uv_scale` (no new memory); all of a palette's
  textures have one size. `texture report` and the budget have a line per palette
  (`surfaces/<name>`: arrays and dirt). An instance's `paint:` is not measured.
- **Tile instead of enlarging.** A tileable surface under its target usually repeats
  too little: raise its UVs' repeats before painting a bigger image. A texture over its
  target at the same tiling can halve until it lands. The help only offers tiling where
  the UVs already repeat (an unwrap or an atlas can't) and never a size past
  `max_texture`.
- **What a texture costs, with its mip chain** (MiB):

  | Size | BC1 | BC7 / BC3 | RGBA8 |
  |---|---|---|---|
  | 256² | 0.04 | 0.08 | 0.33 |
  | 512² | 0.17 | 0.33 | 1.33 |
  | 1024² | 0.67 | 1.33 | 5.33 |
  | 2048² | 2.67 | 5.33 | 21.33 |
  | 4096² | 10.67 | 21.33 | 85.33 |

- `mipmaps = true` counts in the report and on the GPU (PC and Web only).

## Fake objects (placeholder models)

Need a crate/pillar/enemy *now*, art later? Create a `.prim.ron` and declare it as a model:

```ron
// assets/shared/models/proxies/crate.prim.ron
(
    shape: Box(size: (1.0, 1.0, 1.0)),   // Box Sphere Cylinder Cone Capsule Plane Ramp Torus
    color: (176, 124, 78, 255),
    top_color: Some((214, 168, 112, 255)),  // optional vertical gradient
    pivot: Bottom,                          // Center | Bottom
    segments: 12,                           // round shapes
    smooth: true,                           // false = faceted normals
)
```
```toml
[models.crate]
file = "models/proxies/crate.prim.ron"
```

It bakes to the same TMDL as a glTF on every target. Later point `file` at the real `.glb`:
the handle — and every scene entity, material and code reference — stays the same. The
editor does both (*Create › Fake object*, Shift+A; model Inspector › *Replace with real
art*) and writes these same files.

## Fonts, blobs, baked scenes

```toml
[fonts.hud]
file = "fonts/hud.png"        # PNG glyph grid in codepoint order…
cell = [6, 10]                # …of these cells, from `first` (default 32 = space)
# proportional = true         # trim glyphs to their opaque columns (+ `spacing`)
# or: file = "fonts/x.ttf" + size = 12 (+ chars, antialias) — rasterized at bake time

[blobs.dialogue]
file = "data/dialogue.txt"    # any bytes: Platform::blob(BlobId::from_path("blobs/dialogue"))

[scenes.level1]
file = "scenes/level1.scene.ron"   # path from the PROJECT ROOT; bakes to a TSCN blob
```

- **Fonts**: code uses `renderer.draw_text(FontId::from_path("fonts/hud"), pos, "TEXT",
  &TextParams::DEFAULT)` and formats numbers with `TextBuf<N>` (no alloc). The atlas
  is a sprite (CI4 on N64). Missing characters draw as `?`. Titles with tilted or
  outlined letters: `draw_text_fx` with a `TextFx` and a `GlyphPose` per glyph (PC and
  Web; the consoles draw the plain text, `Caps::text_effects`).
- **Blobs**: they are `'static`, read once at load.
- **Baked scenes**: load with `BakedScene::parse(platform.blob(BlobId::from_path("scenes/level1"))?)`
  (see `scene-authoring`).

## Levels of detail (lighter meshes, made by the bake)

```toml
[models.hut]
file = "models/hut.glb"
lods = { levels = 3, error = [0.004, 0.012, 0.04], lock = "borders" }   # metres (ADR 0132)
```

- Bakes `models/hut.lod1`, `.lod2`, `.lod3` beside it, in its groups, on every platform it bakes
  for. Each differs from the model by at most its `error`, shading included. `error` left out is
  4 mm and three times more per level; up to 6 levels.
- `cargo xtask model inspect models/hut` lists them: triangles, bytes, measured error, where each
  platform starts to draw it, and a warning for a level that is never drawn because it is no lighter
  than the one before. Consoles' images leave such a level out. `assets check` names models whose
  levels no scene asks for.
- `lock`: `borders` keeps open edges and the points around markers, so parts of a kit at different
  levels show no gap, and the outline around a `snap.*` marker in the plane it faces out of; `all` also every hard edge and seam; `sockets` only the markers; `none`.
- In a scene: `lod: Auto` (`scene-authoring`). In the editor: the model's Inspector › Levels of
  detail; an entity's LOD section shows the made levels beside those written by hand.
- Name no model `<x>.lod1` yourself: the manifest refuses it when `<x>` has `lods`.

## Impostors (a model as a far-away billboard)

A model pre-rendered from N yaws into one atlas, drawn as **one billboard, 2 triangles**
(a LOD level). The engine renders it itself (its own T&L + a CPU rasterizer: no Blender,
no GPU, deterministic bytes), and the editor and the CLI run the same bake:

```
cargo xtask impostor new tree --model models/tree --views 8 --pitch 20 --tile 64
cargo xtask impostor bake tree | --all        # after editing the settings or the model
cargo xtask impostor check                    # fails on a missing or stale impostor
cargo xtask impostor list --json
```

Editor: Assets › the model › Inspector › **Impostor** (Create and bake; then tune views,
pitch, tiles and Bake). Both write:

| File | What |
|---|---|
| `assets/impostors/<name>.impostor.ron` | the settings (`ImpostorDef`): model, views, pitch, tile, n64_tile, light, clip/time |
| `assets/shared/impostors/<name>.png` + `.timp` | PC/3DS atlas (RGBA) and its `TIMP` table |
| `assets/n64/impostors/<name>.png` + `.timp` | N64 atlas: an **indexed CI4 PNG** (index 0 clear) whose tiles shrink to fit TMEM, and its table |
| manifest `[sprites.impostor-<name>]` (`n64 = "CI4"`) + `[blobs.impostor-<name>]` | added once |

- Use it from a scene LOD level: `(distance: 30.0, impostor: Some("impostors/<name>"))`
  (`scene-authoring`), or in code: `Impostor::parse(platform.blob(BlobId::from_path(
  "blobs/impostor-<name>"))?)?.draw(r, &matrix, eye, tint)`.
- The view shown is the rendered yaw nearest to the camera's direction in model space
  (`Impostor::view_for`, deterministic). The quad covers the bounding sphere; the light is
  baked in (billboards are unlit) and turns with the object.
- Each `.timp` records a hash of the model and its textures: `impostor check` (and the
  editor's "stale" badge) catch an edit of either that wasn't re-baked.
- A model is drawn under the textures baked into it (its manifest `texture`, its submeshes'
  `textures`), holes cut out. A texture that only a material names is not there.
- **N64 cost:** textured triangles are CPU-submitted (~44 µs a billboard,
  `N64_COST.us_per_billboard`). Most static meshes run on the RSP for less, so an impostor
  can make the N64 *slower* — give the N64 its own distance or `Never` in the LOD level.

## Plants (foliage)

A plant is an ordinary model: origin at the root, a few dozen triangles, vertex colors or a
texture with `alpha_cutoff`. A rules file, `assets/foliage/<name>.foliage.ron`, names the species
and a scene's `foliage` scatters them (`scene-authoring`, "Foliage rules"; ADR 0130). The
engine's four plants (`tools/blender/foliage_models.py`) are PC and Web only
(`platforms = ["pc"]`, group `foliage`). A console grows plants only from models baked for it,
and only untextured ones: its merged patches hold vertex colors.

## Particle effects

`assets/shared/particles/<name>.particles.ron` + `[particles.<name>] file =
"particles/<name>.particles.ron"` (an override in `assets/n64/particles/` wins on the N64,
like any master):

```ron
(
    version: 1,
    sprite: "sprites/spark",         // a flipbook left to right when `frames` > 0
    rate: 30.0, life: (0.6, 1.2), speed: (1.5, 3.0),
    direction: (0.0, 1.0, 0.0), spread: 35.0,   // cone half-angle, DEGREES
    gravity: (0.0, -6.0, 0.0), size: (0.3, 0.1),
    color: ((255, 230, 120, 255), (255, 80, 20, 0)),
    frames: 2, frame_size: (8.0, 8.0),
    max: 24,                                     // the most alive at once
    platforms: (n64: Some((max: Some(8))), n3ds: Some((disabled: true))),
)
```

- It bakes per platform to a `TPFX` blob with that platform's cap (0 = off there). Code:
  `let fx = Effect::parse(platform.blob(BlobId::from_path("particles/<name>"))?)?;
  let mut s: ParticleSystem<32> = ParticleSystem::from_effect(&fx, seed);` — the cap
  holds against bursts and emission (`ParticleSystem::limit`).
- Cost: 2 triangles per particle and ~44 µs each on the N64 (`N64_COST.us_per_billboard`):
  cap the N64.
- `cargo xtask particles new <name> --sprite sprites/x`, `particles check`,
  `particles inspect <name> [--seconds S] [--seed N] [--json]` (live and peak particles,
  peak tris, N64 time and a position hash per platform — the same seed, the same hash).
- Editor: Assets › **Particles** (+ creates one) › Inspector: every field, the cap per
  platform, a live preview with Burst on the PC/N64/3DS caps. Edits write the file once
  the user settles; a file an agent writes reloads in the inspector.

## Materials

`assets/materials/<name>.material.ron` (logical `materials/<name>`), no manifest entry:

```ron
(
    version: 1,
    tint: (255, 255, 255, 255),   // × vertex colors (alpha too)
    shading: Flat,                // Gouraud | Flat | Unlit
    emissive: (0, 0, 0),          // added after lighting
    double_sided: false,
    texture: Some("sprites/brick"),  // optional: per-draw texture for meshes with UVs
    emissive_strength: 4.0,       // optional, 0..15.9: × emissive, past white (PC and Web)
    metal: 200,                   // optional, 0..255: colored highlights, less diffuse (PC and Web)
    gloss: 120,                   // optional: the highlights themselves
    uv_scroll: (0.0, 0.5),        // optional: repeats per second (±32) on set_water's clock
    decal: true,                  // optional: lies in another surface's plane, covers it
    wrap: Clamp,                  // optional: Repeat (default) | Clamp at the edges
)
```

An emissive only blooms when it passes the bloom's threshold in linear light: white is 1.0, so
a threshold of 1.0 needs `emissive_strength` above 1 (2 of white is about 5 in linear light).
A metal without `gloss` is only darker.

`uv_scroll`, `decal` and `wrap` work on every target (ADR 0066), not on water:

- **The scroll stands still without a clock.** The game calls `set_water(time, &[])` every frame
  even with no water in it. It moves the whole draw: a submesh's material cannot scroll alone.
- **A decal is two triangles in the surface's own plane**, not lifted. It hides whatever is
  thinner than its shift in front of it (5 cm at 1 m and 80 cm at 10 m on the N64, 2 cm on the
  PC), and it leaves the RSP and the PICA200 for the CPU T&L: about 0.47 ms each on the N64, so
  keep to 8 in view at 60 fps, 16 at 30; marks that share a texture go in one mesh (ADR 0066 §3).
- **Clamp** a picture that fills its quad; UVs past 0..1 then smear its edge texel. Not with
  `uv_scroll` (`scene check` says so).

**A decal sheet** (issue #373, ADR 0129) is marks as alpha, in one sprite, laid out in
strips so that a projector's `rect` picks one and they all share a draw
(`tools/decal_sheet.py` draws `sprites/decals`). Keep clear rows between strips (2 of 16),
so a filter or a mip reads no neighbor. Paint white and color it with the material's `tint`.
A textured 3D draw on the N64 is alpha tested, not blended, and an `I4`/`I8` mask's color
is its coverage, so its faint texels draw black there. Give a sheet `formats = { n64 = "CI4" }`
(one-bit alpha, hard edges).

**A stylized liquid** (ADR 0073; slime, lava, cartoon water, a fall): `liquid: Some((mask:
"sprites/cells", deep: (0, 40, 0), mid: (20, 100, 20), light: (120, 200, 60)))`; every field is
optional and a misspelt one is an error. The mask tiles and holds data: R thin veins, G a soft
relief around 0.5, B long streaks along u. `repeat` is per unit of UV (or of world, with `plane:
Ground`), so UVs in meters make it repeats per meter. `painted: true` reads the vertex color as
foam, turbulence, speed (128 = 1) and cut: the consoles, which draw the mean color, then need a mesh
with its own colors. For the end of a fall, bring the vertex alpha down to 0 over the last part and
set `tear: (0.7, 0.3)`: the streaks fray it, pixel by pixel. Past a sum of 1 it also makes holes where
the alpha is 255, and `scene check` says so. Paint one speed over a whole piece: where it changes, the
picture shears more every second from the zero of the clock; a change along the current goes in the UVs
instead (ADR 0073 §3). `waves: ((direction: 0.0, crests: 0.1, turns: 0.4, height:
0.05), (direction: 0.2, crests: 0.17, turns: 0.5, height: 0.02))` is the swell: direction in turns
from +x toward +z, crests per unit, turns per second (water's own are 1.25 · √crests, fewer make it
thick). It moves vertices, so give a pool a few per crest, and holds still where the paint is foam
(red 255), so paint the edges that touch a wall; shadows are cast by the piece at rest, whole. The game calls `set_water(time, &[])` every
frame, or the liquid stands still.

**Stylized toon shading (`ramp` and `outline`, issue #400, ADR 0115)**: PC and Web only
(`Caps::toon`). Both keys are bare in `material.ron` (no `Some(...)`) and accept `"#rrggbb"`
hex strings or `(r, g, b)` triples:

```ron
(
    version: 1,
    ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03, bias: Vertex),
    outline: (color: "#2a1c20", px: 1.5, width: Vertex),
)
```

- `ramp`: sums the sun (after its shadow) and reaching local lamps before cutting with a
  smoothstep of half-width `soft` around `at`. `bias: Vertex` shifts the threshold per vertex from
  glTF custom attribute `_RAMP` (`0.5` / byte `128` = neutral, `0.0` = always shaded under chin or
  neck).
- `outline`: draws a second back-face inverted hull pushed in clip space by `px` pixels at 1080p
  (clamped between `min_px` = 0.75 and `max_px` = 4.0, depth-tested, unlit with fog, casts no
  shadow). `width: Vertex` multiplies width by glTF `_LINE` (`0` = exact zero at eyes/mouth).
- In `assets/manifest.toml` under `[models.*]`: set `outline_normals = true` to store angle-weighted
  welded smooth normals in PC/Web TMDL `TOON` (so edited face shading normals don't split the
  outline). For console targets (N64 and 3DS), set `outline_hull = { width_cm = 0.8, color =
  [42, 28, 32] }` to bake a static reversed-winding hull as ordinary triangles (keeping rigid
  joints, counted by `model inspect`; PC/Web ignore it).

**Water** (ADR 0015): add `water: Some((flow_speed: (0.0, -0.3), detail_flow: (0.04, -0.55),
wave_amplitude: 0.04, wave_frequency: 0.55, ripple_responsiveness: 1.0))` (every field
optional). The `detail` texture is the second flowing layer, blended 50/50 with the
base. On the N64 both layers share TMEM: use I8 + I4 (or 16-bit) images, never a
palette (`assets/materials/water.material.ron`, `sprites/tex_water`, `tex_ripples`).
The mesh's vertex alpha sets the translucency (deep middle opaque, banks clear). The
showcase's river meshes come from `xtask/src/river_assets.rs` (`cargo xtask
gen-assets`), driven by the same `showcase::river` table as the game's floor.

**Additive** (ADR 0043 §2): `blend: Add` (`ModelParams::blend = Blend::Add` in code) adds
the surface's light to the frame (`dst + src·a`): sparks, flames, glows. Black adds
nothing, so an additive effect needs no alpha. It never writes depth. The PC and the Web
draw it on the GPU T&L; the consoles always take the CPU T&L (no RSP, no PICA200): keep
such meshes small there. On the N64 the RDP
doesn't saturate, so a sum past white wraps toward black: keep additive colors at half
intensity or less where they cross bright surfaces, and check in ares. Billboards and
`Emitter` particles don't take it yet.

**Maps and layers** (ADR 0121, ADR 0047; PC and Web, the consoles draw `texture` alone):

```ron
    texture: Some("sprites/plaster"),
    gloss: 128, metal: 0,          // what a console and the quality level Off draw with
    maps: (normal: "sprites/plaster_n", normal_scale: 1.0,
           orm: "sprites/plaster_orm", gloss: 1.0, metal: 1.0),
           // or, without a normal map: height: "sprites/plaster_h", relief_mm: 12
    layers: (mask: "sprites/road_ctl", mask_repeats: 16.0, untile: true, relief_mm: 20,
             slots: [(texture: "sprites/cracks", scale: 0.5),
                     (texture: "sprites/sand", blend: Height(sharpness: 0.8))]),
```

- With an `orm` map the roughness and the metal are the map's, times `maps.gloss` and
  `maps.metal`; occlusion darkens the ambient and the reflection, never the sun.
- Highlights need `gloss` and a light; metal needs something to mirror (`linear_light` with
  `reflection`), or it is dark.
- `scene check` refuses a picture that isn't in the manifest or whose `kind` is another, and says
  what to write. Maps do nothing under `Unlit`, `water`, `liquid` or `ramp`: it says that too.
- Each submesh may have a material with its own maps (`materials:` in the scene).

**Parallax** (ADR 0122; PC and Web at `surface` Low and up, consoles flat) reads the textures
where the view ray meets the height, so stones hide and shade each other:

```ron
    maps: (height: "sprites/cobbles_h", normal: "sprites/cobbles_n", orm: "sprites/cobbles_orm"),
    parallax: (depth_mm: 40, steps: 24, fade: (12.0, 18.0), shadow: true),
```

- **Where:** walls, floors, paving, rubble, roof tiles. Columns, thin trims, steps and
  anything whose outline the eye follows are geometry: parallax never moves a silhouette.
- **`depth_mm` is on the surface** (a brick joint 5 to 10 mm, cobbles 20 to 40, rubble 60 to
  100). Past a tenth of the picture's repeat, or at a low angle, depth starts to swim: lower it.
- **The height map matters most.** No cliffs (blur the edges of each stone over a few texels),
  joints wide enough to be seen (a one-texel joint is skipped between two samples), white on
  the stones and the whole 0..255 used. Bake the color without painted shadows.
- **`fade`** is where the depth starts to shrink and where it is gone, in metres from the eye:
  pick where a stone is a few pixels. Nothing marches past it.
- **`steps`** is the most a pixel takes (grazing); facing, a quarter. Raise it only if a
  grazing look shows terraces.
- **`write_depth: true`** for ground that things stand in (they sit in its hollows); it turns
  the early depth test off, so not for walls.
- Layered surfaces march the two layers with the most weight at each pixel, by the alpha of
  their textures.

Scenes/prefabs reference materials by logical path; games use the equivalent
`ModelParams` (or export the scene to code — `scene-authoring` skill).

## Surface palettes (issue #367, ADR 0123)

One material for many surfaces: a palette holds up to 16 of them and the vertex names one.
The PC and the Web blend the surfaces per pixel by their heights; the consoles draw each
surface's mean color.

- `assets/surfaces/<name>.palette.ron`, declared `[palettes.<name>]
  file = "surfaces/<name>.palette.ron"`, logical `surfaces/<name>`:

      (version: 1, span_m: 2.0, entries: [
          (index: 0, name: "plaster", color: "sprites/plaster", tint: "walls",
           normal: "sprites/plaster_n", orm: "sprites/plaster_orm", height: "sprites/plaster_h"),
          (index: 1, name: "brick", color: "sprites/brick", maps: "sprites/brick_nrh",
           untile: true),
      ], tints: [(name: "walls", color: "#e8d9b0")], dirt: "sprites/dirt")

- The editor edits the file too: Assets › Materials, the palette (editor skill › Surface
  palettes).
- The model says `palette = "surfaces/<name>"`, its material `palette: (set:
  "surfaces/<name>")`, and an entity may tint a group: `palette_tint: [(tint: "walls",
  color: "#c0a080")]`. `cargo xtask palette check` and `scene check` name what is wrong.
- A palette draw has no detail layer, alpha cutoff or emissive, and no second UV set.
- `index` (0..15, unique, gaps allowed) is what a vertex holds: never renumber one that a
  model names. Reordering and renaming entries change nothing.
- `untile: true` hides a surface's repeat; `project: true` reads it on the nearest axis
  plane of the world (`span_m` a repeat) instead of the model's UVs (also `dirt_project`).
- A palette model needs `TEXCOORD_0`, takes no `_SLOT` colors and no outline, and may name
  one base texture for the consoles: keep it near white, since it multiplies the mean.
- Every texture has the first color's size (a power of two); the dirt may have its own.
  Declare the palette's sprites with `palette_only = true`, or they are also baked as
  sprites (and staged on consoles).
- A model names it: `[models.house] palette = "surfaces/town"`. Per vertex, from the scalar
  attributes `_ENTRY` (0..15), `_DIRT`, `_OCCL`, `_WET`, a four-component `_SURF`, or
  `COLOR_1` with `surf = "color1"` (red occlusion, green index × 16, blue dirt). A value
  off a whole index fails the bake.
- Consoles: the vertex color takes the entry's mean, dirt and occlusion, and the color
  slot its tint group, so `ModelParams::palette` recolors it. Pass the palette's tint
  colors there: they are not baked in.
- `cargo xtask model inspect models/house` lists the entries used, dirt and occlusion.

## Asset groups and memory (issue #56, ADR 0022)

```toml
[groups.level1]                  # declared once; compression optional
compression = { n64 = 2 }        # N64 mkasset level 0..3 (default 1), "lz4"/"none" elsewhere
[groups.boot]                    # optional: compress boot on the consoles
compression = { n64 = 1, 3ds = "lz4" }

[models.boar]
file = "models/boar.glb"
groups = ["level1"]              # default ["boot"]: loaded at boot, always resident
```

- `cargo xtask assets group models/boar level1` writes that line (declaring the group);
  `boot` alone removes it. The game loads a group with `platform.load_group(GroupId::
  from_name("level1"))` and draws a loading bar until it is `Ready`.
- `cargo xtask assets report [--platform n64] [--json]` shows each console tier's RAM:
  boot, every group, every scene's groups against what is left after `[memory]`
  `reserve` (the engine) and `game` (your state). `cargo xtask assets check` fails a
  scene that draws an asset none of its groups loads or that would not fit.
- Live reload re-uploads changed boot assets; a grouped asset's new bytes show the next
  time its group loads.

## Mipmaps (Bongo-Kart #178, ADR 0043 §1)

- `mipmaps = true` on a `[sprites.*]` entry: a chain on the PC and the Web for textures
  that tile far surfaces (water, roads, floors). Both sides must be powers of two (the
  bake says which size it got); +33 % of its memory; the consoles ignore it.
- Only bilinear 3D draws sample the chain (`TexFilter::Bilinear` or the platform's
  default); 2D draws and `Point` draws keep level 0. `TRINO_MIPS=0` turns chains off for an
  A/B screenshot.
- The anisotropic presets (Medium and up) keep a sharper level along the view: a texture
  with detail at the texel scale (a one-texel checker) keeps some moiré there. Soften the
  master's finest detail if a surface still shimmers.
- `mip_alpha = "data"` when the alpha is a height, a gloss or a mask of an opaque surface
  (every `SurfaceLayers` texture with a height): the default weighs colors by alpha, and the
  low texels (a wall's mortar) fade out with distance. Not chosen for you: the bake can't
  see which draws read the alpha (#239).

## Data maps: normal, orm, height, mask (issue #365, ADR 0121)

A picture that holds numbers and not a color says so, or it bakes wrong: its levels, its
compression and the way a browser reads it are those of a color.

```toml
[sprites.plaster]                # the color: no light painted in it
file = "sprites/plaster.png"
mipmaps = true
# The N64 and the 3DS draw no map. This bakes their shade into the consoles' color only:
# bake_light = { normal = "sprites/plaster_n", orm = "sprites/plaster_orm", dir = [0.5, 1.0, 0.8], ambient = 0.5 }

[sprites.plaster_n]
file = "sprites/plaster_n.png"
kind = "normal"
# flip_green = true              # a DirectX map (green down); `texture inspect` says when it looks so
# max_angle = 0.5                # degrees; replaces the quality's limit (low 2, normal 1, high 0.5; twice on the Web)

[sprites.plaster_orm]
file = "sprites/plaster_orm.png"
kind = "orm"
```

| `kind` | Channels | PC | Web |
|---|---|---|---|
| `normal` | R to the right, G **up** the picture (OpenGL, glTF, Blender, Unity); B is worked out | BC5 | KTX2 UASTC |
| `orm` | R occlusion, G roughness, B metal (glTF's order) | BC7 or BC1 | UASTC |
| `height` | R, white the highest | BC4 | UASTC |
| `mask` | every channel it uses (a layers' control: a gray one weighs three slots); R alone when green and blue are 0 | BC4, BC7 | UASTC |

- **Sides are powers of two and the levels are always there**: a normal map far away at one
  level is noise. `mipmaps = false` on one fails the bake.
- **Size:** a 1024 x 1024 set (color BC7, normal BC5, orm BC7, height BC4) is 4.7 MiB with its
  levels, a 512 one 1.2 MiB. Tile a 512 before making a 1024. `cargo xtask texture report`
  counts them, levels included, for the PC and the Web; the consoles bake none.
- **Make them:** `cargo xtask texture normal-from-height h.png --span-mm 12 --tile-m 2 --out
  n.png` (a 16-bit height is best: 8 bits make steps) and `texture pack-orm --occlusion ao.png
  --roughness r.png --metal 0 --out orm.png` (`--smoothness` for Unity's).
- **Check them:** `cargo xtask texture inspect sprites/plaster_n` prints each format's angle
  error and warns of a flipped green, of a map that isn't of unit length, of one declared with the
  wrong `kind`. The editor's Assets › Texture shows a map as it is, lit, or a channel at a time.
- **Draw them:** `maps:` in a material (below), or `r.surface(&Surface::of(SurfaceMaps::new(n,
  orm)))` into `ModelParams::layers`. The mesh needs texture coordinates: its `[models.*]` entry
  names a `texture` (or `textures`).
- **The base color carries no painted light** once there is a normal map: a shadow painted in a
  crack stays when the sun moves. For the consoles the shade comes from `bake_light`, never
  from paint in the shared master.

## Accessibility data (issue #60, ADR 0027)

- Captions on a sound or a music track: `caption = "cap.x"` (a key in every
  `assets/i18n/<lang>.ron`), `important = true` (shown in the "important" mode, and an
  important sound must have a caption), `caption_priority = 0..=255`, `direction = true`
  (an arrow from its pan), `caption_seconds = 1.5` (default 3).
- `cvd_icon = "sprites/x"` on a sprite: the icon a color-vision mode shows with it (must
  be a sprite of the manifest; the load refuses an unknown one).
- Semantic colors live in `assets/palettes.ron`, the high-contrast theme in
  `ui/themes/high_contrast.ron`; all of it bakes into the `access/data` blob with the UI
  blobs. Check with `cargo xtask access check` (the `accessibility` skill).

## Grading LUTs and console grading (issue #64, ADR 0033)

- `cargo xtask lut neutral --size 32` writes `assets/shared/luts/neutral.png` (a strip:
  `n` slices of blue side by side, red along x, green down y). Grade it in any image tool
  (or export a `.cube`) and declare `[luts.dusk] file = "luts/dusk.png"`.
- PC/Web: baked to a `TLUT` blob; a game passes `PostSettings { grading:
  Some(LutId::of("luts/dusk")), .. }` to `Renderer::set_post`.
- Consoles: `grading = "luts/dusk"` on the `[models.*]` (and `[sprites.*]`) the scene
  draws, `bake_grading = true` on its `[scenes.*]`. `cargo xtask post check` warns when a
  graded scene draws an ungraded model; `cargo xtask scene shot <scene> --platform n64`
  shows the result. Unlit colors match the PC exactly; lit ones are graded before the
  light (close, not equal).
- `lut inspect <file|luts/x>` says how far a LUT moves colors (`identity` for a neutral).
- Two LUTs mixed (Bongo-Kart #181): `PostSettings { grading: Some(a), grading_to: Some(b),
  grading_mix: t, .. }` grades through both and mixes by `t` on the PC and the Web
  (`trino_core::post::grade_mix` is the reference). Declare both as `[luts.*]`; the
  consoles keep their baked `grading`.

## Tuning tables (issue #184, ADR 0087)

The balance of a game goes in `assets/shared/tuning/<name>.tuning.ron` (its `types`, its `tables`, a
`version`), never in new `const`s:

```toml
[tuning.enemies]
file = "tuning/enemies.tuning.ron"
rust = "game/src/enemies_tuning.rs"   # generated; include! it and commit it
live = true                           # the PC follows the file (Live<T> in the game's state)
```

1. Edit the RON, raise `version` when the balance is a new one.
2. `cargo xtask tuning check` (each problem as `file:line:column`), then `tuning export`.
3. `cargo xtask tuning diff origin/main` → paste the table in the pull request.

A compiler error that names a `.tuning.ron` line means the export is missing, not that the Rust is
wrong. Never edit the generated file. A field renamed under a running game is refused
(`TRINO_TUNING:`) until the game is built again.

## Trim sheets (issue #369, ADR 0125)

A sheet of horizontal strips many models share. The strips are text, not pixels:
`assets/trims/<layout>.trim.ron` (the shipped one is `doorway.trim.ron`).

```ron
(
    size: (512, 512),            // the PC sheet
    density: 256,                // pixels per metre
    maps: [normal],              // maps beyond color: normal, orm, height
    strips: [
        (name: "cornice", y: 0, h: 128, pad: 8),
        (name: "bevel", y: 448, h: 32, pad: 4, use: Bevel),
    ],
    sheets: [(color: "sprites/trim_stone", normal: "sprites/trim_doorway_n")],
)
```

- **Strip heights that make a layout reusable:** each about half the one before
  (128, 128, 128, 64, 32, 32 of 512), a last row for odd parts. A model then picks
  the strip its part's height fits, and any sheet of the layout dresses it.
- **Padding** is inside the strip: faces use `y + pad .. y + h - pad`, and the
  padding repeats the strip's own border. Pad 8 bleeds from mip 5, pad 4 from mip 4.
- **Every sheet paints the same thing in the same strip**, or a swap looks wrong.
  Sheets with the same reliefs may share a normal map, never a color.
- A layout's maps are sprites with their `kind` (`normal`, `orm`, `height`). A
  material draws them by naming them in `maps` next to `texture` (PC and Web); the
  Inspector's sheet swap takes those maps to the other sheet.
- **Sheets tile sideways**, each strip on its own.
- Sprites: `mipmaps = true` for the PC and the Web; the consoles' smaller sheets
  in `assets/n64/` and `assets/3ds/` (same proportions; N64 64×64 `CI4`, which is
  three to six strips).
- `cargo xtask trim template <layout> --out guide.png`, paint over it, then
  `cargo xtask trim check [--platform n64|3ds|web] [--json]`: strips, sizes, maps,
  tiling, the distance each strip bleeds at (seen head-on: at a grazing angle
  with little anisotropic filtering it shows closer), what survives on a
  console, and the UVs of every manifest model on a sheet, by the manifest's
  texture or by a material of a prefab or a scene (not one the game's code
  sets). A layout that cannot be read is an error, here and in `model inspect`.
- The N64's and 3DS's sheets keep each strip on 4x4 blocks too (a half-size
  sheet needs `y` and `h` in multiples of 8); the check warns. The printed
  bleed distance is the mip filter's: block compression reaches further unless
  strips are aligned to `4 << level`.
- `cargo xtask model inspect models/<name>` checks the UVs of every submesh that
  samples a sheet: across strips, in padding, stretch, density.
- A sheet swap is a material swap (a material per sheet; on a prefab, the
  `material` override). The Inspector's "Trim sheet" offers the layout's sheets.

## Origin of anything not made here

Write it in the same edit that declares the asset, while you still know it:

```toml
[models.lantern.origin]
kind = "downloaded"        # original | generated | downloaded
author = "Kay Lousberg"
source = "https://www.kaylousberg.com"
license = "CC0-1.0"        # SPDX; must be in [assets] licenses
# generated: tool, date, plan, prompt, inputs = ["ref.png, drawn by Ana"]
```

- Any kind takes it (sprites, sounds, music, fonts, models...). It bakes nothing.
- Read the license in the download itself, not in a search result. Not stated: don't add it.
- For a generated one, `license` is what the tool's terms gave that plan on that day.
- `cargo xtask assets check` fails on a missing `license` or `source` and on a license off the
  list, and warns about a file that names an author without an `origin`. No warning doesn't prove
  that an asset is ours: a PNG without tags says nothing.
- `cargo xtask assets credits` prints the credits; `package pc` ships them.
- This repository takes original or CC0 art only. A generated mesh enters only if the owner says so.

## Verify

1. `cargo xtask assets pc` (bakes what changed; `--full` bakes everything) (and `cargo xtask build n64|3ds` when toolchains exist) — format
   or resolution problems are bake **errors**, never silent fallbacks.
2. `cargo xtask scene check` if scenes/prefabs reference the asset.
3. `cargo xtask assets check` when it is in a group (or a scene's `requires` changed).
4. `cargo xtask test`.

## Rules

- A missing source anywhere is a bake error, never a fallback.
- Renaming a logical path changes the handle — breaking for scenes/code. Renames are refactors.
- With the editor open or `cargo xtask watch pc` running, saving a master rebakes and
  re-uploads it live under the same handle.

## A game with its own asset set (Solid Eleven, 2026-10-16)

- **Its own `assets/`:** `examples/solid-eleven/assets/` has its own `manifest.toml`.
  `TRINO_GAME=solid-eleven` runs it on `trino-runner-pc` and bakes it to
  `target/solid-eleven/assets/pc` (`RunConfig::target`), and the football template
  copies it instead of the engine's. Sounds and sprites are generated
  by `tools/solid_eleven/make_{sounds,sprites}.py`.
- **TTF fonts on the N64:** the bake writes transparent texels black and the N64 stages
  I4/I8 atlases with intensity = coverage. Before that, a TTF atlas drew solid blocks
  on the console only.
- **Keep strings to what the font bakes:** list the characters the code writes in the
  font's `chars` (accents included) and test it, as `ui::FONT_CHARS` and
  `solid_eleven_layers::the_fonts_bake_the_characters_the_code_writes` do.

## Formats and fonts added for external projects (2026-10-14)
- **N64 sprite and font formats** include `I4` and `I8`: intensity, with alpha equal
  to intensity. They suit white masks tinted at draw time (fonts, UI) and upload no
  palette per blit. The font bake writes transparent texels **black** for this reason,
  and the N64 build stages any gray mask by its coverage (`texture::n64::stage`).
- **PNG grid fonts:**
  - `chars = "..."` lists each cell's character in order, so accents, `¿`, `€` and
    friends work;
  - with `proportional = false`, `advance = N` sets a pitch wider than the cell (for
    example 5-wide cells at 6 px);
  - a font atlas that fits TMEM (I4: ≤ 4096 bytes) takes the N64 resident text path,
    which is several times faster per glyph.
- **Per-platform model overrides** (`assets/n64/models/...`, `assets/3ds/models/...`)
  are the way to ship console low-poly variants.

