# ADR 0065: Emissive strength and metal

Status: accepted (December 2026). Issue #186, first part (scrolling UVs, decals and texture
wrap follow). Adds two defaulted fields to `ModelParams`, `SubmeshSurface` and
`*.material.ron`, and TSCN v13, written only for a scene that uses them.

## Context

The emissive is an 8-bit color, so the brightest a surface can shine is white. The PC and the
Web draw the 3D into a float target when the post stack runs (ADR 0033) and bloom starts at a
threshold in linear light: with the usual threshold of 1.0 no emissive ever reached it. And
every highlight was the light's own color over a full diffuse, which reads as plastic; gold or
steel needs a highlight of the surface's color over less diffuse.

## Decisions

### 1. Two bytes a draw

- `emissive_strength: EmissiveStrength`, sixteenths in a `u8`: 0 to 15.9375, 1 by default.
  A step of 1/16 beside an 8-bit color is finer than the color's own steps at strengths past
  1, and `EmissiveStrength::split` finds the pair for an HDR color within one of them.
- `metal: u8`, 0 (none, the default) to 255.

`ModelParams` stayed at 140 bytes (144 since [ADR 0066](0066-texture-scroll-decals-and-wrap.md)) and
`SceneNode` at 400: the fields sit in padding. The consoles
have no heap to give for a feature they ignore, which rules out an `f32` or an HDR color.

### 2. What they mean

`trino_core::surface` is the reference, and the shaders are held to it by
`crates/platform-pc/tests/material_surface.rs`.

- **Emissive:** `(lit + emissive · strength) · texel`, in the display-encoded space every color
  of the engine is in, before the fog. The lit part still stops at white, as it did; the sum
  does not. The texture multiplies the sum, so a texture masks what glows. Only the target cuts
  it: at white in the 8-bit target, nowhere in the float one. Strength 4 of white is then
  `decode(4) ≈ 25` in linear light.
- **Metal:** light that enters a metal is absorbed, so a metal has no diffuse of its own, and
  its reflection takes its color. The global light's and the local lights' diffuse is multiplied
  by `1 − metal`; their highlights by `mix(white, albedo, metal)`. The **ambient stays**: it
  stands for surroundings of one brightness in every direction, and a mirror in such
  surroundings sends back that brightness times its color, which is what the ambient term
  already computes. The two-color ambient and the rim stay for the same reason.
  Highlights come from `gloss`: a metal without gloss is only darker. Metal alone therefore
  does not move a draw to the per-pixel pipeline.

### 3. Where

The PC's native profile and the Web, on both T&L paths. The N64, the 3DS and the PC's console
profiles ignore both fields and draw the frame they drew: the core's `tessellate`, `MemoKey`,
`rsp_eligible` and `gpu_check` do not read them (`crates/core/tests/material_surface.rs`). Their
targets are 8-bit with no post stack to feed; `Glow` (ADR 0033) is their halo.

- **GPU T&L:** the strength travels in the unused alpha of the instance's emissive, the metal in
  the unused alpha of its first palette color: the instance does not grow. Strength 1 takes the
  old expression, so a default draw is bit for bit what it was.
- **CPU T&L:** its colors are bytes. A draw with another strength is tessellated with a black
  emissive, and the glow is added when its triangles become `f32` vertices. Under fog the share
  that gets through at each corner comes from a second pass of the same T&L (a white emissive on
  black, toward a black fog), the only case that costs a pass.
- **Water** takes the strength (lava) through its own set. It ignores the metal.

### 4. Formats

- **Material file:** `emissive_strength: 4.0`, `metal: 200`, not written at the defaults. A
  strength outside 0..=15.9375 or not finite is a problem of the file (`scene check`).
- **TSCN:** the node's two reserved bytes (strength xor 16, so that 0 is the default, and the
  metal). A 20-byte submesh surface had none left: the metal takes the high nibbles of the filter
  and detail-scale bytes, the strength the alpha of the emissive, stored so that the default is
  the 255 already there. The sizes do not change, but an older reader takes a surface's metal for
  its filter and detail scale (`0x5A` turned `Point` into `Default` and a scale of 1 into 4). So a
  scene where some draw has either field is written as **TSCN v13**, which an older reader refuses
  (`UnsupportedVersion`: rebake or update), like props (v11) and submesh surfaces (v12). v13 is
  v12's layout with both pointers always there: at most 16 bytes more. A scene without the fields
  keeps its version and its bytes; readers take v8 to v13
  (`crates/scene/tests/{material_surface,tscn_ladder}.rs`).

### 5. Unity import

URP's `_EmissionColor` is HDR and its `_Metallic` 0..1. The metallic becomes `metal`. The
emission is exported as authored: in a **linear** project an HDR color is linear light (an HDR
color, unlike a plain one, is not stored sRGB-encoded: the public Shader Graph manual, *Property
Types*, has a gamma project convert it from RGB to linear to get the stored value back), so it is encoded before it is split into
color and strength; in a gamma project it is encoded already. Before this the importer cut the
raw value at 1 and wrote it as display color, which also drew emissions *below* white too dark in
linear projects (0.5 of light was written as 128, which is 0.22 of light; it is 188 now). An
emission past the range is cut and reported (`hdr_emission`).

## Rejected

- **An HDR emissive (3 × `f16` or a shared exponent).** Grows `ModelParams`, and the consoles
  would have to turn it back into the byte color they draw.
- **Strength in linear light** (decode, multiply, encode). Physically tidier, but the lit color,
  the tint and the texture all multiply encoded values; one term in another space would make
  strength 1 differ from the emissive as it was.
- **Reflecting an environment map.** The engine has none; the ambient argument above is what a
  metal does without one. Under the linear-light tier a scene can give it three colors to mirror
  instead ([ADR 0069](0069-linear-environment-reflection.md)).

### With the linear-light tier

A frame lit by [ADR 0067](0067-linear-light-tier.md) carries both. The strength still multiplies
the *encoded* emissive and the product is decoded (`lit::emission` = `decode(emissive ·
strength)`), so one material gives the same light in both tiers and an importer splits an HDR
color once (`EmissiveStrength::split` of the encoded color). Decoding first would make white at
strength 4 shine 4 here and 25 under the base light, and an imported emission of 16 reach the
screen as 3.3. What differs is what multiplies or mixes *after* the emission: the texture and the
fog work on decoded values here and on encoded ones there. `lit::LinearSurface::{emissive, metal}`
is the reference, the "metal" scene of `crates/platform-pc/tests/linear_light.rs` holds both T&L
paths to it within 2/255, and `material_surface.rs` holds both tiers to light worked out by hand. They cost no
vertex, instance or varying byte: the metal sits above the packed light set, the strength where the
base color's alpha was free.

## Consequences

A renderer change that adds a draw path must carry both fields (`gpu_tnl::instance`,
`cpu_tnl::run_job`, the water set). Costs are in the pull request of #186's first part.
