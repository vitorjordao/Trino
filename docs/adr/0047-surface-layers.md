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
static GROUND: SurfaceLayers = SurfaceLayers::new(MASK, 12.0)  // the control spans 12 base repeats
    .with(0, SurfaceLayer::new(CRACKS, 3.0, LayerBlend::Height { sharpness: 200 }))
    .with(1, SurfaceLayer::new(DIRT, 0.5, LayerBlend::Overlay).turned(0.2))
    .with(2, SurfaceLayer::new(GRIME, 1.0, LayerBlend::Multiply))
    .untiled()                                        // the base drawn twice, by the mask's A
    .with_relief(30);                                 // 30 mm of height, per-pixel tier
let params = ModelParams { layers: renderer.surface_layers(&GROUND), ..ModelParams::DEFAULT };
```

- The **control** (mask) texture's R, G and B weigh slots 0, 1 and 2; its A says where the
  base's second sample shows (the *untile*). It spans several base repeats (its scale is
  quantized to 1/256), so a mask with 1 m texels can steer a material with 2 cm ones.
- A **slot** is a sprite, a UV scale and a turn (quantized: `scale_256`, `turn_256`, so the
  struct stays `Copy`, small and hashable: it is part of the cached bind group's key), and a
  blend mode.
- `SurfaceLayers` is 48 bytes (44 until §7) and `Copy`, and **a draw names it by an id**:
  `ModelParams::layers` is a `LayersId(u16)` (`LayersId::NONE` = 0), handed out by
  `Renderer::surface_layers(&set)`. The PC renderer interns the set by value (the same set,
  the same id; never freed, so ids stay valid while it lives); the default method, which the
  consoles and the PC's console profiles keep, returns `NONE`. Two bytes that fit
  `ModelParams`'s padding: they added nothing to it (it is 144 bytes today, pinned in
  `crates/core/tests/props.rs`; 136 before ADR 0059's submesh, 140 before ADR 0066's scroll and flags).
- **Why not the set or a pointer.** The consoles pay for whatever `ModelParams` and the core's
  `TexBind` carry, without drawing layers. The set by value (+44 bytes): the base N64 (no
  Expansion Pak) ran out of heap in the self-test (it keeps a `TexBind` per batch triangle),
  and a showcase's `EntityStore<128>`, one `ModelParams` per entity, built on the stack before
  its `Box`, overflowed the 3DS's stack. A pointer (+4 bytes on the N64, in `ModelParams` and
  `TexBind`): still out of heap. A pointer in `ModelParams` alone: 1.5 KB less free heap
  before the palette meshes (53 416 bytes against 54 888), and the base N64's self-test ran
  out again. The base N64's heap has no room for a byte more per draw.
- **The core's `TexBind` doesn't change**: the consoles never read layers, so the id lives in
  the PC renderer's own key (§5). The builders are `const fn`: a game keeps its sets in
  `static`s and asks for their ids every frame (a hash lookup) or once.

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

A texture with a height in its alpha and `mipmaps = true` also needs `mip_alpha = "data"`, or its
low texels fade out of the smaller levels (ADR 0043 §1, #239).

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

- Bind groups were already cached by `TexKey` (texture, filter, detail), until now an alias of
  the core's `TexBind`. It becomes the PC renderer's own struct: the `TexBind` (read through
  `Deref`) and the draw's `LayersId` slot in the renderer's table (`layer_sets`, interned by
  value: two `static`s with the same layers share a bind group). A frame creates nothing: the
  uniform is written once, with the bind group. The console profiles hand out `NONE`, so they
  key their textures as the consoles do.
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

### 7. Weights from the vertices (#188, item 1)

A control texture repeats, and it is one more texture to paint for a ground that needs its sand
exactly where the river bends. Modeling tools paint vertices: `COLOR_0` already reaches every
renderer path. So a set can read it as weights:

```rust
static TRAIL: SurfaceLayers = SurfaceLayers::painted()   // no control: the vertices alone
    .with(0, SurfaceLayer::new(SAND, 1.5, LayerBlend::Height { sharpness: 200 }));
static BANK: SurfaceLayers = SurfaceLayers::new(MASK, 12.0).vertex_weighted()  // mask x vertices
    .with(0, SurfaceLayer::new(SAND, 1.5, LayerBlend::Height { sharpness: 200 }));
```

- **The vertex's R, G and B multiply the control's.** White is the control alone, black the base
  alone. The product lets a coarse mesh say *where* and a tiled mask say *how it breaks up*.
  Replacing the control would have lost the second; adding would have needed a clamp and left no
  way to say "nothing here".
- **Then the color is not a color.** A weighted draw shows as if its vertices were white (tint,
  light, emissive and fog as before) and a palette recolors nothing: a weight that also tinted
  would paint the sand red. The vertex alpha stays the surface's opacity.
- **It is the set's choice** (`SurfaceLayers::vertex_weights`), not the draw's: no byte more in
  `ModelParams` (140, pinned), no vertex format, nothing new in a baked model.
- **`painted()`** has no control (`NO_MASK`): the weights read 1 before the vertices, no texture
  is needed, and `untiled()` does nothing, since the control's alpha is what says where.
- **GPU path:** an instance flag; the vertex stage hands the color on as a varying and shades
  white. **CPU path:** the job is tessellated twice, once for the weights (the unlit color of the
  stream's vertices) and once from the mesh whitened (`Mesh::with_colors`). Culling and splitting
  read positions and alpha, which both passes share, so the streams match. The core's T&L is
  untouched; only a weighted draw on the fallback path pays: 100 lit floors of 128 triangles went
  from 1.39 to 2.25 ms of T&L, and on the GPU path both read 0.00 (`vertex_weights_cost`, medians
  of 75 frames, one shared Linux machine).
- **The CPU path's vertex stays at 96 bytes.** The weights are four bytes more in a vertex
  every triangle of that path uploads, and at 100 bytes a frame with no weights at all paid
  for them: 4% more bytes, and 7.35 to 7.84 ms measured in review (72 000 triangles, release).
  The room came from the texture inputs, a flag and a power of two up to 16,
  which were two floats and are now two `u16` (`TriVertex::tex`, `Uint16x2`). What is left
  for a draw without weights is writing four constant bytes a vertex: 1.4% more instructions
  over that frame than before the weights, its cycles inside the noise (user mode, nine
  alternating runs).
- **The uniform's** `head.x` is 2 for such a set (1 = the control alone, 0 = no layers). A draw
  that doesn't ask multiplies nothing: its pixels don't change.
- **Where layers aren't drawn** (the consoles and their profiles) nothing changes, so the vertex
  colors tint the base there. A model painted with weights needs a variant with its own colors on
  those targets (`platforms`, ADR 0009).

## Consequences

- `ModelParams` gains a field: struct literals without `..ModelParams::DEFAULT` need
  `layers: LayersId::NONE` (the scene codegen writes it; `showcase_gen*.rs` regenerated). Its
  size doesn't change, nor the core's `TexBind` (`the_layers_cost_a_draw_two_bytes`).
- `Renderer` gains `surface_layers` with a default (`NONE`): backends and test renderers
  compile as they were.
- The base N64 still pays the code: the self-test's top free block before the palette meshes
  went 54 888 → 54 568 bytes and failed their 10 KB allocation, so the base memo went
  576 → 568 slots (`MEMO_SLOTS_BASE`, as it did for the audio): 57 320 bytes now.
- `MemoKey` excludes `layers`: the memo serves the N64's RSP, which draws the base alone.
- The CPU reference (`layers::shade`) is the oracle: the PC renderer's two T&L paths draw what
  it predicts, within 2/255.

## Tests

- `crates/core/src/layers.rs`: the blend modes at their identities, the slots in order, the
  untile by the alpha, the quantized scale and turn round trip, NaNs fall back; a draw pays two
  bytes and the console binding nothing (`the_layers_cost_a_draw_two_bytes`).
- The emulators' self-tests (`cargo xtask test n64 --expansion-pak both`, `xtask test 3ds`):
  the base N64's heap and the 3DS's stack, as before the layers.
- `crates/render-wgpu/src/renderer/layers.rs::the_uniform_matches_the_shader_layout`.
- `crates/platform-pc/tests/surface_layers.rs`: both T&L paths match `layers::shade` for four
  controls; zero weights draw the base and the paths agree with each other; untiling changes
  the picture only where the control says; the N64 and 3DS profiles hand out no id and draw
  the base alone, byte for byte; the PC interns by value
  (`the_renderer_interns_layers_by_value`); the relief darkens the floor with the sun on one side and brightens it on the
  other, alike on both paths. Evidence PNGs in `target/evidence/surface-layers/`.
- Vertex weights (§7): `vertex_colors_multiply_the_controls_weights` and
  `a_painted_set_needs_no_control` (core); in `surface_layers.rs`, both paths against
  `layers::shade_weighted` at six points of a floor with a gradient of weights, with and without
  a control (within 2/255); weights don't tint; lit, fogged, relief, translucent, additive,
  lamp-lit and instanced draws agree on both paths; the console profiles tint as before; the
  golden `tests/golden/pc/surface_layers_vertex.png`, held on both paths.
- `webgl2_shaders_translate_to_glsl_es_300`: the modules with `layers.wgsl` appended.

## Not done

- **The rest of #188**: only its first item, the vertex weights, is here.

- **Scene files** (`.scene.ron`, TSCN): layers are a runtime `ModelParams` field only; the
  editor and the scene format don't author them yet.
- **Consoles**: a two-layer version would fit the 3DS's TexEnv (stage 2) and the N64's
  2-cycle mode as a fixed blend, without height; nobody asked.
- **Triplanar** projection for cliffs (no UVs) and **parallax occlusion**: the relief tilts
  the light but doesn't shift the texture.
