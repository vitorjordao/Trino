# ADR 0068: Blending in linear light — translucent 3D, 2D and text on the PC and the Web

Status: accepted (December 2026). GitHub #238.

The linear-light tier ([ADR 0067](0067-linear-light-tier.md)) lights each fragment in linear light
and writes it encoded, so everything translucent is still mixed on encoded values. That is a
console's sum, and a small alpha pays for it most: a warm panel, (1, 0.824, 0.247) at 9 % over
sRGB (22, 22, 46), shows (43, 39, 48); the light it stands for is (88, 72, 48). No choice of
color or alpha fixes that for more than one background. Art made for a linear renderer, such as a
game imported from URP, has its whole interface tuned to the other sum.

## Decisions

### 1. Three switches, off by default

`Renderer::set_linear_blend(Some(&LinearBlend { scene, ui, text }))`, a default no-op cleared at
`begin_frame`, answered where `Caps::linear_blend` is set (PC native, Web).

| Class | Draws |
|---|---|
| `scene` | translucent and additive models, instances, dynamic meshes, ribbons, billboards, particles, water |
| `ui` | sprites, rectangles, `draw_triangles_2d` |
| `text` | glyphs, their antialiased edges, outlines and fades |

They are apart because they are tuned apart: text made for an encoded blend gets thinner or
bolder in a linear one, while glows only get better. The call applies from there on, so a game can
also change its mind in the middle of a frame, on the screen or in a render target.

It doesn't need `set_linear_light` and `set_linear_light` doesn't need it. Without the call no
pipeline, target or buffer is made, and the frame is the old one byte for byte. The consoles and
the PC's console profiles ignore it: the RDP and the PICA200 blend what is stored.

### 2. What the sums are

`trino_core::lit` holds the reference: `over`, `add`, `over_premultiplied`, `straight`. With `D`
the sRGB decode, `E` the encode and `a` the source's alpha:

| Blend | Sum | The row above |
|---|---|---|
| `Blend::Alpha` | `E(D(src)·a + D(dst)·(1 − a))` | 88, 72, 48 |
| `Blend::Add` | `E(D(dst) + D(src)·a)` | 88, 73, 50 (encoded: 45, 41, 52) |
| premultiplied | `E(src + D(dst)·(1 − a))`, `src` linear and already times `a` | 88, 72, 48 |

By hand, for red: `D(22/255)` = 0.00802 and `a` = 23/255 = 0.0902. Over:
0.0902 + 0.00802 · 0.9098 = 0.0975, and `E(0.0975)` · 255 = 88. Add: 0.0982, 88.

- **Alpha is a share, never encoded.** The target's own alpha is mixed as before.
- **Additive** adds light, so two glows sum as two lamps do. On a screen it stops at white; under
  the post stack's float scene it goes past, and the exposure brings it back.
- **Premultiplied.** The engine's colors and textures are straight, and no draw takes a
  premultiplied source. The definition is there for who brings one: its color must be *linear light
  times alpha*. The same picture comes from a black draw of alpha `a` and then an additive one
  (tested). An image whose **encoded** values were multiplied by alpha, which is what most tools
  save, is not that: divide it back first (`straight`), or it darkens at every edge.
- **What a fragment gives** is the old shader's color, decoded at the end. Textures are filtered as
  stored, as in ADR 0067 §2.

### 3. The sRGB view where there is one, a copy where there isn't

The blender must read and write linear values. Two ways were built and measured:

- **View.** The picture's `Rgba8Unorm` texture is created viewable as `Rgba8UnormSrgb`, and a
  linear run draws through that view. The hardware decodes, mixes and encodes; no memory, no copy.
  Vulkan, Metal, D3D12 and WebGPU.
- **Copy.** A second target of the picture's size: the run's first draw copies the picture in, and
  the pass after the run copies it back.

The view is the default. The copy is what's left where the view can't exist:

- **WebGL2** can't view a texture in another format (`DownlevelFlags::VIEW_FORMATS`). A refusal in
  `Caps` was the alternative; the copy gives the same numbers there, so `Caps::linear_blend` is
  true on every Web backend and a game has one look to tune. The target is an `Rgba8UnormSrgb`,
  one per size a frame uses (a scaled scene, the picture, a camera's texture), given back after 30
  frames without use.
- **2D or text in linear light under the last 3D draw of a post frame whose `scene` is off.** That
  scene holds encoded values in an `Rgba16Float`, which has no sRGB twin. Turn `scene` on too, or
  draw the HUD after the 3D: neither copies.

`TRINO_LINEAR_BLEND=copy` makes a desktop renderer behave as WebGL2 does.

### 4. With the post stack, `scene` makes the whole scene linear

The post stack's scene is a float target, so it can hold linear light itself. The first version kept
encoded values in it and copied each run in and out; on an integrated GPU with 4× MSAA that cost 25
ms a frame with one panel and 55 with eight (below), in the frames that have the most translucent
3D. So where `scene` was asked for on the screen, the float scene holds **linear light from its
clear to the composite**: every draw into it, opaque ones too, goes through a twin that decodes its
result; the blender mixes with no copy and no extra pass; the post stack reads linear light and
encodes once, at the end. It needs no texture view, so WebGL2 does the same where the browser draws
into float targets. Without `EXT_color_buffer_float` the scene is an 8-bit one: it stays encoded and
its linear draws go through the copy, as without the post stack; the numbers are the same, and the
rules below don't apply. A frame that doesn't ask keeps the encoded scene, byte for byte.

- **`ui` and `text` turned off, drawn under the 3D: they enter the scene's space.** The
  alternative, holding them back until after the tonemap, would take them out of the exposure and
  the bloom and draw them over the 3D that covers them. What is drawn after the frame's last 3D
  draw is not in the scene: it goes on the finished 8-bit picture and each class keeps its own
  switch. That is where a HUD belongs already.
- **The last 3D draw is the last one in view.** A culled draw leaves nothing in the frame, so with
  `scene` on and `ui` off a panel drawn before a model is in the scene while the model shows,
  (88, 72, 48), and on the finished picture when it leaves the view, (43, 39, 48). (Exposure and
  bloom reach such a panel by the same rule, with or without this feature.) A steady HUD is drawn
  after all the 3D, or under the three switches together.
- **One space a scene, by request.** Turning `scene` on or off between draws of a post frame doesn't
  split it: asked for anywhere on the screen, it is the whole 3D's. What counts is the call, not
  the draws made under it: particles that leave the view must not change every edge of the picture.
  Asked for inside a render target and turned off before its `end_target`, it is the target's
  alone.
- **Antialiased edges average light, the opaque ones too.** The resolve is the hardware's mean of
  four samples, now of linear values. White over black at one, two and three samples of four is
  137, 188 and 225; it was 64, 128 and 191. The inside of every surface is what it was. That is
  the coverage a display shows, but thin bright lines over dark ground read bolder and dark lines
  over bright ones thinner, and an edge against a light far past white keeps its steps, since the
  mean is taken before the tonemap (it was before, too). A render scale's upscale averages light
  the same way. On a field of dark green leaves over a dark blue (480 × 270) 3.7 % of the pixels
  move, by 20/255 on average and 25 at most, always to the lighter side; none is inside a leaf.
- **The engine's own effects keep their picture.** Fog is in the shading, before the decode. The
  shadow map's composite, the occlusion and the atmosphere were blends on encoded values; a blender
  on linear ones can't do that sum, so their shaders read the scene and write the sum, worked out on
  encoded values and decoded, into a second target of the scene's size (8 bytes a pixel, 16.6 MB at
  1080p, made by the first frame with one of the three and given back after 30 without). Exposure,
  tonemap, bloom and the speed blur always worked on linear light: they skip the decode. Where the
  bloom and the speed blur average neighbors before decoding, they still do, so a bright speck glows
  as much. Opaque colors through all of them are within 1/255 of the encoded scene's, tested one by
  one; the speed blur's streaks across an edge, within 4.
- **Blob and planar shadows are the exception.** They are many small blended draws, and a pass
  each to read the scene would cost more than they do. Their alpha is translated so the darkening
  is exact on a middling floor (178); over floors from 60 to 245 it is within 5/255, the most on
  the darkest.

### 5. A pass per run

A blender's space is the pass's, so consecutive draws in one space are a run, and each change
splits the pass. Draw order is untouched. Draws that don't blend (opaque models) join the run
they are in the middle of without being changed by it: opaque texels are written through the same
curve and come out the same. **Group what blends in one space**: an interface alternating linear
panels with encoded text pays a pass per change, and on the copy route two full-screen copies.
`PcFrameTimes::{linear_blend_passes, linear_blend_copies}` count them. A linear scene (§4) is one
run whatever it holds.

### 6. Post, dynamic resolution, MSAA, render targets

| | What happens |
|---|---|
| Post off | the picture itself, by its view |
| Post on | 3D and what is under it: the float scene, linear for the whole frame (§4), before the tonemap. The 2D after the last 3D draw: the finished picture, by the view. A panel on the HUD is the same with and without post |
| Render scale, dynamic resolution | the scaled 3D target has the same views and holds the sum in its own pixels; the upscale stays on encoded values, except of a linear scene (§4) |
| MSAA | each sample mixes in linear light. Without post the clear and the resolve stay in encoded passes, so opaque edges are the ones they were; a linear scene's average light (§4) |
| Render targets | as the screen: a panel in a mirror's picture has the panel's numbers |
| Shadows, occlusion, atmosphere, fog, bloom, grading | their own curves, as before; over a linear scene, §4 |

### 7. The twins are written by a function, not by hand

Every pipeline that blends has a twin whose fragment decodes its result. `blend::twin` makes the
WGSL from the original's (each fragment entry point becomes a function, called by an entry point
that decodes), so a change to the shading can't reach one and miss the other. The
linear-light tier's are kept twice, with its reflection's code and without
([ADR 0069](0069-linear-environment-reflection.md)), as its own pipelines are. Pipelines are built
when a frame first needs them, or while the game loads: `PrecompileRequest::with_linear_blend` puts them in
the list ([ADR 0031](0031-shader-precompilation-and-thread-budget.md)).

### 8. Scene files say it, TSCN does not

`environment.linear_blend: Some((scene: true, ui: true, text: true))` (`LinearBlendDef`): a class
left out is off, an unknown name is an error, no version moves. `scene export` writes
`LINEAR_BLEND`. The inspector has three checkboxes in scene settings › Linear Light. TSCN carries
none, as with `linear_light`.

## What it does not do

- Texture filtering averages encoded values, and so do MSAA resolves and the upscale's filter
  outside a linear scene.
- An image whose encoded values are premultiplied isn't recognised; it is the bake's to divide.
- Outside a linear scene, shadows keep the encoded blend their strengths were tuned on.
- The consoles: a panel tuned in linear light needs its own alpha there.

## Measured

Per 1080p frame, medians of 15 alternating pairs of 20 frames of `linear_blend_cost_at_1080p`;
each panel is a full-screen translucent rectangle.

### An integrated GPU, and the design it changed

An integrated GPU, of the first version, which copied under the post stack too:

| MSAA | Post | Panels | Encoded frame, ms | View adds, ms | Copy adds, ms | Extra memory, view / copy |
|---|---|---|---|---|---|---|
| off | off | 1 | 0.669 | +0.081 | +1.132 | 0 / 8.3 MB |
| off | off | 8 | 2.503 | +0.412 | +1.478 | 0 / 8.3 MB |
| 4× | off | 1 | 2.241 | −0.011 | +12.775 | 0 / 41.5 MB |
| 4× | off | 8 | 3.536 | +0.091 | +25.122 | 0 / 41.5 MB |
| 4× | on, copied | 1 | 4.719 | +25.507 | +25.284 | 66.4 / 107.8 MB |
| 4× | on, copied | 8 | 7.321 | +55.854 | +54.886 | 66.4 / 107.8 MB |

- **The view is what the feature costs**: at most 0.41 ms, with eight full-screen panels.
- **A multisampled copy can't be paid for**: 13 to 25 ms on 8-bit targets, 25 to 56 on float ones,
  where a discrete GPU showed 0.2 to 0.4. The last two rows are why §4 exists; they no longer
  happen.
- **What is left to the copy with MSAA** (rows 3 and 4, copy column) is a desktop renderer that
  can't view a texture as sRGB and draws without the post stack. No backend the engine runs on is
  one: WebGL2 has no MSAA here and pays rows 1 and 2, 1.1 to 1.5 ms. If one appears, turn MSAA
  off, or draw under `set_post`.
- **Off** costs nothing: the frame on targets that can be viewed as sRGB and on ones that can't is
  within −0.16 to +0.14 ms, both signs.

The linear scene of §4 on the same GPU (one machine, nothing else running):

| MSAA | Post | Panels | Encoded frame, ms | Linear adds, ms | The first version added, ms |
|---|---|---|---|---|---|
| off | off | 1 / 8 | 0.63 / 2.19 | +0.09 / +0.25 | +0.08 / +0.41 |
| 4× | off | 1 / 8 | 2.27 / 3.42 | +0.02 / +0.05 | −0.01 / +0.09 |
| off | on | 1 / 8 | 1.55 / 3.46 | −0.14 / −0.04 | not measured |
| 4× | on | 1 / 8 | 4.58 / 6.90 | −0.03 / −0.02 | +25.5 / +55.9 |
| 4× | on, with a shadow map, occlusion and an atmosphere | 1 / 8 | 6.95 / 8.89 | +1.06 / +1.15 | not measured |

- **The linear scene costs nothing measurable there**, where the first version's copies cost 25 to
  56 ms. With the three effects it is about 1.1 ms: they read one scene and write the other, where
  they used to blend in place.
- **The copy without the post stack under MSAA** is as dear as it was (+12.7 / +25.0 ms), for a
  renderer without sRGB views alone.
- The first linear frame took 32 ms: it builds the pipelines.

### A discrete GPU, with the linear scene

Radeon RX 7800 XT (Vulkan, RADV) on a busy machine, `TRINO_BENCH_SCALE=4`: 7680 × 4320, the GPU's
part divided by 16 and the CPU's whole, as a frame pays it. (An earlier table here divided both.)

| MSAA | Post | Panels | Encoded frame, ms | View adds, ms | Copy adds, ms | Extra memory, view / copy | Copies a frame, view / copy |
|---|---|---|---|---|---|---|---|
| off | off | 1 | 0.557 | −0.019 | +0.034 | 0 / 8.3 MB | 0 / 2 |
| off | off | 8 | 1.073 | +0.059 | +0.035 | 0 / 8.3 MB | 0 / 2 |
| 4× | off | 1 | 0.607 | +0.135 | +0.643 | 0 / 33.2 MB | 0 / 2 |
| 4× | off | 8 | 1.147 | +0.249 | +0.484 | 0 / 33.2 MB | 0 / 2 |
| off | on | 1 | 0.818 | +0.005 | +0.128 | 0 / 0 | 0 / 0 |
| off | on | 8 | 1.384 | +0.021 | −0.145 | 0 / 0 | 0 / 0 |
| 4× | on | 1 | 0.820 | −0.005 | +0.079 | 0 / 0 | 0 / 0 |
| 4× | on | 8 | 1.111 | −0.019 | −0.021 | 0 / 0 | 0 / 0 |
| 4× | on, with a shadow map, occlusion and an atmosphere | 1 | 1.319 | +0.141 | +0.196 | 16.6 / 16.6 MB | 0 / 0 |
| 4× | on, with the same | 8 | 1.804 | +0.134 | +0.030 | 16.6 / 16.6 MB | 0 / 0 |

- **Under the post stack the two columns are one design**, with no copy and no memory: their
  differences, −0.15 to +0.13 ms, are the noise of this table. The CPU's share of any row is under
  0.09 ms.
- **The three effects over a linear scene** cost about 0.14 ms more than their fixed-function
  blends, and the second target.

- **First use:** the first frame that blends in linear light builds its pipelines: 32 to 40 ms on a
  quiet machine, 95 to 330 on a loaded one. Ask for them at the load:
  `PrecompileRequest::with_linear_blend` (ADR 0031).
- **Numbers:** every kind of draw of §1 within 1/255 of the sums of §2 over 34 combinations of
  route, T&L path, MSAA, post, render scale and dynamic resolution, and
  `linear_blend_copies` 0 in every post frame that asks for `scene` alone, or has views.
- **Browsers:** Chromium (WebGL2 and WebGPU), Firefox and WebKit read the numbers back in CI, with
  the post stack and without, on their own route each.
- **Not measured:** a phone.
