# ADR 0122: Parallax occlusion mapping: depth in a surface's height, with a distance where it ends

Status: accepted (January 2027, #366, part of #381).

## Context

ADR 0121 gave a surface a height map; it only tilted the light. A wall of stones stayed a flat
wall: no stone hid its neighbor and none shaded it. This needs no new pass, only a march through
the height in the fragment shader, on the PC and the Web.

## Decisions

### 1. A block on the material, in millimetres of the surface

`parallax: (depth_mm: 40, steps: 24, fade: (12.0, 18.0), shadow: true, write_depth: false)` next
to `maps.height` or over `layers`. The depth is a length on the surface, turned into coordinates
by how many metres one repeat of the picture covers (the frame ADR 0121 already works out), so a
wall keeps its depth when its tiling changes. `depth_mm` is 1..=500, `steps` 4..=64, `fade` two
metres from the eye with the end at least 0.1 m past the start. `scene check` and the editor say
what is wrong by its name. There is no scene or prefab field: the depth belongs to the surface,
and the baked scene's surface block (TSCN v23) already had room for it, so no format changed.

### 2. One measure: metres from the eye

The depth is `depth_m · (1 − t)`, `t = clamp((dist − start) / (end − start), 0, 1)`. The step
count is `clamp(ceil(mix(steps, steps / 4, view.z) · (1 − t)), 4, steps)`: all the steps grazing,
a quarter facing, fewer as the depth shrinks. At `t = 1` there is no march at all (the function
returns), not a march of depth zero. Texels per pixel would have tied the depth to the resolution
and to the render scale, so a wall's depth would change with the quality preset.

Past the end nothing of the parallax is read: no layer heights, no march, and the normal comes
from the height's differences over the block, as on a flat surface. Across the fade the march's
own three reads give way to those differences with `t`, so the normal does not jump. Walking a
60 mm relief of smooth hills from full depth to past the end in 30 steps changed no channel by
more than 2 of 255 from one step to the next (the test holds it to 8). On cliffs and
brick joints an edge moves a whole pixel: up to 86 of 255 at that pixel, and at most 1.3 % of
the channels change by more than 4 in a step.

### 3. Linear search and a secant

The search walks down the depth in equal steps until the height is above the ray, then takes the
secant between the last two samples. The derivatives are taken before the loop, at the pixel's
own coordinates; every height along the ray is then read at the mip level they give (the longer
axis, `textureSampleLevel`), not with the gradients themselves. A height read is so not
anisotropic: at a grazing angle it is blurred along the ray. Measured at 1080p (below), gradient
reads cost 0.4 ms more at High with a normal map and 0.7 to 1.0 ms more on a height alone, which
takes High past the budget; on the bench's grazing walls and floor the two pictures differ by at
most 14 of 255 in a channel, under 8 in luminance everywhere. So the level reads stay. The view
vector's z is floored at 0.1 (the silhouette's clip): the shift never passes ten depths, and
there is no `discard` at a face's edge. Silhouettes stay the polygon's: parallax does not move
them. The shift is split over the surface's two texture directions by their dual basis, so a
sheared picture reads the right place.

On smooth hills at 75 degrees, 48 steps are within 2 % of the pixels of a 1024-sample march; on
cliffs 1.8 to 2.8 % of the pixels differ (a march can step over a thin top).

### 4. Offset limiting is the cheap level

One sample and one shift of `(1 − h) · depth` along the view, not divided by its z (Welsh 2004),
so it never swims past the depth.

### 5. The relief's own shadow

Eight samples from the hit toward the sun, only where the face looks at the sun, at the `High`
level with `shadow: true`: `1 − clamp(max(h_i − ray_i) · 6, 0, 1) · (1 − t)`. It multiplies the
sun's light and highlight, beside the sun's shadow map.

### 6. Depth, and what the maps are asked

A shadow map holds a caster's flat faces, and the point a parallax shows lies behind them: asked
about where it is, a caster would shadow itself (measured by review: a casting wall went from 150
to 53 of 255). So a frame lit in linear light asks each map, the sun's and the lamps', about the
point where that light's ray through the shown point crosses the face:
`world + to_light * deep / max(dot(face, to_light), 0.1)`. It is a function of the world point and
the light, whatever the number of maps. Another object's shadow is still read along the ray
through the shown point, so it lands on the relief.

The base tier composites the sun's shadow from the depth buffer, where nothing says which face a
pixel came from. Without `write_depth` the depth is the face's, and the shadow stays flat on it.
With `write_depth` the casters whose surface writes depth are cast from the bottom of their relief
instead: each vertex facing the sun moves along its light by `depth / max(dot(n, l), 0.25)`, which
leaves the outline the sun sees unchanged. The cost of that: a receiver closer behind such a face
than its relief is deep (the foot of a thin wall) is not shadowed by it. Lit below a dot of 0.25,
the deepest joints can stay in the face's own shadow.

`write_depth: true` writes `1 - (1 - d) / (1 + lift / dist)`: what stands on the ground then sits
in its hollows. It turns off the early depth test for those draws, so it is opt-in, and it builds
pipelines of its own only for surfaces that ask (none otherwise).

The march itself is in the modules of surfaces with a parallax alone (`surface::Relief`: flat,
march, depth), since a shader pays the registers of all it links, taken or not: behind a uniform
branch in every mapped surface's shader it cost 2 ms a frame of an old street with no parallax at
all, on an integrated GPU at 1080p (epic #381). A surface without parallax, or with `depth_mm: 0`,
compiles to what it did before this ADR. In `surface.wgsl` the march is what lies between
`//#march` and `//#end`.

A warm-up can't know of the march's pipelines before a surface with a parallax is seen, nor of
the depth ones before one that writes it, and a scene shows its surfaces as it draws them: the
review measured a first frame of 481 ms after a blocking warm-up of everything. So the first
`Renderer::surface` of each kind has every warm-up asked for build its pipelines too, and until
they are in:

- written depth is never waited for: the draws go without it;
- a march is not waited for either, the draws go flat, except where a warm-up was asked to block
  or there is no flat pipeline built to draw with (a parallax over layers alone, before any map):
  then the frame waits for the march, so that nothing is compiled to be thrown away.

A game that wants both from the first frame asks for the surfaces before it (`Renderer::surface`
at load) and then warms up blocking. A game that never warms up builds the pipelines at the first
draw, as every other pipeline (ADR 0113). A capture of a windowed run (`TRINO_SMOKE_FRAMES`, a
screenshot) under a background warm-up may show a surface flat; the headless host asks for no
warm-up.

### 7. Layers: the two heaviest

A layered pixel marches the heights of the two slots with the most weight there (the base counts
as one), the weights held along the ray; the others keep the pixel's own height. Their heights are
their textures' alpha, as `Height` blending already reads.

### 8. Quality

`surface` Low preset: none (Off draws no maps). Medium preset: offset limiting. High: the march.
Ultra: the march with its own shadow. Consoles draw the surface flat; `scene check` says so on a
project that ships one. The march runs inside the scene pass, so the dynamic resolution's GPU
timer sees it. The default preset is High.

### 9. The views

`steps` is a debug view (ADR 0119): the march's samples per pixel in the core's heat colors,
full at 32, none past the fade. It counts the march alone, not the shadow's samples or the
normal's reads. There is no second switch.

The other views read the point the parallax shows, as the light does: the textures, normals,
occlusion, masks, gloss and metal at the shown coordinate, and `depth` the distance to the shown
point. A surface that writes depth writes it under a view too, so what stands in it is drawn and
counted as in the lit frame.

### 10. Relaxed cone maps: not built

Measured offline before deciding (a CPU program outside the tree: 128 × 128 pictures, 80 mm
on a 2 m tile, 20 000 rays, against a 4096-sample march; a ray is "off" when its hit is more
than a tenth of the depth away):

| Picture, angle | Linear 24 + secant | Linear 48 + secant | Relaxed cone, 15 + 6 |
|---|---|---|---|
| smooth hills, 75° | 0.00 % | 0.00 % | 0.00 % |
| stepped bricks, 45° | 0.10 % | 0.04 % | 0.03 % |
| stepped bricks, 75° | 0.72 % | 0.30 % | 0.07 % |
| ridges 2 texels wide, 45° | 0.84 % | 0.28 % | 2.87 % |
| ridges 2 texels wide, 75° | 4.25 % | 1.92 % | 57.21 % |

The cone map (built as the chapter's preprocessing, which takes the rays that start above each
texel) was better on the stepped bricks at a grazing angle and much worse on the thin ridges it
is meant for; it may be our preprocessing, but it was not shown to help. It also costs a second
channel in the height picture, a second format (BC5), and a bake of 73 to 248 s per 128 × 128
picture (4 threads, on a loaded machine). Decision: not built; the linear search with more steps
at grazing angles is what ships. `docs/BACKLOG.md` keeps it for a picture that shows the need.

### 11. Past the fade: the pipeline without the march

A marched pipeline costs more than a flat one where nothing is marched: on the old street,
fewer steps, a shorter fade and no self-shadow saved 0.1 to 0.3 ms of the parallax's 2 ms at a
house's wall. So a draw call of the GPU path whose every copy is past the fade's end (the nearest
point of its mesh's sphere is farther than the end, with a margin) takes the pipeline of the same
surface without a parallax. Past the end nothing of the march runs, so the bytes are the same;
the tests hold that on a walk from inside the fade to past it, at High and Medium, in both tiers,
at 1x and 4x MSAA, and on a palette.

- One near copy keeps its whole call marched; the order and the merging of calls are as before.
- The marched pipeline is asked for while the surface is still far, so coming near it finds it
  built; the flat one is in the plan of every surface already. No pipeline is added.
- Kept marched: a surface that writes depth (its pipeline writes what the march found), a
  posed, swelling or swaying mesh (it leaves its sphere), a mesh without bounds, and the CPU
  path's triangles, which on the PC are the draws the GPU path turned down.

### 12. The plain march: a module without what the surface doesn't have

Inside the fade, most of the march's price is not the march. On the integrated Radeon the marched
fragment shader needs 84 vector registers and the flat one 64, so the GPU runs 3 waves a SIMD of
it instead of 4 (`RADV_DEBUG=shaderstats`): every pixel of the draw pays, marched or not. What
holds the registers is the code for a layered surface's heights and for the march's own shadow,
both dead at run time on a surface that has neither. Cutting either alone leaves 84; cutting both
gives 64.

So a surface with no layers and no shadow of its own (maps alone, `shadow: false`) marches with a
module that has neither (`Relief::Plain`), and draws the same bytes: the tests hold it against
the whole march's module on both T&L paths, over walls, a floor and a corner, at Medium and High,
in both tiers, at 1x and 4x MSAA. A warm-up plans it only where such a surface was seen, and the
whole march only where another was. A scene with both builds one pipeline more for each march
pipeline it draws; a scene with one kind, as many as before.

On the old street at 1080p High, of the parallax's 2.1 ms at `wall` and 1.5 ms at `threshold`
(GPU scene pass, clock 1750 to 1850 MHz), the plain march takes back 1.4 to 1.5 and 1.0 to
1.2 ms. Tried one at a time and not worth their place: the tilt's three height samples (0.0 and
0.1 ms), a level instead of gradients for the base, normal and ORM samples (0.0), the level of
the heights found once before the loop (none), the refinement (0.1). The loop itself is 0.9 and
0.55 ms: that is the march.

## Measurements

AMD Radeon Graphics (RADV Renoir), release build, 1920 x 1080, 4x MSAA, dynamic resolution
pinned at 1, GPU clock 1.5 to 1.7 GHz. A street where parallax covers 57 % of the frame,
material `steps: 24`, depth 40 mm; 9.6 samples per marched pixel on average. Textures as the PC
bake makes them: BC7 color and ORM, BC5 normal, BC4 height, with their mipmap chains. The number
is the frame's GPU time with parallax minus the same frame without it
(`cost_of_parallax_at_1080p`), the two alternated. The runs of level and gradient reads were
alternated too (level, gradient, gradient, level); rows taken while the clock was still climbing
are left out.

| Preset (level) | Normal map: level reads (shipped) | gradient reads | Height alone: level reads (shipped) | gradient reads |
|---|---|---|---|---|
| Medium (offset limiting) | 0.22 ms | 0.23 to 0.25 ms | 0.51 ms | 0.61 to 0.64 ms |
| High (march) | 1.23 ms | 1.65 to 1.67 ms | 1.49 to 1.54 ms | 2.04 to 2.10 ms |
| Ultra (march and own shadow) | 1.57 ms | 2.33 to 2.34 ms | 1.81 to 1.85 ms | 2.69 to 2.82 ms |
| Ultra, `write_depth` | 1.56 ms | 2.31 to 2.38 ms | 1.82 to 1.86 ms | 2.67 to 2.85 ms |

The issue's budget, 2 ms at the High preset, is met: 1.2 ms with a normal map, 1.5 ms on a height
alone, which reads its height three more times for its normal (a surface with a normal map takes
the normal from the map). A material with fewer `steps`, a nearer `fade` or a smaller share of
the frame costs less; neither was measured.

The issue asks for `TRINO_FRAME` to show a zone. There is none: the march is part of the scene
pass's fragment shaders, which no timestamp can split from the rest of the draw. `gpu_us` and the
dynamic resolution see it, and its cost is the difference above, the same frame with and without
the parallax.

WebGL2, on the old street (WebGL2 at 1080p on the Renoir iGPU, GPU time;
[how](0118-old-street.md#a-features-time-in-a-browser)): the march switched off by its uniform bit,
the marched pipeline kept, against on: between -0.3 and +0.2 ms at the street and wall cameras, at
Medium and at High with the self-shadow, which the run can't tell from noise. What the marched
pipeline costs apart from the march is not in these figures.

## Consequences

- A surface without `parallax` draws the bytes it drew, with a shader that has nothing of the
  march, and no pipeline is added (the march's variants are planned only once a surface has a
  parallax, the depth ones only for surfaces that write depth).
- Silhouettes stay flat; screen-space displacement or tessellation is #368's comparison.
- The march costs per covered pixel and per step: the budget is the step count and the fade.
