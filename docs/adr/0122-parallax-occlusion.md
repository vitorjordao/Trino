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

Nothing changes at the end: the surface's normal keeps coming from three reads of its height, as
it does while marching (those reads are the one cost left past the fade). Walking a 60 mm relief
from full depth to past the end in 30 steps changed no pixel by more than 3 of 255 from one step
to the next (the test holds it to 8).

### 3. Linear search and a secant

The search walks down the depth in equal steps until the height is above the ray, then takes the
secant between the last two samples. The derivatives are taken before the loop, at the pixel's
own coordinates; every height along the ray is then read at the mip level they give (the longer
axis, `textureSampleLevel`), not with the gradients themselves: on the reference GPU that was
0.3 to 0.7 ms cheaper at 1080p. A height read is so not anisotropic. The view vector's z is floored at 0.1 (the silhouette's clip): the shift never
passes ten depths, and there is no `discard` at a face's edge. Silhouettes stay the polygon's:
parallax does not move them.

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

### 7. Layers: the two heaviest

A layered pixel marches the heights of the two slots with the most weight there (the base counts
as one), the weights held along the ray; the others keep the pixel's own height. Their heights are
their textures' alpha, as `Height` blending already reads.

### 8. Quality

`surface` Low preset: none (Off draws no maps). Medium preset: offset limiting. High: the march.
Ultra: the march with its own shadow. Consoles draw the surface flat; `scene check` says so on a
project that ships one. The march runs inside the scene pass, so the dynamic resolution's GPU
timer sees it. The default preset is High.

### 9. The step count

`PcRenderer::set_surface_view(SurfaceView::Steps)` paints each surface pixel by its samples:
red = count / 64, black where none. It is a test hook, how the tests count that nothing marches
past the fade. The switch for people is to be a debug view of #362 (not on this branch): one
`DebugView` entry, the count in its `ViewSurface` and `surf_heat`'s colors, so there is no
second switch.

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

## Measurements

AMD Radeon Graphics (RADV Renoir), release build, 1920 x 1080, 4x MSAA, dynamic resolution
pinned at 1, GPU clock 1.4 to 1.55 GHz. A street where parallax covers 57 % of the frame, material
`steps: 24`, depth 40 mm; 9.6 samples per marched pixel on average. The number is the frame's GPU
time with parallax minus the same frame with the maps alone (`cost_of_parallax_at_1080p`).
Variants were run alternated in both orders; only frames whose maps-only time was under 8.2 ms
count (the others, 9 to 14 ms, ran at a lower clock or beside other load).

| Preset (level) | Gradient reads | Level reads (shipped) |
|---|---|---|
| Medium (offset limiting) | 2.15 to 2.17 ms | 1.47 to 1.48 ms |
| High (march) | 2.95 to 3.13 ms | 2.68 to 2.77 ms |
| Ultra (march and own shadow) | 3.74 to 3.92 ms | 3.25 to 3.47 ms |
| Ultra, `write_depth` | 4.31 to 4.46 ms | 3.67 to 3.94 ms |

The issue's proposed budget, 2 ms at the High preset, is **not met**: 2.7 ms. Offset limiting
alone is 1.5 ms of it: beside the march, a marched surface reads its height three more times for
its normal. A material with fewer `steps`, a nearer `fade` or a smaller share of the frame costs
less; neither was measured. The march is inside the scene pass, so `TRINO_FRAME gpu_us` and the
dynamic resolution see it; it has no zone of its own.

WebGL2: the shaders translate and the browser self-test runs them; their cost in a browser was
not measured.

## Consequences

- A surface without `parallax` draws the bytes it drew: its shader branches on the same uniform
  block, and no pipeline is added (the depth variants are planned only for surfaces that write
  depth).
- Silhouettes stay flat; screen-space displacement or tessellation is #368's comparison.
- The march costs per covered pixel and per step: the budget is the step count and the fade.
