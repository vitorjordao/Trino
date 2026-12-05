# ADR 0047: Surface layers — up to three textures blended over a draw by height

Status: accepted (December 2026). Bongo Kart's art epic (its #14, the materials issue #82) asked
for grounds that read as asphalt with cracks, dirt with stones, grass with clover patches — and
for the repetition of a tiled texture to stop showing over a 300 m straight. Implemented in
`trino-core` (`layers`: `SurfaceLayers`, `SurfaceLayer`, `LayerBlend`, `MAX_LAYERS`, the CPU
reference `layers::shade`; `ModelParams::layers`; `Caps::surface_layers`) and
`trino-render-wgpu` (the PC's native profile and the Web: `layers.wgsl`, `renderer/layers.rs`).

## Context

A draw had one texture and, since ADR 0017's follow-up, one *detail* layer multiplied over it
(N64 TILE1, 3DS TexEnv stage 1). That is the console-era answer and it stays. A modern ground
(Mario Kart 8's road, the terrain splats of every open-world engine since the 2000s, Crimson
Desert's and GTA's ground materials) is several materials blended by a mask, with the blend
following each material's height so that stones poke through sand instead of fading into it,
and something breaking the tile so the eye can't count the repeats.

What fits Trino:

- **No new vertex format, no new pipeline.** Every renderer path (the CPU T&L, the GPU T&L, the
  lit tier, cutout, water, instancing, render targets) already binds group 1 for its texture.
  Growing that group reaches all of them at once.
- **Opt-in per draw**, as `detail`, `gloss` and `water` are: a `ModelParams` field, `None` by
  default, so nothing changes for a game that doesn't ask.
- **The consoles ignore it**, as they ignore `gloss`: `Caps::surface_layers` is false on the
  N64, the 3DS and the PC's console profiles, which draw the base texture alone. Nothing new to
  budget in TMEM or the PICA200's TexEnv.

## Decisions

### 1. The data: a control texture and three slots

```rust
let ground = SurfaceLayers::new(MASK, 12.0)          // the control spans 12 base repeats
    .with(0, SurfaceLayer::new(CRACKS, 3.0, LayerBlend::Height { sharpness: 200 }))
    .with(1, SurfaceLayer::new(DIRT, 0.5, LayerBlend::Overlay).turned(0.2))
    .with(2, SurfaceLayer::new(GRIME, 1.0, LayerBlend::Multiply))
    .untiled()                                        // the base drawn twice, by the mask's A
    .with_relief(30);                                 // 30 mm of height, per-pixel tier
let params = ModelParams { layers: Some(ground), ..ModelParams::DEFAULT };
```

- The **control** (mask) texture's R, G and B weigh slots 0, 1 and 2; its A says where the
  base's second sample shows (the *untile*). It spans several base repeats (its scale is
  quantized to 1/256), so a mask with 1 m texels can steer a material with 2 cm ones.
- A **slot** is a sprite, a UV scale and a turn (quantized: `scale_256`, `turn_256`, so the
  struct stays `Copy`, small and hashable: it is part of the cached bind group's key), and a
  blend mode.
- `SurfaceLayers` is 20-odd bytes and `Copy`; it lives in `ModelParams` like `detail`.

### 2. The blend: height, overlay, multiply

In order, slot 0 then 1 then 2, each over the result so far (`layers::layer_over`):

- **Height** (`Height { sharpness }`): the slot wins where its weight, nudged by the
  difference between its height (its texture's alpha) and the surface's so far, says so:
  `s = 2w − 1; e = h_slot − h_under; f = smoothstep(−k, k, s + e·(1 − |s|))`, `k` from the
  sharpness. At weight 0 or 1 the height doesn't matter (`1 − |s|` is 0); in between, the
  higher material shows first — stones in the sand, the grass in the joints. The surface's
  height becomes the slot's where it wins (the next slot reads it).
- **Overlay** (`× (1 + (2t − 1)·w)`): mid grey changes nothing, lighter lightens, darker
  darkens — dirt, wear, color variation.
- **Multiply** (`× (1 + (t − 1)·w)`): white changes nothing — grime, oil, shade.

The base's height is its luma. Weight and scale NaNs fall back to zero and one (`shade`'s tests).

### 3. Untiling: the same texture, turned and scaled

With `untiled()`, the base is sampled a second time at `rotate(uv · 0.618, 0.37 turn) +
(0.5, 0.25)` and mixed in by `smoothstep(0.35, 0.65, mask.a)`. The golden ratio and a turn that
is no simple fraction mean the two grids never line up; the control's low-frequency alpha
hides the seams. One sample more, no new texture. (Stochastic or hex-tile sampling costs three
samples and a hash per pixel; this is the cheapest that reads as "not a tile" at kart speed.)

### 4. Relief: the blended height tilts the normal

On the per-pixel tier (`LightTier::PerPixel`), `with_relief(mm)` turns the blended height
(0..1 → 0..mm) into a normal tilt with Mikkelsen's surface gradient ("Bump Mapping
Unparametrized Surfaces on the GPU", 2010): screen derivatives of the world position and of
the height, no tangents in the vertex format. The vertex color already carries the flat
normal's diffuse, so the tilt reaches the sun's light as a ratio
`(a + (1 − a)·max(n'·l, 0)) / (a + (1 − a)·max(n·l, 0))`, clamped to 0..2; local lights and
the specular use the tilted normal directly. A draw with relief takes the lit pipeline
(as `gloss` does). Derivatives need uniform control flow, so the relief is computed at the
top of the fragment, before any branch.

### 5. On the GPU: group 1 grows, one uniform per cached bind group

Group 1 had the texture and the detail layer (bindings 0–3). It gains the three slots and the
control (4–7), one filtered sampler for them (8) and a 112-byte uniform (9):
`head (on, control scale, relief span, untile)`, `a[3] (scale, cos, sin, mode)`,
`b[3] (sharpness)`.

- Bind groups were already cached by `TexKey` (texture, filter, detail). The key gains the
  layers, so a frame creates nothing: the uniform is written once, with the bind group.
- A draw without layers binds the white views and a shared zero uniform; `layered()` sees
  `head.x = 0` and returns the base texel. The branch reads a uniform, so it is uniform
  control flow and the samples inside are allowed.
- The layers' sampler is always filtered (they are materials, never pixel art), from the mip
  chain where the target samples chains (ADR 0017's follow-up, Bongo-Kart #178), anisotropic
  where available.
- A slot whose sprite isn't loaded yet is empty; a control not loaded yet draws the base
  alone. Re-uploading or freeing any of the sprites drops the bind groups that hold its view
  (`binds_sprite`).
- **WebGL2**: 6 textures and 3 samplers in group 1, one more uniform block — well inside
  `downlevel_webgl2_defaults` (16 / 16 / 11). The modules still translate to GLSL ES 3.00
  (`webgl2_shaders_translate_to_glsl_es_300`).

### 6. What it costs

Per pixel of a layered draw: five samples more (control, untile, three slots), ~30 ALU ops,
plus the derivatives when relief is on. A draw without layers pays one uniform read and a
branch. The game decides where to spend it (Bongo Kart's quality menu turns the layers off
per tier) — a mask and three slots on the ground, nothing on the props.

## Consequences

- `ModelParams` gains a field: struct literals without `..ModelParams::DEFAULT` need
  `layers: None` (the scene codegen writes it; `showcase_gen*.rs` regenerated).
- `MemoKey` excludes `layers`: the memo serves the N64's RSP, which draws the base alone.
- The CPU reference (`layers::shade`) is the oracle: the PC renderer's two T&L paths draw what
  it predicts, within 2/255.

## Tests

- `crates/core/src/layers.rs`: the blend modes at their identities, the slots in order, the
  untile by the alpha, the quantized scale and turn round trip, NaNs fall back.
- `crates/render-wgpu/src/renderer/layers.rs::the_uniform_matches_the_shader_layout`.
- `crates/platform-pc/tests/surface_layers.rs`: both T&L paths match `layers::shade` for four
  controls; zero weights draw the base and the paths agree with each other; untiling changes
  the picture only where the control says; the N64 and 3DS profiles draw the base alone, byte
  for byte; the relief darkens the floor with the sun on one side and brightens it on the
  other, alike on both paths. Evidence PNGs in `target/evidence/surface-layers/`.
- `webgl2_shaders_translate_to_glsl_es_300`: the modules with `layers.wgsl` appended.

## Not done

- **Scene files** (`.scene.ron`, TSCN): layers are a runtime `ModelParams` field only; the
  editor and the scene format don't author them yet.
- **Consoles**: a two-layer version would fit the 3DS's TexEnv (stage 2) and the N64's
  2-cycle mode as a fixed blend, without height; nobody asked.
- **Triplanar** projection for cliffs (no UVs) and **parallax occlusion**: the relief tilts
  the light but doesn't shift the texture.
