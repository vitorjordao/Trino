# ADR 0089: A reflected sky by table, a cone's curve, and shadows on translucent draws

Status: accepted (December 2026). GitHub #299. Extends the linear-light tier
([ADR 0067](0067-linear-light-tier.md)) and its reflection ([ADR 0069](0069-linear-environment-reflection.md),
[ADR 0083](0083-measured-rim-and-metal-highlights.md)) on the PC's native profile and the Web. The
consoles and the PC's console profiles ignore all of it, and none of their drawing code changed. A
frame that asks for none of it is the old one, byte for byte.

## Decisions

### 1. The sky a surface mirrors can be a table

Three colors by height (ADR 0069) are a fit. A sky that is bright in a thin band at the horizon has no
such fit: under it a polished metal ball missed by 29/255 on average. A `SkyTable` holds what is
gathered around each height, for each roughness, already averaged over the GGX lobe:

```rust
// Once, at the load: y is the sine of the elevation. Nowhere else is a table read.
let sky = r.caps().linear_light.then(|| SkyTable::bake(&|y| painted_sky(y)));
// Every frame, before the draws; light.reflection has a strength.
if let Some(sky) = &sky {
    light.sky_table = r.push_sky(sky);
}
r.set_linear_light(Some(&light));
```

**Bake only where `caps().linear_light`.** `bake` calls the sky half a million times, with a `cos` and a
`sqrt` each. On the consoles `push_sky` answers `NONE`, so all of it would be thrown away.

A sample of `NaN` (`y.powf(0.5)` under the horizon) is left out of the averages, and a debug build
panics with its height; it used to blacken every rough cell whose lobe reached it. Infinity is
`BRIGHTEST`, as 1e30 is.

A game may also fill `SkyTable::cells` with a table made elsewhere, given as light in linear values. The
three colors stay the short form: a light without a table draws them with the code it had, and they
are what is drawn where no table is held (a ninth one in a frame). `Reflection::{strength, grazing}`
apply to a table as to the colors, and a metal gives up the same part of its ambient.

`push_sky` compares with what the slot held, so the same table every frame uploads nothing. An id is of
its frame: one kept from an earlier frame draws the three colors, never another sky.

**Size and spacing, by numbers.** 32 heights by 16 roughnesses. Error of a ball in 1/255 (mean of the
worst gloss / worst pixel) under a sky with a band a tenth of the height wide:

| table | worst mean | worst pixel |
|---|---|---|
| 32 x 16, heights spaced evenly | — | 41 to 59 |
| 32 x 8, heights by the cube | — | 6.5 to 14.4 |
| **32 x 16, heights by the cube** | 0.72 | 3.5 |
| 64 x 8, heights by the cube | — | no better than 32 x 8 |

Column `i` is at height `t³`, `t` even in −1..1: half the columns lie within 7 degrees of the horizon.
Row `j` is at roughness `t^1.5`: a mirror's lobe changes the fastest. A band much thinner than a
twentieth of the height falls between columns; widen it, or fold its light into a wider one.

**On the GPU** the eight tables of a frame share one `Rgba16Float` texture of 32 x 128 (32 KB), read
once per pixel with a linear filter. It is a single texel until a frame pushes a table. A texture and
not the uniform block: 512 colors a sky don't fit beside the states in WebGL2's 16 KB.

**Where a rough lobe looks.** The table is read at the height of the lobe's mean direction, which leans
from the mirrored one toward the normal as the surface gets rough. With `grazing` (ADR 0083, a law
measured on pictures that read the sky at the plain mirrored direction) it is read there.

### 2. What the error is

Metal balls of five glosses under the banded sky, against the sky gathered with the GGX lobe by
sampling on the CPU, times the share of ADR 0083's law (`grazing` 1). Real pictures, the same on both
T&L paths, in 1/255 (mean / worst):

| gloss | three nearest colors | table |
|---|---|---|
| 0.20 | 4.85 / 56 | 0.23 / 2 |
| 0.40 | 6.34 / 60 | 0.16 / 1 |
| 0.60 | 13.01 / 70 | 0.19 / 1 |
| 0.80 | 24.15 / 70 | 0.32 / 2 |
| 0.95 | 28.64 / 100 | 0.21 / 4 |

"Nearest" is the least-squares fit of the three colors to the same sky.

**Against the whole microfacet integral** (`grazing` 0), where the lobe is not split from its share,
the table is still better at every gloss, but not exact:

| gloss | three nearest colors | table |
|---|---|---|
| 0.20 | 2.28 / 14.8 | 2.20 / 12.3 |
| 0.40 | 5.72 / 57 | 2.32 / 12.6 |
| 0.60 | 14.69 / 68 | 3.08 / 27 |
| 0.80 | 24.2 / 81 | 1.90 / 30 |
| 0.95 | 27.3 / 92 | 0.32 / 3.6 |

Toward a ball's rim the real lobe is stretched, and no table by height and roughness holds a stretched
one. That is the usual limit of a prefiltered sky.

### 3. The ambient's equator was already there

`Ambient::Trilight { sky, equator, ground }` has been in the core, the shaders and the scene files
since ADR 0067: the normal's height mixes the sky or the ground into the equator's color. Issue #299
asked for it because the base light (`Light::ground`) has two colors only. What it lacked was a
measure and a golden. Against the light a white ball gathers from a sky with a strong horizon: two
colors 28.9 / 46.0, three 8.6 / 16.2, harmonics (`Ambient::Sh`) 1.0 / 9.7.

### 4. A cone fades by a curve the game picks

`LinearLight::cone: ConeFade`. `Smooth` is the S (`t²(3 − 2t)`), `Squared` the linear ramp squared
(`t²`), `t` running from the outer angle's cosine to the inner one's. The default, `Falloff`, is what
the tier has always done: the S under `LocalFalloff::Smooth`, the squared ramp under `InverseSquare`.
So the two can now be told apart. The base light's spots keep their S.

A lamp's shadow map (ADR 0084) takes only the outer angle of the cone, for the reach of its face.
The curve is no part of it, and nothing changed there.

### 5. Translucent draws can receive shadows

`r.set_translucent_shadows(true)`: the blended, additive and multiplying draws after it take the
sun's mapped shadow and the marked lamps', by the same filter as opaque ones. Off by default and at
every `begin_frame`. They are still never written to a map, and what stands behind a pane keeps its
own shadow, so both show.

It is a state beside `set_back_faces` and not a flag of the draw: `ModelParams::flags` has no bit
left (ADR 0082) and `ModelParams` no byte (ADR 0073). It is read when the draw is queued, so a batch
may hold both kinds. `DrawFlags::NO_SHADOW_RECEIVE` still wins. Water, unlit draws and billboards,
which the tier doesn't light, and render targets, which have no map, ignore it.

### 6. Modules

The tier picks its shaders by what a frame asks (ADR 0083, 0084). The table is one more rung,
`Terms::Tabled`, over `Measured`; it holds what that one does. The cone and the translucent receiver
need none: a value in the set each. So the modules that can exist go from 24 to 32, and those a frame
or a load builds do not grow: one rung, up to eight jobs, before and after.

```rust
let passes = LinearPasses::of(&light).with_sky_table();
r.precompile(&PrecompileRequest::EVERYTHING.with_linear(passes));
```

`LinearPasses::of` turns it on by itself for a light that names a table; at the load there is no frame
to name one in, so ask with `with_sky_table`.

**A frame without a table draws with the table's modules when those are ready and its own are not**
(`linear_variant`): a menu with no metal, or a light that kept an old id, in a game that precompiled for
its tables. Building the plain rung there stalled the frame, on the Web most of all. Asking for both at
the load would double the jobs, and still miss the menus two rungs down. The set names no table, so
the shader takes the branches the frame's own rung would. A game that never asks for a table keeps
its modules and its bytes. The lower rungs among themselves are as before: `Measured` precompiled
doesn't serve a `Plain` frame.

## Measured

On an AMD RX 7800 XT (Vulkan, RADV), a floor filling the picture at 8K, paired blocks of 60 frames in two
runs, the difference divided by 16. The same frame against itself gives up to ±0.004 ms, with quartiles
up to 0.016 away.

| | per 1080p frame |
|---|---|
| a table over the three colors, `grazing` and `metal_shine` on both sides | +0.005 to +0.009 ms |
| the whole reflection by table over none | +0.071 to +0.075 ms |
| `Trilight`'s equator | 0 within the noise |
| `ConeFade::Squared` over `Smooth`, one spot | 0 within the noise |
| a pane over the whole picture that takes the sun's shadow | +0.004 to +0.016 ms |
| any of them, on the N64, the 3DS and the PC's console profiles | 0: not compiled, or ignored by a call |

A table that changes costs 4 KB of upload in its frame; `SkyTable::bake` calls the sky half a million
times, once. **Not measured on an integrated GPU**: `sky_cost_at_1080p` prints these with
`TRINO_POWER=low`.

## Left out

- **Skies that change around the vertical** (a sun's disc, a city on one side): the table is by height
  alone. The sun's own highlight is `metal_shine`'s.
- **Tables in scene files.** A scene keeps three colors (`surroundings`); a table is baked and pushed
  by the game. `cone` is in scene files.
- **The editor's controls** for the cone: the Inspector keeps a file's value and doesn't show it.
