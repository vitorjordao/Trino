# ADR 0083: A measured rim, and highlights with the metal's own strength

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

A highlight is multiplied by white, toward the albedo as the surface is a metal. At
`metal_shine` 1 that color is the head-on reflectance over a dielectric's:
`(0.04 + (albedo − 0.04)·metal) / 0.04`, up to 25. As one formula,
`1 + (albedo·(1 + 24·metal_shine) − 1)·metal`: at `metal` 0 it is 1 whatever the shine.

The lobe stays the engine's (ADR 0065): its shape is not GGX's, so a gap remains.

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

The highlight, on a ball under a sun of 0.8, against the microfacet model of the glTF 2.0
specification (appendix B; `a_metals_highlight_takes_its_own_strength`):

| Ball | Dielectric's strength | `metal_shine: 1` |
|---|---|---|
| gloss 0.45, metal 0.6, albedo 0.7 | 17.7 | 11.7 |
| gloss 0.45, metal 1, albedo 0.9 | 47.7 | 31.6 |
| gloss 0.6, metal 0.6, albedo 0.7 | 10.5 | 6.0 |

Past a gloss of about 0.8 the lobe is already as bright as the model asks and the full shine
overshoots (1.2 → 3.1 for metal 0.6): use less there.

## Left out

- **A fourth sky color** (#247 says it would only help near-mirrors).
- **GGX highlights.** They would change every glossy surface, not the metals.
