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
  true on every Web backend and a game has one look to tune. The target is an `Rgba8UnormSrgb`.
- **The post stack's scene** is an `Rgba16Float` of *encoded* values that pass 1, with no sRGB
  twin. Making it linear for good would change what every post frame's encoded draws give, so it
  stays and the run goes through a linear `Rgba16Float`.

`TRINO_LINEAR_BLEND=copy` makes a desktop renderer behave as WebGL2 does.

### 4. A pass per run

A blender's space is the pass's, so consecutive draws in one space are a run, and each change
splits the pass. Draw order is untouched. Draws that don't blend (opaque models) join the run
they are in the middle of without being changed by it: opaque texels are written through the same
curve and come out the same. **Group what blends in one space**: an interface alternating linear
panels with encoded text pays a pass per change, and on the copy route two full-screen copies.
`PcFrameTimes::{linear_blend_passes, linear_blend_copies}` count them.

### 5. Post, dynamic resolution, MSAA, render targets

| | What happens |
|---|---|
| Post off | the picture itself, by its view |
| Post on | 3D and what is under it: the float scene, by the copy, before the tonemap. The 2D after the last 3D draw: the finished picture, by the view. A panel on the HUD is the same with and without post |
| Render scale, dynamic resolution | the scaled 3D target has the same views and holds the sum in its own pixels; the upscale stays on encoded values |
| MSAA | each sample mixes in linear light. The clear and the resolve stay in encoded passes, so opaque edges are the ones they were |
| Render targets | as the screen: a panel in a mirror's picture has the panel's numbers |
| Shadows, occlusion, atmosphere, fog, bloom, grading | their own curves, as before |

### 6. The twins are written by a function, not by hand

Every pipeline that blends has a twin whose fragment decodes its result. `blend::twin` makes the
WGSL from the original's (each fragment entry point becomes a function, called by an entry point
that decodes), so a change to the shading can't reach one and miss the other. Pipelines are built
when a frame first needs them and are not in `Renderer::precompile`'s list, like the linear-light
tier's: draw one frame under it while the game loads.

### 7. Scene files say it, TSCN does not

`environment.linear_blend: Some((scene: true, ui: true, text: true))` (`LinearBlendDef`): a class
left out is off, an unknown name is an error, no version moves. `scene export` writes
`LINEAR_BLEND`. The inspector has three checkboxes in scene settings › Linear Light. TSCN carries
none, as with `linear_light`.

## What it does not do

- Texture filtering, MSAA resolves and the upscale's filter still average encoded values.
- An image whose encoded values are premultiplied isn't recognised; it is the bake's to divide.
- Shadow composites and the 2D blobs keep the encoded blend their strengths were tuned on.
- The consoles: a panel tuned in linear light needs its own alpha there.

## Measured

To be filled in before this leaves draft.
