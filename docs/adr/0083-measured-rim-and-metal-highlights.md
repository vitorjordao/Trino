# ADR 0083: A measured rim, and a metal's own highlights

Status: accepted (December 2026). GitHub #247. Extends
[ADR 0069](0069-linear-environment-reflection.md) and
[ADR 0065](0065-emissive-strength-and-metal.md) under the linear-light tier (ADR 0067); the
consoles and the base light are untouched.

Two gaps measured on spheres against a reference renderer (#247), for games that must match a
picture made elsewhere:

- the reflection of a face seen edge-on is weaker than the reference's;
- a metal's highlight has the metal's color but the strength of a dielectric's.

## Decisions

### 1. `Reflection::grazing`, 0 to 1

At 1 the share of the light a surface mirrors is the law measured in #247, times the part of the
lobe that leaves the surface:

```text
share = (f0 + (edge − f0)·(1 − n·v)⁴) / (1 + α²)
edge  = min(1, gloss + 1 − 0.96·(1 − metal))        α = (1 − gloss)²
```

Between 0 and 1 it is mixed with the split sum of ADR 0069. The direction the light comes from
and its blur stay the lobe's: only *how much* changes.

`1 / (1 + α²)` is no fit. It is the cumulative of the GGX distribution (Walter et al. 2007,
equation 35, solved for the random number) at 45 degrees: seen head-on, a facet tilted further
than that throws the light into the surface. Without it a matte metal mirrors twice what it should.

It is an option, not the new default: the split sum is the better answer to the microfacet model
the engine documents, and today's pictures stay.

### 2. `LinearLight::metal_shine`, 0 to 1

The engine's highlight is a Blinn-Phong lobe (ADR 0065) made for what is no metal. At
`metal_shine` 1 the metal's part of a surface takes the lobe of the glTF 2.0 specification
instead:

```text
highlight = blinn_phong · color · (1 − metal) + metal · D · V · (n·l) · F0
F0 = 0.04 + (albedo − 0.04)·metal        α = (1 − gloss)²
```

`D` is the GGX distribution and `V` Smith's masking (appendix B). Between 0 and 1 the share is
`metal · metal_shine`, so a surface of `metal` 0 never changes, to the bit, and no other surface
does either.

- **The first form was wrong.** It kept the Blinn-Phong lobe and multiplied it by `F0 / 0.04`, up
  to 25. That is the right strength on the wrong shape: over the 50 balls below it made 27 worse,
  by up to 4.8.
- **Schlick's rim is left out:** a few percent of a metal's highlight, and the table below has it.
- **`1 − (n·h)²` is the square of a cross product.** Subtracted, it has no digits left where a
  polished lobe reads it: the shader and the core were 44/255 apart at a gloss of 0.98, 2 now.
- **A cap of 1024 and a roughness of at least 0.05:** a mirror's highlight is a point far past
  any screen, and a strong light's would leave the post stack's 16-bit floats.
- **At a gloss of 0** a metal has the lobe too, a quarter of the light head-on. The engine's own
  has none there.

It is a field of the light, not of `Reflection`: it works with nothing mirrored.

### 3. Nothing for who doesn't ask

Both are 0 by default. Their code is in shader modules and pipelines of its own, built the first
time a frame has a state that asks (`linear::Terms`), as the reflection's is: ADR 0069 §4 says
why a branch on a uniform isn't enough. The two numbers ride, 12 bits each, in the one float a
lighting set had to spare, so a set keeps its 784 bytes and one without them its very bytes.

### 4. Files

`linear_light: Some((reflection: 1.0, grazing: 1.0, metal_shine: 1.0))`. Neither is written at 0.
`Reflection` and `LinearLight` have one more public field each: a literal needs `..`. A scene
exported with a reflection before this must be exported again.

## Measured

Mean error in 1/255 of the display over a sphere seen from three heights, no lights, under the
plain sky of ADR 0069 (`the_measured_law_closes_the_spheres`, `crates/core/tests/reflection.rs`):

| Sphere | Split sum | `grazing: 1` |
|---|---|---|
| gloss 0.12, dark | 3.7 | 1.0 |
| gloss 0.5, dark | 4.5 | 1.1 |
| gloss 0.75, dark | 3.2 | 0.6 |
| gloss 0.45, metal 0.5 | 7.7 | 2.0 |
| gloss 0.45, metal 0.8 | 7.7 | 3.0 |

With #247's own sky, its three colors fitted again for each law, the numbers of the issue (1.0,
3.1 and 4.5) become 0.6, 1.5 and 3.9. What is left at a gloss of 0.75 is the sky itself: three
colors don't hold it.

The highlight, on balls under a sun of 0.8 from three directions, against the microfacet model of
the glTF 2.0 specification with Schlick's Fresnel (`no_metals_highlight_gets_worse`): metal 0.1,
0.3, 0.6, 0.8 and 1, albedo 0.5 and 0.9, gloss 0.3, 0.45, 0.6, 0.8 and 0.95.

| 50 balls | Mean error | Worse than without |
|---|---|---|
| without `metal_shine` | 11.1 | |
| Blinn-Phong times `F0 / 0.04` (the first form) | 9.0 | 27, by up to 4.8 |
| `metal_shine: 1` | 2.2 | none |

| Ball | Without | `metal_shine: 1` |
|---|---|---|
| gloss 0.45, metal 0.6, albedo 0.7 | 17.5 | 6.2 |
| gloss 0.8, metal 0.6, albedo 0.7 | 1.2 | 0.5 |
| gloss 0.45, metal 0.1, albedo 0.5 | 2.6 | 2.3 |
| gloss 0.9, metal 1, albedo 0.9 | 2.0 | 0.0 |

A whole metal is on the model by construction; the partial ones are the evidence. What is left on
them is the Blinn-Phong of their other part.

The cost on an AMD RX 7800 XT (`reflection_cost_at_1080p`, one sun, drawn at 8K and divided by
16), over the linear light alone: the reflection +0.029 ms per 1080p frame, with `grazing` +0.046,
with `metal_shine` too +0.067. Each lamp that reaches a metal pays the lobe again. Not measured on
an integrated GPU.

## Left out

- **A fourth sky color** (#247 says it would only help near-mirrors).
- **GGX for what is no metal**: that would change every glossy surface of a game that asks for
  its metals.
