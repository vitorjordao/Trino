# ADR 0069: The linear-light tier mirrors its surroundings

Status: accepted (December 2026). GitHub #237. Extends [ADR 0067](0067-linear-light-tier.md);
the consoles and the base light are untouched.

Under the linear-light tier nothing reflected the scene around it. A metal has no diffuse color
of its own, so in the shade it had only a borrowed ambient, and everything else missed the few
percent a surface mirrors, which grow at grazing angles: 3 to 4 % of the pixels of an outdoor
frame differ by more than 8/255 without it (#237).

## Decisions

### 1. What is mirrored: three colors by height

`LinearLight::reflection` is a `Reflection`: `sky`, `horizon`, `ground` in linear light, mixed
linearly in the direction's height, times a `strength`. It needs no texture, no asset and no
binding (the tier's bind group sits in the last of WebGL2's four groups).

What each choice misses, measured against the integral of the model in §2 over a plain sky
(above 0.35/0.55/1.0, horizon 0.75/0.80/0.85, below 0.12/0.10/0.08), 25 angles × 17 roughnesses ×
48 orientations. The mean is weighed by the area each angle has on a sphere's picture, in linear
light, for a white metal:

| Way | Mean error | Worst (n·v ≥ 0.08) |
|---|---|---|
| One color, the sky's average | 0.175 | 0.61 |
| The gradient, read at the mirror direction | 0.051 | 0.41 |
| The gradient, blurred around the mirror direction (Karis's n = v = r) | 0.027 | 0.28 |
| **The gradient over the lobe's own mean and width (§3), with exact energy** | **0.007** | **0.05** |

One color is out: a metal would look the same from above and below. Every row is given the exact
energy, so the table is about direction alone; the fitted energy moves the last one by less than
0.001 (worst 0.054).

### 2. The model is glTF's

The microfacet BRDF of the glTF 2.0 specification, appendix B (Khronos, public): the GGX
distribution with α = roughness², its separable Smith masking, Schlick's Fresnel, and a head-on
reflectance of `mix(0.04, albedo, metal)`. Roughness is `1 − gloss`, so an importer that writes a
source's smoothness as `gloss` gets the reflection that smoothness means. The highlights keep the
engine's own lobe (ADR 0065): the two agree about which surface is glossier, not about how wide.

Energy that bounces twice between facets is not added back, so a white metal of gloss 0 mirrors
31 % of the light head-on and 60 % at the edge.

### 3. Three numbers of the lobe, fitted here

Over a light that depends on height `y` alone, and linearly on each side of the horizon, the
integral needs exactly: how much is gathered, the mean of `y`, and the mean of `|y|`.

- **How much** is `f0·scale + bias` (the split sum of Karis 2013, equation 8).
- **The mean of `y`** is exact once the lobe's mean direction is known, and by symmetry that
  direction lies in the plane of the normal and the mirrored eye: two weights.
- **The mean of `|y|`** is taken as `√(steep·mean² + width²)`.

`trino_core::reflection::Lobe` gives them as short polynomials in `n·v` and the roughness, with one
`exp2` and one square root. The coefficients are this engine's, from a least-squares fit to the
integral; no published fit or code was used. `crates/core/tests/reflection.rs` integrates the
model again and holds the whole formula to it: under a pale horizon, the sky that asks most of all
three numbers, it is off by 0.010 on average and 0.07 at worst for a white metal, by 0.0015 and
0.052 for a dielectric (the worst near the silhouette, n·v about 0.1). Polished, a metal is exactly a mirror.

Lagarde and de Rousiers (2014, §4.9.3) describe the same shift of a rough lobe from the mirror
direction toward the normal; the table above is what it is worth here.

### 4. A strength per scene; 0 is off

`strength` 0 is the default. `LinearLight::finite` turns any such reflection into
`Reflection::OFF`, so its colors open no lighting state. The reflection
is compiled into shader modules and pipelines of its own (`MIRRORS`), built the first time a frame
mirrors something, so the others run the very code they ran before. A branch on a uniform was
tried first: skipped at run time, it still made the driver (RADV) round one pixel of a 640×480
frame another way. A frame where one draw mirrors draws all its linear draws with those pipelines.

The numbers ride in the unused fourth components of the ambient's harmonics: a lighting set
keeps its 784 bytes, a block its 20 sets, and a set without a reflection its very bytes.

### 5. A metal trades its ambient for it

ADR 0065 left a metal its ambient's diffuse because it had nothing to mirror. With a reflection it
gives up `metal · min(strength, 1)` of that ambient, so it isn't lit twice, and nothing jumps as
the strength leaves 0. An importer folds its source's intensity into the colors and leaves the
strength at 1. A dielectric's ambient is not touched: `LinearLight::diffuse` already is the share
it scatters.

**Energy.** With everything white (albedo, ambient and surroundings of 1), a metal gives back at
most 1.018 times the light it gets: the fit's error, over every angle and gloss. What is no metal
can pass 1, because the reflection comes on top of the whole diffuse (glTF takes the Fresnel share
off it): with `diffuse` at its default of 1 a polished white one gives 1.04 head-on and 1.64 at
n·v 0.1. Only pale surfaces show it. With a reflection on, set `diffuse: 0.96`: head-on that
closes the sum at 1, and the edge still passes it (1.60). `how_much_light_a_white_surface_gives_back`
(`crates/core/tests/reflection.rs`) holds these numbers.

**Absurd numbers.** `finite` also holds each color times the strength to 32768
(`reflection::BRIGHTEST`): a product past `f32` drew black, and past 65504 it leaves the post
stack's 16-bit floats. It mirrors white instead. Numbers below that are not touched.

The reflection is added after the light: shadows, `diffuse` and the wet darkening do not scale
it. Wetness raises the gloss it reads. Fog covers it. A mesh without normals mirrors nothing and
keeps its ambient. Screen-space ambient occlusion darkens it with the rest of the frame.

### 6. Where

PC native and the Web, both T&L paths, one shader (`lin_mirror`), in WebGPU and WebGL2. The N64,
the 3DS and the PC's console profiles ignore it with the rest of the tier. TSCN carries none.

### 7. Files

`linear_light: Some((reflection: 1.0, surroundings: Gradient(sky: .., horizon: .., ground: ..,
intensity: 1.0)))`. `surroundings` defaults to `Ambient`, the ambient's own colors up, across and
down. Neither field is written at its default, so existing files save the same.
`LinearLight` has one more public field: a literal needs `..LinearLight::DEFAULT`, which exported
scenes now write. A scene exported with a linear light before this must be exported again.

## Left out

- **Cube maps and reflection probes.** They show objects, clouds and a sky that turns with the
  compass; they need an asset kind, a bake (or a capture) filtered by roughness, two bindings and
  a choice of probe per draw. The lobe here would then pick the direction and the level.
- **Occlusion of the reflection** by the scene: a metal indoors mirrors the sky it is given.
  Give indoor scenes their own colors.
- **The sun's disc.** The highlights are the sun's reflection.
- **Harmonics as the mirrored light.** They are already blurred by the cosine lobe
  (`Reflection::from_ambient` reads three colors from them as a start).
- **Multiple scattering** and measured metals.
- **Unlit draws, water, billboards and particles**, as in ADR 0067.

## Measured

On a Radeon RX 7800 XT (RADV), a release build, a full-screen glossy half metal at 7680 × 4320
(a grid of 4 × 4 1080p frames, so that the difference stands clear of the clock), the same frame with
and without the reflection, taken in turns:

| Picture | Without | With | Per 1080p frame |
|---|---|---|---|
| 7680 × 4320 | 2.00 ms | 2.67 ms | **+0.042 ms** (quartiles 0.034 to 0.052) |
| 1920 × 1080 | 0.58 ms | 0.64 ms | +0.06 ms (quartiles −0.003 to 0.30: noise) |

That is every pixel of the screen paying for it; a scene pays for the pixels its lit surfaces cover.
The machine was busy with other work while it ran.

On an integrated GPU (AMD Radeon Graphics, Renoir, RADV; 2026-12-24, a release build, nothing else
running), the same full screen at 1920 × 1080, in two runs: **+0.38 ms** and **+0.59 ms** a frame.
A phone was not measured. The bench is `reflection_cost_at_1080p`
(`crates/platform-pc/tests/linear_light.rs`).

- **Against the core:** in the "mirrored" scene (metals, a wet floor glossier than its material,
  shadows, lamps) both T&L paths are within 1/255 of `shade_linear` over 193 935 pixels.
- **Off:** no byte of the uniform block, no texture and no pipeline is added; the frames drawn with
  the tier on and the reflection off are the bytes `main` draws.
