# ADR 0090: the cost of a frame in linear light

Status: accepted (December 2026). Issue #300. A field in `PostSettings`, one in
`PrecompileRequest`; scenes write it only when it isn't the default.

## Context

On an integrated GPU a frame is mostly memory traffic. A linear scene (ADR 0068) with MSAA, a
shadow map, occlusion, an atmosphere and bloom moves a 64-bit color many times, some of them for
nothing: an effect that only multiplies read the whole scene and wrote it elsewhere, a dynamic mesh
went up three times over, and walls were shaded behind walls.

## Decisions

### 1. 32 bits a pixel, where the game chooses the post stack

`PostSettings::precision` is `ScenePrecision::Bits64` (the default, the same bytes as before) or
`Bits32`: `Rg11b10Ufloat` for the scene, its multisampled color, the second scene color and the
bloom chain. It is a look as much as a cost, so it sits with the look, in the settings a game
already passes and a scene already writes (`post: (precision: Bits32)`), and not in the quality
preset, where a player would change the picture's steps without knowing.

A float of 11 bits has 6 of mantissa, one of 10 (blue) has 5: a step of 1/64 or 1/32 of the value.
GPUs cut a write rather than round it, so the picture is a little darker: 1.2/255 on average, 6 at
worst, with every effect on over a linear scene; 2.0 and 8 where the scene holds encoded values,
whose steps are wider to the eye. **It is meant for a scene in linear light.** Nothing is dithered.
A wide, slow gradient is where to look before choosing it.

### 2. No alpha

What wrote or read the scene's alpha:

| What | With 64 bits | With 32 |
|---|---|---|
| planar shadows, darkening a pixel once | mark the pixel's alpha, then darken what is marked | drawn into a layer, then put over the scene once |
| translucent outlined text under the last 3D draw | the same marks | the same layer |
| the composite, which hands the scene's alpha on | the clear's alpha | 1: a clear with another alpha keeps 64 bits |
| the shadow map, atmosphere and blend copies | pass it through | nothing to pass |

Blob shadows, glass, additive and multiply draws read their own alpha, never the scene's. The layer
(`renderer/once.rs`) is an 8-bit color of the scene's size, made when a frame needs it and let go
30 frames after; `PcFrameTimes::once_layers` counts its uses. Each splits the scene's pass, so a
game with a planar shadow under every batch gains less.

### 3. Where it falls back

To 64 bits, byte for byte: an adapter that can't draw, blend, filter and resolve the format, and a
clear whose alpha isn't 255. WebGPU needs `rg11b10ufloat-renderable`. WebGL2 has the format with
`EXT_color_buffer_float`, but its backend lists no such feature, so there the format's own
capabilities decide (`packed_renders`).

### 4. Passes for one precision

A pipeline is built for a format. The passes of the format not in use are kept aside, so going
back and forth builds nothing twice; `PrecompileRequest::with_precision` says which to build ahead,
one or the other, never both. The hosts' own warm-up at the start builds the 64-bit ones. A game on
32 bits says so in `WebConfig::precompile` on the Web, where it builds one pass a frame, and on the PC
asks for its own while it loads:

- **A request made while another runs waits behind it.** It used to finish the queue on the spot, in
  one frame. What the frames need meanwhile they build or wait for one pass at a time, as before.
- **A request that names a precision takes the other's passes off the queue.** `EVERYTHING` names 64
  bits, `with_precision(Bits32)` 32; a plain `CURRENT` follows the frames and drops nothing. A pass
  a worker already holds is finished and put aside.
- `precompile_status` counts all of it: a request that waits is one job until its turn.

What is put aside is pipelines. The bloom's chain, the occlusion's and the shafts' targets of the
format frames left are let go at the change.

### 5. The occlusion multiplies in place

Over a linear scene it read one color, encoded, multiplied, decoded and wrote the other. The blender
now does it: `add + keep · scene`, both worked out from the occlusion, a straight line in linear light
through the exact encoded product at two values (0.02 and 0.54 where nothing hides the point, 0.08 and 0.74 where all does).
**It is not the old picture: up to 4/255 away**, over every color up to white and every occlusion.
White under a nearly closed occlusion is 3.9 too light, and 3 under a half; a dark color (0.2) under
0.3 is 3.3 too dark, and black there 3.4 too light. Past white it grows: 9/255 at 1.3 times white,
19 at twice, before the tonemap. One factor alone,
as planar shadows have (ADR 0068), was up to 6.5/255 away for the same cost. One pass as before, but no second color for a game
with neither mapped base shadow nor atmosphere, and no read of the scene. The shadow map's and the
atmosphere's sums are not a product, and keep the second color.

### 6. Near to far

The opaque draws of a batch on the GPU path went by state alone. They now go by the order
the game gave (`with_order`, which so far moved only translucent draws), the solid before those with
holes, then by **octave of depth**, and by state inside an octave. Octaves, not meters: a world drawn
at 1/64 has as many. The depth is that of the bounding sphere's center, the nearest copy's for an
instanced call. A sky or a sea at a high order is shaded where nothing covers it.

The picture is the same, but for two surfaces at the very same depth, where the last drawn shows. It
used to be the same one always, by the state; now the farther center wins when the two centers are in
different octaves. **So the winner can change as the camera walks**, when one center crosses 8, 16 or
32 m and the other hasn't: a flicker, where there was none. The sort can't tell such a pair without
comparing planes, triangle by triangle. The game can: `DrawFlags::DECAL` or `with_order(1)` on the one
that should show holds at every distance. The price is draw calls: a mesh drawn in five octaves takes five.

**2027-01-02 (#381).** A mesh whose bounding sphere holds the eye sorts among the nearest (its
center's view depth clamps to the near plane), so a far ring, a sky dome or a terrain in one mesh
is shaded and then painted over. A material now says the order (`order: 1` in `*.material.ron`).
The renderer does not guess it: a rule that drew such meshes last was measured on the old street
and refused. A house holds the eye too and is an occluder (+1.2 to +2.1 ms at two cameras), and
any change of order changes which of two surfaces at one depth shows.

### 7. A dynamic mesh's vertex goes up once

With the mesh's own indices, 16 bits each. Three vertices a triangle remain for flat shading and
decals, which read the triangle's normal; for a mesh of 65,536 vertices, as WebGL2 always takes
index 65,535 for a restart; and where sharing saves nothing. `PcFrameTimes::dynamic_bytes` counts.

### 8. Zones

`ao` and `post` were too wide to tell what an effect cost. The parts of a frame are now `sun map`,
`lamp maps`, `scene`, `shadow apply`, `ao depth` (MSAA only, ADR 0137), `ao raw`, `ao blur`,
`ao apply`, `sun shafts`, `atmosphere`, `bloom`, `speed blur`, `composite`, `upscale`, `2d`.

## Measured

`linear_frame_by_zone` (`crates/platform-pc/tests/linear_frame.rs`, ignored) draws one linear scene
with every effect and a sheet of 39,200 triangles written each frame, the old way and the new turn
about. At 1920 x 1080:

| | Before | 32 bits | Near to far | Shared vertices | All |
|---|---|---|---|---|---|
| float targets, 1x | 38.7 MB | 19.3 MB | 38.7 MB | 38.7 MB | 19.3 MB |
| float targets, 4x MSAA | 105.0 MB | 52.5 MB | 105.0 MB | 105.0 MB | 52.5 MB |
| dynamic mesh, a frame | 6,585 KB | 6,585 KB | 6,585 KB | 1,348 KB | 1,348 KB |
| draw calls | 6 | 6 | 18 | 6 | 18 |
| GPU frame, 1x | 0.725 ms | 0.708 | 0.687 | 0.714 | 0.660 |
| GPU frame, 4x MSAA | 1.295 ms | 1.251 | 1.260 | 1.284 | 1.210 |

Those times are of a discrete GPU (Radeon RX 7800 XT) with bandwidth to spare. On an integrated one
(Radeon Graphics, Renoir, sharing the laptop's memory), alone on the machine, the same run:

| ms, median | Before | 32 bits | Near to far | Shared vertices | All |
|---|---|---|---|---|---|
| GPU frame, 1x | 7.84 | 6.69 | 7.40 | 7.64 | **6.26** (-20%) |
| scene | 2.95 | 2.75 | 2.51 | 2.73 | 2.27 |
| atmosphere, bloom, composite | 2.44 | 1.58 | 2.44 | 2.42 | 1.61 |
| GPU frame, 4x MSAA | 21.59 | 19.93 | 21.03 | 20.44 | **18.16** (-16%) |
| scene | 8.97 | 7.81 | 8.21 | 8.50 | 6.83 |

The old occlusion is no longer in the build, so both tables leave its gain out: every column has the
new one. Under 4x MSAA the occlusion's two reads of the multisampled depth cost 7.9 ms there, five
times what they cost at 1x (1.6 ms); nothing here changes that.

## Not done

- A stencil for what is drawn once, instead of a layer: the depth format has none, and changing it
  touches every pipeline.
- Dithering the 32-bit writes, which would hide the steps and cost every fragment.
- Splitting the scene's zone into opaque and blended: they share a pass.
