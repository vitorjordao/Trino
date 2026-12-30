# ADR 0085: a cutoff per draw, back faces alone, and a blend that multiplies

Status: accepted (December 2026). Issue #222 (items 4 and 5). No format change: one field in `Caps`,
one `Blend`, two `Renderer` methods with defaults. `ModelParams` keeps its 144 bytes.

## Context

- A texture with holes is cut at one half. A leaf painted for another cutoff comes out thinner or
  fatter than its author drew it, and its shadow on the map had no holes at all: a caster is depth
  alone.
- An outline by an inverted hull (the model again, a little bigger, seen from inside) needs the back
  faces without the front ones. `double_sided` gives both, and a second mesh wound backwards costs
  its memory and turns inside out under a mirrored matrix.
- A stain, a painted shadow or a tint on what is behind wants the product, not a mix. Alpha over
  black gives gray, not the ground's own color darkened.

## Decisions

### 1. The first two are renderer state, the third a `Blend`

`Renderer::set_alpha_cutoff(Option<f32>)` and `Renderer::set_back_faces(bool)` hold for the draws
after them, like `set_texture_filter`, and are cleared at `begin_frame`. They don't end a batch: an
order and the distance go on across a change. `ModelParams` and its flags have no bit left (ADR 0082),
and a byte more is paid by every entity of an N64 game. Draws of a batch that differ in either are
drawn by separate calls or carry it in the copy's own data, never the last value set.

### 2. The cutoff

A texel is kept when its alpha is at or past the cutoff, in steps of 1/255: the comparison sits
halfway below the first alpha that is kept, so an interpolation's rounding never decides. `0.0` keeps
everything (the draw is opaque whatever its texture says), `1.0` only 255, `NaN` is one half.

- **For opaque draws with a texture that has holes.** One that blends (a tint's or a vertex's alpha,
  `BLEND`, additive, multiply), water, liquids, billboards and opaque textures take no notice.
- **A texture that would blend is cut instead**, writes depth and leaves the translucent order. That
  is what the call asks for.
- **`None` is the old frame, byte for byte**, on both T&L paths.
- **The shadow has the same holes**, the sun's and those of the marked lamps (ADR 0084). On a map a caster
  with a cutoff of its own is drawn with its texture and cut at the same value; each submesh's surface
  brings its texture. Without a cutoff a caster stays solid, as before: shadows of games that never asked
  don't move. Blob and planar shadows stay solid. A copy of an instanced draw casts by its own tint: one
  that blends is not cut.
- **The shadow reads the base texture alone**, not a detail or surface layers, and a scroll at the
  frame's clock like the draw.

### 3. The back faces

A draw shows the faces that turn away from the camera and none that face it. What faces away is
judged after the mirror of ADR 0081: a hull under a scale of -1 is still seen from inside.
`double_sided` wins: it shows both.

- **Flat shading lights the side that is seen**, by the triangle's normal turned to the camera. A
  smooth mesh keeps the normals it was baked with, pointing out: an outline is `Unlit` anyway.
- **Shadows don't change.** A hull that should cast none, from the sun or from a marked lamp, has
  `ShadowCast::None`.

### 4. `Blend::Multiply`

`dst · (src·a + 1 − a)`, a channel at a time: white or no alpha changes nothing, black at full alpha
is black. In encoded values, or in linear light under `LinearBlend::scene`; `surface::multiply_encoded`
and `lit::multiply` are the references. It is depth tested, writes no depth and sorts with the
translucent and additive draws by order, then distance.

- **Fog takes it to white, not to the fog's color.** The fog already covered what is behind it: a
  stain in full fog must change nothing. Multiplying by the fog's color would draw a dark patch in a
  white haze.
- **The factor stops at 1.** A lit white under a strong sun would brighten the post stack's float
  scene. Multiplying never adds light.
- **It is lit like any other draw.** A stain that must keep its color under any light is `Unlit`.

### 5. `Caps::draw_modes`

True on the PC's native profile and the Web, for the three. False on the N64, the 3DS and the PC's
console profiles: the two calls do nothing there, and `Blend::Multiply` draws as `Blend::Alpha`.
Neither console's renderer changed. An opaque draw with `Multiply` still leaves the N64's RSP and the
3DS's PICA200 for the CPU's T&L there (their checks take `Blend::Alpha` alone), so it costs more than the
same draw without it. A game asks, and gives those targets another art: a second mesh
for the outline, a translucent dark for the stain.

## Consequences

- A frame that uses none of it is the same, byte for byte.
- The scene's pipelines went from 13 to 17 a set, built with the renderer: 159 ms to make one instead
  of 158 (a Renoir iGPU, 12 pairs of runs, Mesa's shader cache warm), under the noise.
- A frame without the modes costs what it did: 400 masked cards with a mapped shadow at 1080p,
  12.56 ms against 12.46, 0.07 ± 0.24 in nine pairs. With a cutoff each 11.9, from behind 10.6;
  400 blended ones 7.1 by alpha and 7.2 multiplied.
- The N64 ROM grew by 224 bytes of `.text`; the T&L's hot code and block are the same size.
- A masked caster costs its texture's reads in the map's pass; solid ones keep the depth-only
  pipeline.
- Material files carry `alpha_cutoff` (optional, bare, `0..=1`; §6 below); back faces and
  `Blend::Multiply` remain drawing-code only.

## Rejected

- **A `ModelParams` field, or a table of modes with an index in it.** The first grows the struct; the
  second needs the bits the flags don't have.
- **Holes in every textured caster.** Right in principle, and it would change the shadows of every
  game that has a leaf. The cutoff is the way to ask.
- **Multiply by the fixed-function `Dst·Src` alone.** It has no opacity and no way to fade in fog. The
  shader makes the factor, the blender multiplies.

## 6. Material key `alpha_cutoff` (issue #398)

Hair cards and foliage need a cutoff authored in `assets/materials/*.material.ron` (`alpha_cutoff: 0.5`,
optional, bare, `0.0..=1.0`; omitted when `None`).

### Size trade-off (measured)

`ModelParams` has zero padding bytes left after ADR 0066:

| Struct | Before | With `alpha_cutoff` on `ModelParams` | With `CUTOFF_BLOCK` in `SceneNode::surfaces` |
|---|---:|---:|---:|
| `ModelParams` | 144 B | 148 B (+4 B) | **144 B (+0 B)** |
| `Entity` | 352 B | 360 B (+8 B on 64-bit, +4 B on 32-bit) | **352 B (+0 B)** |
| `SceneNode` | 400 B | 408 B (+8 B on 64-bit, +4 B on 32-bit) | **400 B (+0 B)** |

Putting `alpha_cutoff` on `ModelParams` would cost every `Entity` and every `draw_model` call 4 bytes
on the N64 and 3DS even though `Caps::draw_modes` is false there. Instead, `Renderer::set_alpha_cutoff`
stays renderer state, and scenes carry the quantized first-kept byte (`trino_core::surface::alpha_cutoff_byte`,
`0..=255`) inside `SceneNode::surfaces` — the same pointer-to-block slot that already holds submesh
surfaces (`1..=8`) and stylized liquids (`LIQUID_BLOCK = 0xFF`, ADR 0073):

- **`CUTOFF_BLOCK = 0xFE`** (`node_cutoff(byte)`): whole-model cutoff (`b[1] = byte`, rest zero).
- **With submesh surfaces** (`node_surfaces_with_cutoff`): `b[1] = 1, b[2] = byte` in the block's
  previously reserved header bytes (`b[1..4]` are zero on all earlier blocks).
- **`draw_nodes_with` and `DrawItem::draw_with`** bracket the node's draw with
  `set_alpha_cutoff(Some(c))` and `set_alpha_cutoff(None)` only when `alpha_cutoff` is set, compiled
  out on the consoles (`#[cfg(not(any(target_os = "none", target_os = "horizon")))]`).
- **TSCN v20** (`TSCN_CUTOFF_VERSION`): written only when a PC or Web scene actually uses
  `alpha_cutoff` (consoles resolve it to `None`, just like liquids). Every existing scene keeps its
  version, its TSCN bytes and its exported Rust code byte for byte.
- **Whole-model scope:** `alpha_cutoff` on a submesh material in `materials: [...]` warns in `resolve`
  and is ignored (as with `uv_scroll`, `water` and `liquid`); `scene check` flags values outside
  `0..=1` and warns when combined with `water` or `liquid`.
