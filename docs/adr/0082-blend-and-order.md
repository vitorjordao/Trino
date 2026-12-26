# ADR 0082: which draws blend, and in what order

Status: accepted (December 2026). Issues #266 and #222 (items 6 and 7). No format change: spare bits
of `ModelParams::flags`, one field in `Caps`, two `Renderer` methods with defaults.

## Context

- A draw was translucent only when its tint or a vertex had an alpha below 255. A material that is
  transparent by its state and full in alpha (ink over cloth, a fade that ended) turned opaque: it
  wrote depth and left the back-to-front order. Ports clamped it to 254, and under `LinearBlend` the
  1/255 of a white background that is left shows as 13.
- Translucent draws go by distance. A game with an authored order had to cut its frame with repeated
  `set_camera` calls.
- A frame drew 256 dynamic meshes. The rest vanished in submission order, which hits the
  translucent ones, with a counter as the only trace.

## Decisions

### 1. `DrawFlags::BLEND`: blend this draw

It is depth tested, writes no depth and takes its place among the translucent draws, whatever its
alpha. The blend is still `src·a + dst·(1 − a)`, so at 255 the background is gone, in encoded and in
linear light alike. It is a material's mark: a `SubmeshSurface` carries its own.

### 2. `ModelParams::with_order`: -8 to 7, before the distance

The lower is drawn first, under the others. Between equal orders (0 unless set) distance decides, as
before. It holds for translucent and additive draws, on both T&L paths and in the stream that merges
them: a GPU copy and a CPU triangle compare by order, then depth. All copies of a
`draw_model_instances` call have its order.

- **Four bits in `flags`, not a field.** `ModelParams` has no padding left; a byte more would make it
  148, paid by every `Entity` and `SceneNode` on the N64. Sixteen places are what the flags' byte had
  free. A game with more layers than that still has the camera calls.
- **It orders one batch.** What comes after its end is over it. Any 2D draw ends it, and any
  `set_camera`, a `set_linear_blend` that changes `scene`, a change of screen or of render target. A
  light, the lamps and a scissor don't.
- **`set_camera` with the camera already set still ends it.** Games cut their frame that way to get an
  order before this existed, and one with more than sixteen layers still does: the call is a
  documented cut, not an accident.
- **Not opaque draws** (depth resolves them) **nor water**, which stays last.

### 3. `Renderer::set_dynamic_mesh_limit`, and a frame that says what it left out

The default stays 256: each mesh of a frame keeps a blob and a GPU buffer, and a runaway loop should
stop somewhere. A game asks for up to 16,384 and gets the number granted. The setting stays until set
again. `Renderer::dropped_meshes` lists the calls that drew nothing: which `draw_mesh` call of the
frame, its size, and `Limit`, `Vertices` or `Invalid` (64 at most;
`FrameStats::dynamic_rejected` still counts all).

### 4. `Caps::draw_order`

True on the PC's native profile and the Web, for 1 and 2. False on the N64, the 3DS and the PC's
console profiles: there a draw blends by its alpha and sorts by its distance. Neither console's
renderer changed. `set_dynamic_mesh_limit` answers 0 where no dynamic mesh is drawn.

## Consequences

- A frame that sets none of it is the same, byte for byte.
- `with_order` on a draw that doesn't blend does nothing. Give it `BLEND`.
- A blended draw doesn't write depth, so a closed mesh at full alpha shows its far parts by the order
  of its triangles. Keep `BLEND` for flat or convex art, or for one that was transparent already.
- Material files and scenes have no key for either yet: the flag is the drawing code's.

## Rejected

- **`Blend::Over`, a third `Blend`.** Every `match` on it, the consoles' included, would need an arm.
- **Order as the sort's whole key, opaque draws too.** It would undo the grouping by texture.
