# ADR 0048: Atmosphere — height fog lit by the sun, and sun shafts

Status: accepted (December 2026). Bongo Kart's art epic (its #14) asked for a sky that is
more than a clear color (#84) and for air you can see: haze in the distance, mist lying in
the valleys, light shafts past the trees when the sun is low (#91). Implemented in
`trino-core` (`atmosphere`: `Atmosphere`, the presets, the CPU reference, `sun_on_screen`;
`Renderer::set_atmosphere`; `Caps::atmosphere`) and `trino-render-wgpu` (the PC's native
profile and the Web: `renderer/atmosphere.wgsl`, `renderer/atmosphere.rs`).

## Context

Trino's air was `render3d::Fog`: a per-vertex blend toward one color by view depth, the
same on every target (the N64's RDP fog, the 3DS's fog table). It is the console-era
answer and it stays. A modern outdoor frame (Mario Kart 8's courses, GTA's and Crimson
Desert's open worlds, Unreal's *Exponential Height Fog*) has more:

- **Aerial perspective that depends on height:** a valley fills with haze while a peak at
  the same distance stays sharp; looking down from a ridge the fog thins.
- **The sun in the air:** the haze warms toward the sun (the forward scattering of
  particles, Mie's lobe), and the sky around the sun glows.
- **Shafts:** where something stands in front of a low sun, the light comes through its
  gaps in rays (GPU Gems 3 ch. 13, Crytek's screen-space god rays).

What fits Trino:

- **A full-screen pass over the finished 3D**, reading the depth buffer, like the AO
  (ADR 0014): exact per pixel on both T&L paths, nothing to change in the vertex formats,
  the T&L or the pipelines that draw the scene.
- **Opt-in per frame**, like the speed blur (ADR 0033 §7): a defaulted `Renderer` method
  cleared at `begin_frame`, so the game drives it from gameplay (the time of day, the
  course's section) and a game that doesn't call it draws the old frame byte for byte.
- **The consoles ignore it** (`Caps::atmosphere` false on the N64, the 3DS and the PC's
  console profiles). Their air is `Fog`, which every target keeps drawing.

## Decisions

### 1. The API

```rust
r.set_camera(&camera);
r.set_light(&sun);                                  // the sun is toward −sun.dir
r.set_atmosphere(Some(&Atmosphere { shafts: 0.4, ..Atmosphere::DUSK }));
```

`trino_core::atmosphere::Atmosphere` (`Copy`, `PartialEq`, `Default` = `DEFAULT`):

| Field | Meaning | `DEFAULT` |
|---|---|---|
| `color` | the fog looking away from the sun | (182, 200, 224) |
| `sun_color` | the fog looking at the sun; the sky's halo | (255, 228, 182) |
| `sun_power` | the lobe's tightness: exponent of cos(angle to the sun), 1..1024 | 12 |
| `density` | extinction per meter at `base_height`, 0..10 | 0.003 |
| `falloff` | how fast the density falls with height, per meter, 0..10 | 0.04 |
| `base_height` | the world height where the density is `density` | 0 |
| `start` | the distance where the fog starts (the track in front stays clear) | 15 |
| `max_opacity` | the most a pixel fades, 0..1 (far silhouettes stay) | 0.92 |
| `sky_distance` | how far the sky (nothing drawn, or drawn past it) counts as | 1500 |
| `sky_opacity` | the most the sky fades into the fog (lower keeps a painted sky) | 0.92 |
| `shafts` | the sun shafts' strength, 0..1 | 0 |
| `up` | the world's up in the renderer's world space | +Y |
| `origin_height` | the world height of the renderer's origin | 0 |
| `sun` | toward the sun in the renderer's world space; zero: the light's (`−Light::dir`) | 0 |

- **Presets:** `DEFAULT` (a clear day: pale blue haze on the horizon), `DUSK` (a thicker
  warm haze, a tight bright lobe, shafts 0.5), `VALLEY_MIST` (dense at the base, gone
  60 m above it).
- **`up` and `origin_height`: a turned world.** Bongo Kart draws its world turned around
  the camera (the eye at the origin, the camera's up as +Y, `render/view.rs`), so the
  renderer's +Y is not the world's up. A point `p` stands at `origin_height + up · p`;
  such a game passes `DEFAULT.with_frame(real_up_in_that_space, eye_height)` and the fog
  stays level with the world. Not in the first proposal; added for that game.
- **`sun`: a painted sun of its own.** By default the fog warms and the shafts start
  toward `−Light::dir`. A game that paints its sun disc away from its light (Bongo Kart
  keeps the disc at most 26° high so it shows on the race screen, while its light comes
  from higher) would see a halo and shafts beside an empty sky; it passes the disc's
  direction (`.with_sun(dir)`, the renderer's world space) and the air follows what is
  seen. `to_sun(light_dir)` is the one rule both the renderer and the CPU reference use.
- **`clamped()`** puts every field in its range; a NaN takes `DEFAULT`'s value, a zero or
  NaN `up` becomes +Y, a `sun` with a NaN or an infinity becomes zero (the light's), and a unit `up` is kept exactly (renormalizing with the no_std
  `sqrt` moved it by 4e-6 a call). **`is_on()`**: fog (`density > 0` and
  `max_opacity > 0`) or shafts.
- **The CPU reference:** `height_of`, `optical_depth`, `opacity`, `sun_amount`,
  `fog_rgb`, `apply` (a pixel's color through the air), and the free function
  `sun_on_screen` (the sun's pixel and the shafts' fade). The PC renderer's tests hold the
  shader to them.
- **`Renderer::set_atmosphere(&mut self, Option<&Atmosphere>)`**, a default that does
  nothing (no `GAME_API_VERSION` bump). **Cleared at `begin_frame`**: set it every frame.
  It reads the camera and the light the frame *ends* with. `None`, or air that
  `is_on()` refuses, runs nothing: the frame is the one without the call, byte for byte.
- **`Caps::atmosphere`**: PC and Web true; N64, 3DS false (the PC's console profiles copy
  their consoles').
- **`PcFrameTimes::atmospheres` and `sun_shafts`** (0 or 1 a frame) count the passes
  run, and the trace's GPU zones gain `sun shafts` and `atmosphere`.

### 2. The fog: the exponential height fog's closed form

The density at height `h` is `density · e^(−falloff · (h − base_height))`. Along a ray from
the eye, starting at `start` (height `h_s`) and rising `rise` per meter (`rise = up · dir`),
over a length `L = min(distance, sky_distance) − start`, the optical depth integrates in
closed form (as Unreal's height fog does):

```
od = density · e^(−falloff · (h_s − base_height)) · L · f(x),   x = falloff · rise · L
f(x) = (1 − e^(−x)) / x
```

- **Level rays need no division:** for `|x| < 0.05` (`SERIES_BELOW`), `f` is its series to
  x⁵ (`1 − x/2 + x²/6 − …`), continuous at the threshold (tested on both sides). The
  exponents are clamped (to [−80, 40] and 80), `f ≤ 10⁶` and `od ≤ 64`: a ray straight
  down into a dense base never overflows.
- `opacity = min(1 − e^(−od), max_opacity)`, or `sky_opacity` for the sky. Nothing nearer
  than `start` fogs.
- The fog's color: `mix(color, sun_color, pow(max(dot(view, to_sun), 0), sun_power))`.
  The sky is a pixel at `sky_distance` like any other, so it takes the same air: thick
  and warm along the horizon toward the sun (the halo), thin at the zenith. A game that
  paints its sky (a dome with a gradient, a sunset's glow, stars) lowers `sky_opacity`:
  the far hills still sink into the haze, the painting stays (Bongo-Kart's volcano lost its
  sunset at 0.75 and keeps it at 0.3). The cap goes in the uniform's spare `color.w`.
- The composite is premultiplied (`One, OneMinusSrcAlpha`, the frame's alpha kept):
  `scene · (1 − a) + fog · a`. Every input is fixed per pixel: no noise, no history.
- **The pixel's ray comes from the depth:** `1 − NEAR/z` and the T&L's projection run
  backwards (the AO's way), so the distance and the height are exact per pixel, the same
  on the CPU and GPU T&L paths.

### 3. Where in the frame

After the frame's last 3D draw — opaque, translucent, water, the shadow map's composite
and the AO — and before the post stack (or the render scale's upscale) and the 2D drawn
over the 3D:

- **It rides the AO's split.** The 3D's pass ends at its last draw, the AO runs, then the
  atmosphere, then the rest. The depth is kept for it (`MsPass::Resolve { keep_depth }`).
- **With MSAA** it reads the multisampled depth's first sample over the resolved color (as
  the AO does). Edge pixels take the fog of their first sample: the difference to the
  single-sampled frame is the edges' own (tested).
- **With the post stack** it fogs the HDR scene (`Rgba16Float`) before bloom and the
  tonemap: a far bright thing is dimmed before it glows. Neutral post settings draw the
  same air as no post (tested).
- **The render scale** fogs the scene at its own size, before the upscale.
- **Translucent draws** write no depth: they take the fog of what is behind them. The
  HUD is untouched.
- **Not in render targets** (ADR 0046): a target is a plain scene, like the second
  screen. A game that wants the air in a mirror fogs that scene with `Fog`.
- **The AO's mask view** (`AoView::Mask`) turns it off, so the mask stays readable.

### 4. The sun shafts

The light source is the sky near the sun; the blockers are whatever is drawn in front of
it:

1. **Mask** (reduced size, §5): how much of each block is sky (2×2 depth samples), times
   the sun's lobe squared at its center (the core of the glow: twice `sun_power`). The fog
   already draws the halo; a source as wide as it drew it a second time, and a game with a
   wide lobe for a hazy warm side (power 8–12) saw the open sky around the sun turn white.
   To the fourth power, the core crossing the picture's edge between posts made the light
   jump (13% of the peak in a degree).
2. **Coarse blur:** 16 taps from each texel all the way to the sun's place on the screen,
   each 0.9 of the last (decay).
3. **Fine blur:** 8 taps over one coarse step: 128 taps in effect, no banding.
4. **Composite:** the shafts times `sun_color` times `shafts` are added in the same
   composite as the fog (one more sample).

- **Off the picture**, the coarse pass reads the open sky's lobe above the horizon and
  ground below it, not the edge's texel: otherwise a post crossing the picture's edge
  flickered every shaft (measured: a 30% drop in one frame).
- **The fade:** `sun_on_screen` gives 1 while the sun is on the screen, falls by a
  smoothstep to 0 as it moves on half the screen's size past an edge (`SHAFT_FADE`), and
  is 0 behind the camera. Turning the camera a degree a frame, the light never changes
  more than the posts' one-pixel slide and the fade's own step (tested over 100°; the
  fade takes 11 frames). At 0 the shaft passes don't run and the frame is the one
  without shafts.
- The two shaft targets (`R16Float`, or `R8Unorm` where half floats don't render) are
  allocated on the first frame with shafts, grown and never shrunk; dynamic resolution
  draws in their top-left corner.

### 5. Cost

**Half the picture's resolution for the shafts, a quarter above 540 lines.** The shafts
are a blur: a quarter of the texels draws the same light in the same places (tested
against the half-resolution ones, 3% apart) at a quarter of the cost. The choice follows
the 3D's allocation (`scene_extent`), not the size in use, so dynamic resolution never
switches it mid-run.

**The composite skips the pixels it would not change** (`discard` where the fog's
opacity and the shafts are both below 1/1024: the ground nearer than `start`). The pass
is bound by the blend's read and write of the color, not by its math.

Measured on the Radeon iGPU of the owner's laptop (Renoir, RADV), 1920×1080: a floor, a
cliff, a row of posts in front of a low sun and far hills (`atmosphere_cost_at_1080p`,
ignored, built with `--features trino-core/trace`). Each pass's GPU time comes from
timestamps (the trace's zones), the median of 240 frames with the GPU kept busy; the
post stack and the scene of the same frames are given for scale:

| MSAA | Post | Air | composite (fog) ms | shafts ms | post ms | scene ms |
|---|---|---|---|---|---|---|
| 4× | none | fog (`DEFAULT`) | 0.76 | – | – | 2.38 |
| 4× | none | fog + shafts (`DUSK`, 0.6) | 0.82 | 0.60 | – | 2.19 |
| 4× | neutral | fog | 1.01 | – | 0.54 | 3.71 |
| 4× | neutral | fog + shafts | 1.14 | 0.65 | 0.59 | 4.12 |
| off | none | fog | 0.82 | – | – | 0.33 |
| off | none | fog + shafts | 0.89 | 0.48 | – | 0.33 |

Over three runs the composite took 0.75–1.23 ms and the shafts 0.41–0.83 ms (the iGPU's
clock moves with the load; the machine was also running other jobs). Over the HDR scene
the composite costs more: twice the bytes to read and write. A pass that only reads the
depth and blends nothing costs 0.7–0.85 ms here, so the fog's math is about 0.2–0.4 ms of
it. Waiting for the GPU after every frame let it idle and drop its clock, which doubled
every pass: the frame's wall time with and without the air (also in the table the bench
writes) measures that drift as much as the pass. Measured that idle way, the shafts went
from 3–4.5 ms (half resolution, every pixel in the mask) to 1.0–1.9 ms with the quarter
resolution and the 2×2 mask. The numbers scale with the pixels: a render scale of 0.75
pays about half.

**Pipelines are built lazily** on the first frame that needs them (one pass per scene
format × depth kind: 8-bit or HDR, single or multisampled) or by a precompile job
(`JobKind::Atmosphere`, planned like the AO's: every native renderer, MSAA where MSAA is
wanted, HDR where the post stack's twins are). Bind groups hold the frame's depth view,
so they are made per frame (at most three): nothing to invalidate on a resize.

**WebGL2:** the depth is read through the nearest sampler at group 0 binding 3
(`depth_as_float`, as the AO); the module translates to GLSL ES 3.00.

## Consequences

- A game can keep `Fog` for the consoles and lower it where the atmosphere runs (Bongo
  Kart: `Caps::atmosphere`).
- `PcFrameTimes` gains two counters; the trace's GPU zones gain two names.

## Tests

- `crates/core/src/atmosphere.rs` (11): the closed form against a numeric integral; level
  rays continuous through the series' threshold; far fogs more than near and never past
  the cap; nothing before `start`; valleys fill and peaks stay clear; warmer toward the
  sun and the sky's halo; a turned world measures the same heights; NaN and wild fields
  fall back or clamp; on with fog or shafts; the sun's fade without a jump; the sun is the
  light's unless given.
- `crates/core/tests/renderer_defaults.rs`: the default does nothing.
- `crates/render-wgpu/src/renderer/atmosphere.rs`: the uniform matches the shader's
  layout (and never carries a NaN); the shafts go to a quarter above 540 lines.
- `crates/render-wgpu/src/renderer/mod.rs`: `webgl2_shaders_translate_to_glsl_es_300`,
  `depth_reads_go_through_the_nearest_sampler`.
- `crates/platform-pc/tests/atmosphere.rs` (12, GPU-gated like the goldens): no air is the
  old frame byte for byte (with and without MSAA); the fog matches `Atmosphere::apply` on
  both T&L paths (also with a held-back sky and with a sun of its own), which agree with each other; far fogs more than near and the near ground
  stays clear; valleys fill and peaks stay clear; toward the sun warmer, the sky with a
  halo; the HUD stays clear; MSAA, the post stack and the render scale draw the same air;
  the N64 and 3DS profiles are byte for byte unchanged; the shafts show with the sun on
  the screen and fade out without a jump; quarter-resolution shafts draw the
  half-resolution ones; render targets draw without the air; evidence PNGs in
  `target/evidence/atmosphere/` (a clear day, the sun behind, valley mist, dusk with and
  without shafts). The measurement `atmosphere_cost_at_1080p` is ignored.
- `crates/platform-pc/tests/precompile.rs`: frames with the atmosphere (with and without
  MSAA and post) compile nothing after a full precompile.
- The goldens (`golden.rs`, `web_parity`, `n64_parity`, `n3ds_parity`) are unchanged: the
  feature is opt-in.

## Not done

- **The consoles:** a height fog would need a per-vertex height term in the N64's fog and
  the 3DS's fog table; nobody asked. Their air is `Fog`.
- **Volumetric fog** (froxels, ray-marched shadows in the air): the shafts are screen
  space, so a sun off the screen casts none and a blocker off the screen blocks nothing.
- **A sky model** (Rayleigh and Mie, Hillaire 2020): the sky is the game's clear color
  (or its sky dome) plus the air's halo.
- **Folding the composite into the post stack's composite:** with post on it would save
  one full-screen read and write of the HDR scene (about half the fog's cost), but the
  fog would come after bloom.
- **Per-draw fog for translucent and water surfaces:** they take the fog of what is behind
  them.
- **Scene files and the editor** don't author it: a runtime call only.
- **Not run:** the browsers (`cargo xtask test web`), the emulators and a self-test step:
  the Web shares the PC's shaders (checked by the GLSL ES translation), and the consoles
  ignore the call.
