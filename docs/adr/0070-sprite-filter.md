# ADR 0070: a texture filter per sprite

Status: accepted (December 2026). Issue #249. No format change: one field with a default in
`SpriteParams` and one in `Caps`. (0068 belongs to the linear blending of #238.)

## Context

A 3D draw chooses its filter (`ModelParams::filter`, ADR 0011). A sprite on the PC and the Web
always read the nearest texel. Pixel art wants that. A smooth interface drawn turned, or at a size
other than its own, does not: its edges move a whole texel at a time, and the step grows with the
scale. Baking the shapes larger moves the size where it shows and costs atlas space.

## Decisions

### 1. `SpriteParams::filter`, and `Default` is the old draw

The type is the 3D draws' `TexFilter`. On a sprite, `Default` and `Point` both read the nearest
texel, as before. `Renderer::set_texture_filter` and the quality preset's filter keep meaning 3D
draws only: a game that set them would otherwise see its interface change.

### 2. `Bilinear` never reads past its region

The shader holds the coordinate half a texel inside the region, where the four texels a bilinear
read weighs are all the region's (or the texture's, without one). Without that, the outer half texel
of an atlas region mixes with its neighbor. What follows from it:

| Case | What is drawn |
|---|---|
| flipped | the same bounds: the shader orders the two corners first |
| a region one texel wide (or narrower) | that texel's color, everywhere |
| a region at a fraction of a texel | half a texel inside those edges: a texel cut by the edge still counts |
| a texture with mipmaps | its full size, level 0, as every 2D draw. A smaller level mixes neighbors of the atlas, and no clamp undoes that |
| reduced below half its size | skips texels, as nearest does: bake a smaller sprite |

The filter weighs the encoded values, color and alpha apart, as the 3D path's sampler does. That is
the same before `set_linear_blend` (#238), which is about what happens after the read.

### 3. The quad's own edge stays a hard cut

The filter blends texels; the quad is still cut at whole pixels. An opaque region drawn to its
border and turned keeps a stepped outline. A shape that should turn smoothly has one transparent
texel around it **inside** the region, holding the shape's color under the zero alpha (black there
draws a dark rim, since color is weighed apart from alpha).

Fading the quad's border in the shader would cover the first case without the margin. It was left
out: two tiles, or two pieces of a nine-slice, that share an edge would each fade there and show a
seam.

### 4. One pipeline, a second bind group, a new key in the run

- The instance had four spare bytes; they say "bilinear". The 56-byte stride stays, and so do the
  pipelines, their HDR and multisampled twins and the shaders' entry points.
- A sprite's bind group with the linear sampler is made by its first bilinear draw and goes with
  the texture when it is replaced or freed.
- A sampler is part of a bind group, so the run's key includes the filter. Draws keep their order;
  each change of filter between two draws of one texture is one more draw call, and a screen that
  groups them pays one.

### 5. The consoles keep their picture

`Caps::sprite_filter` is true on the PC's native profile and the Web, false on the N64, the 3DS
and the PC's console profiles, which ignore the field. The 3DS's GPU already reads sprites between
texels, without holding them to the region. The N64's sprite blit cuts its own pieces of the
texture through TMEM and has a fast path the RDP's 3-point filter would leave; wiring it up is code
on a machine whose image is at its limit (issue #210), for a filter an interface at the N64's
resolution has little use for.

## Consequences

- A `SpriteParams` or `Caps` literal that names every field gains one; `..SpriteParams::DEFAULT`
  needs nothing.
- Text (`draw_text`), UI screens and a scene's sprites have no filter of their own and draw as
  before. Text at any size is the distance field of issue #195.

## Testing

- `crates/platform-pc/tests/sprite_filter.rs`, with the golden `tests/golden/pc/sprite_filter.png`.
- The self-test's `draw 2d` step, on the PC and in every browser (WebGL2 and WebGPU, on a read
  back): a region between green neighbors shows no green, and a card turned by 0.07 rad moves its
  edge by the slope a row with `Bilinear`, in one whole pixel with `Default`. The browsers' frame is
  also a golden (`tests/golden/web/draw_2d.png`), which `web_parity` holds to the PC's.
