# ADR 0067: A linear-light tier — sun, ambient and shadow per pixel on the PC and the Web

Status: accepted (December 2026). GitHub #185, and the open parts of #187.

The base light is a console's: the sun and the ambient summed per vertex on colors encoded for
the screen, stopped at the surface's own color (`tint_quot` never brightens). A scene lit for a
linear renderer with an HDR sun, such as a game imported from URP, can't be matched by tuning
those numbers: the error depends on the slope, the color and the shadow at once. The PC and the
Web have the pixels and the float target to do the sum properly; the consoles don't.

## Decisions

### 1. A frame asks for it; nothing changes otherwise

`Renderer::set_linear_light(Some(&LinearLight))`, a default no-op cleared at `begin_frame` like
the lamps and the post settings, answered where `Caps::linear_light` is set (PC native, Web).
Without the call no pipeline is built, no buffer is written and every frame is byte for byte the
old one. The consoles and the PC's console profiles ignore it and keep drawing `Light`, so one
scene carries both: `Light` is the base tier, `LinearLight` the upper one.

`Caps::light_tier` keeps its two values: `PerPixel` already means "lamps and highlights per
pixel", and games compare against it. The new tier is a capability beside it, not a third value.

### 2. The reference is in the core

`trino_core::lit::shade_linear` is the definition, tested against sums done by hand
(`crates/core/tests/linear_light.rs`); the shaders are held to it within 2/255 on a reference
scene. It is evaluated per pixel:

```text
out = albedo · diffuse · (ambient(n) + sun · max(n·l, 0) · visible + Σ lamps)
      + highlights + emissive · texture
```

- **Albedo** is `decode(vertex color) · decode(tint) · decode(texture)`: each decoded alone, the
  products in linear light. The texture is filtered as it is stored, encoded, and decoded after:
  a GPU's sRGB texture decodes each texel first, so a magnified edge between two far colors is a
  little darker here. It is the engine's filter everywhere else, and the detail and surface
  layers mix before the decode too.
- **Emissive strength and metal** ([ADR 0065](0065-emissive-strength-and-metal.md)) mean here what
  they mean under the base light: the stored emissive times its strength, *then* decoded
  (`lit::emission`), so a material gives the same light in both tiers, past 1 where it is; a
  metal gives up the diffuse of the sun and the lamps, keeps the ambient's, and its highlights take
  its linear albedo.
- **Emissive**, so decoded, is multiplied by the decoded texture (detail and layers included) and
  added: a lit window keeps its picture, as under `Light`.
- **No π:** a white surface facing a sun of 1 is white. An importer whose source divides by π
  folds it in.
- **`diffuse`** scales the scattered light only (0.96 for a dielectric that mirrors 4 %).
- **Fog** is `Light::fog`, by the same view depth, mixed in linear light per pixel.
- **Highlights and wetness** are the per-pixel tier's own formulas, summed in linear light. They
  are not a physical model.
- **A normal of zero** (a mesh without one) takes the ambient's average over every direction
  (`Ambient::mean`) and nothing else.
- **Numbers that are not finite** are 0 (`LinearLight::finite`, `lamp_intensity`), and a lamp of
  negative intensity is off: a lamp takes no light away.
- `Light::{color, ambient, ambient_color, ground, rim}` are not read.

### 3. Ambient: flat, three colors, or second-order harmonics

`Ambient::Trilight` reads sky, equator and ground by the normal's height (the third color #187
asked for). `Ambient::Sh` is nine coefficients per channel of the light *already convolved with
the cosine lobe*, in a polynomial basis with the constants folded in, so the shader evaluates one
polynomial. The convolution factors are Ramamoorthi and Hanrahan's (2001: π, 2π/3, π/4).
`AmbientSh` builds from samples (`add`, `from_radiance`) or projects three colors
(`from_trilight`). Those two and `Trilight` give three different pictures of the same three
colors, and tools differ in the projection they use: an importer that knows its source's
passes its own coefficients.

### 4. Lamps: the falloff is the frame's choice

`LocalFalloff::Smooth` is today's `(1 − d²/r²)²`. `InverseSquare` is `1/d²` windowed to reach zero
at the radius, `(1 − (d/r)⁴)²`, with the squared cone, both from the public course notes (Karis
2013; Lagarde and de Rousiers 2014). It belongs to `LinearLight` and not to each `LocalLight`: the
per-vertex tiers and the per-pixel one keep one curve, and a scene's lamps share a source.

### 5. The shadow removes the sun, and only it

With the base tier the map's composite darkens the finished frame by a fixed color, whatever lit
the pixel. In a linear frame the map is drawn **before** the scene and each fragment reads it to
scale its own sun term and highlight (`ShadowLookup::visibility`: same fit, offset, bias, filter
and fades as the composite), and the composite does not run. So:

- ambient, lamps, emissive, unlit and translucent draws keep their light;
- `DrawFlags::NO_SHADOW_RECEIVE` (`ModelParams::flags`) takes one draw out of receiving; `ShadowCast::None` out of
  casting. Casters outside the view still count: the map gathers them before culling;
- `LinearLight::shadow_strength` is how much of the sun is lost. `ShadowSettings::color`,
  `soft_growth` and `fade_distance` belong to the composite and are not read.
- **The tier is the frame's.** The map has one reader a frame. A draw lit by `Light` in a frame
  that also draws linear light has no mapped shadow; `PcFrameTimes::linear_mixed` counts such
  draws and a debug build says it once. Call `set_linear_light` before the frame's first draw.
- `ShadowView::Debug` paints its color where the sun doesn't reach, at full strength, on the
  draws that receive; `Off` draws no map.

### 6. Encoded on the way out

The fragment writes its linear result through the extended sRGB curve: the scene target, the
blending and the post stack stay what they are (the post stack already decodes, tonemaps and
encodes). Without post an 8-bit target clamps at white; with post the values past 1 reach the
tonemap **where the scene target is floating point**. On an adapter that can't render to
`Rgba16Float` (some browsers' WebGL2) the post stack keeps an 8-bit scene, so a sun past 1 is cut
at white *before* the tonemap and the bloom: a scene meant for those keeps its lit surfaces
under 1.

### 7. A lighting state is a set; a frame holds 320

A *state* is what a draw is lit by: the camera, `Light`'s direction and fog, the `LinearLight`,
the lamp list and the wetness. Draws with equal ones share a set of 784 bytes. A WebGL2 uniform
binding may have 16 KB, so **20 sets make a block**, and a draw names one with five bits. The
21st state opens another block of the same buffer, which its draws bind at a dynamic offset (a
draw call more, on every backend, WebGL2 included); a frame holds **16 blocks, 320 states**, its
render targets' included.

Past them a draw never takes another's set. It is lit by the base `Light`, with its own lamps, gloss
and wetness and without mapped shadow; `PcFrameTimes::linear_refused` counts those draws, `linear_states` the states, and
the renderer says it once on the error output. A split screen of four views with thirty lamp
lists each fits; a sun of its own for each of a thousand objects doesn't.

The base tier has a smaller table of its own (`renderer/lights.rs`) for the draws it shades per
pixel. It held 8 states, and until #235 a draw past them took the last one's lamps. It now holds
**29**, what 16 KB takes at 560 bytes each, and refuses the rest: such a draw is lit per vertex by
its own `Light` (sun and ambient), without lamps, gloss, wetness or relief, and counts in
`PcFrameTimes::light_refused`. The renderer says this once on the error output too. It doesn't grow
in blocks as the linear one does: one block needs no dynamic offset, so the base tier's bindings,
draw calls and pictures stay what they were, and 29 lamp lists in one frame are already past what a
scene shares its lamps between. A game that needs more has the linear tier.

### 8. Its own shaders and pipelines

`linear.wgsl` and its pipelines are separate from the old ones, built the first time a frame asks.
The light set, the shadow parameters, the map and its sampler share one bind group in the lamps'
slot: WebGL2 has four groups and they are all taken.
They are not in `Renderer::precompile`'s list: the first lit frame compiles them, so a game that
turns the tier on mid-play should draw one such frame while it loads.

### 9. Scene files say it, TSCN does not

`environment.linear_light` (`LinearLightDef`) and the shadow component's `unshadowed` are optional
fields with defaults, so no version moves and an old file writes back the same. `scene export`
writes `LINEAR_LIGHT`. TSCN carries none, as with `ao` and `post`: the consoles that read it have
no such tier.

### 10. `Tonemap::Neutral` is Khronos's

The curve comes from the published Khronos PBR Neutral specification
([KhronosGroup/ToneMapping](https://github.com/KhronosGroup/ToneMapping)), written from its
equations. The specification and its sample code are under the Apache License 2.0, © The Khronos
Group; no code of it was copied. Other engines ship other curves under the name "Neutral"; none was copied, and the
pictures differ.

## What it does not do

- No PBR specular from the sun and the lamps, no cube maps and no reflection probes. A three-color
  surroundings to mirror came later ([ADR 0069](0069-linear-environment-reflection.md)).
- Unlit draws, water, billboards and particles keep the old path and encoded colors.
- Translucent draws are lit in linear light but blended on encoded colors, as before.
- No shadows from lamps, no cascades, no baked light maps.
- Nothing per vertex: the consoles draw `Light`. A bake of the difference into vertex colors is
  not built.
- Eight lamps a frame still (`MAX_LOCAL_LIGHTS`); see below.

## More lamps (design only)

An instance names its lamps by an 8-bit mask and a set index in a flags word with three bits
free. More than eight means another shape: a frame-wide lamp buffer (a uniform array of 64 fits
WebGL2's 16 KB) and, per draw, up to eight indices chosen by reach on the CPU, in one new
`vec2<u32>` instance attribute. That changes the instance layout and the CPU path's batch key for
every draw, not just this tier's, so it is left for its own change. Clustered lists would lift the
per-draw limit but need storage buffers, which WebGL2 lacks.

## Measured

- **Against the core:** a floor, a textured wall with a detail layer and an emissive, boxes, a soft shadow edge, three
  light setups, both T&L paths: at worst 1/255 over 193,935 pixels, 20,564 of them in a penumbra.
  Left out: 737 pixels that are a tie of depth or of a shadow texel, where the last bit decides,
  and 3,622 on the outline between two faces (or a face and the background).
- **GPU against CPU T&L, point-sampled textures:** a pixel whose center is within 1/256 of a pixel
  of the line between two texels may read either. macOS on Apple silicon does at two pixels of
  the painted wall; the test excuses those lines alone and fails on any other difference.
- **Off:** the 70 golden pictures of the PC tests, written by the tree before this change and by
  this one on the same GPU, are the same bytes.
- **Web:** Firefox 162 on WebGL2 passes the whole browser self-test, and the showcase with the
  tier and shadows on differs from the PC renderer's frame by 0.06/255 on average.
- **Cost** (`linear_light_cost_at_1080p`, five alternating pairs, Radeon RX 7800 XT, other work on
  the machine): lost in the noise at 1080p. At 16 times the pixels, +0.8 to +1.1 ms with 400
  boxes on the GPU T&L (2.0–3.3 ms without), about 0.05–0.07 ms per 1080p frame.
- **Not measured:** an integrated GPU and a phone, which #185 asks for.
