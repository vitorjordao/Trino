# ADR 0084: Shadows of the lamps a game marks

Status: accepted (December 2026). GitHub #265 and item 4 of #176. Extends the linear-light tier
([ADR 0067](0067-linear-light-tier.md)) on the PC's native profile and the Web; the consoles and
the base light are untouched.

A local light had no shadow: a lamp in a room lit what stood behind the wall. The sun had a map
(ADR 0025) and one was enough for it; every lamp having one is what no target affords. So the
game says which.

## Decisions

### 1. A call beside the lights, not a field of `LocalLight`

```rust
let torch = LocalLight::point(pos, color, 7.0).with_intensity(3.0);
r.set_linear_light(Some(&linear));
r.set_local_lights(&[torch, fill]);
r.set_light_shadows(&[LightShadow::of(&torch).with_strength(0.7)]);
```

`Renderer::set_light_shadows(&[LightShadow])` is cleared at `begin_frame` and comes before the
draws that cast. `LocalLight` keeps its size: the consoles hold eight of them in every light list.

A `LightShadow` names its light by place, reach and kind. A light's index changes with the list a
draw uses; its place doesn't, and a flicker of its color or intensity is no new light. Each has
its own `strength` (0 to 1, in linear light), `bias`, `softness` and `near` (nothing casts nearer:
a bulb in its shade).

`Caps::max_shadowed_lights` is 2 on the PC's native profile and the Web, 0 elsewhere. The first
marks that would show are taken: a mark of a lamp that is in no draw's list, or the same one twice,
takes no place, so a game may mark every lamp of a room and filter the list per object. Two are two
a frame, not a scene. Without `set_linear_light` there is none: the base tier's shadow darkens the
finished frame, and a lamp's can't be told apart there. The cap says what the target can do: it
stays 2 with the preset's shadows `Off` or without the linear light, when nothing is drawn.

### 2. Six faces, or one

A point light has six square faces along the world's axes, each a layer of one depth array. A
spot whose half-angle is at most 60 degrees has one, fitted to its cone; a wider one takes the six.
A face is 256, 512 or 1024 texels a side by the quality preset (Low, Medium, High), filtered as
the sun's map is (2, 3 or 4 compares a side, each bilinear, spread by `softness`). `Off` turns
them off.

A cube map would hide the seams, but its compare has no offsets, so a soft edge would need
directions of its own. Instead each face is a little wider than its share (12 texels a side):
whatever a pixel reads stays on the face the pixel is on.

On WebGL2 the array has one layer to spare. wgpu's GL backend guesses a texture's kind from its size,
and takes a square one with a multiple of six layers for a cube: read as an array it gives 0, a shadow
over all the lamp lights. The browsers' `lamp shadow` step found it, by the frame where nothing blocks.

### 3. A point steps off its surface by what the filter needs

A flat surface must not shadow itself. The farthest texel the filter reads is `R` texels away
(`(taps − 1) / 2 · spacing + 1`, on the diagonal). On a plane whose normal makes an angle `θ` with
the face's axis, moving the point `R · texel · sin θ` along its normal clears all of them, whatever
the distance: with `z` the depth, `c` the lamp's distance to the plane and `Δ` the offset on the
face, `(c − h)/|n·ρ| ≤ c/(|n·ρ| + |Δ| sin θ)` holds from `h = z |Δ| sin θ` on. So a surface facing
the lamp isn't moved, and the map needs no slope bias. A texel of depth is left on top for the
rounding and for normals that aren't the triangle's; `bias` adds to it.

`trino_core::lamp_shadow::LampMap` is the reference: 4000 random planes are fully lit, and fully
dark behind a sheet (`crates/core/tests/lamp_shadow.rs`).

### 4. A face is drawn when what it shows changed

A lamp in a room lights the same walls for minutes. Each face keeps what it was drawn from, bit for bit:
its matrix, `near` and reach and, for each caster whose sphere it sees, the mesh, how many times that
mesh was written, the matrix and the posed joints. A caster that a texture cuts (ADR 0085) adds, for
each part, the texture and how many times its pixels were written, how it is sampled, the cutoff and the
scroll; a solid one doesn't, so painting its texture draws no face. The same again: the face is kept. A
walking character redraws the faces it crosses, a moved lamp all of its own. The order of the draws is
no change: the casters are compared sorted.

A mesh drawn by `draw_mesh` casts by the copy of its triangles the sun's map keeps too (ADR 0042 §5).
That copy is compared with the slot's last one, with the texture coordinates of one that is cut, so a
mesh the game writes again as it was redraws nothing. A pose given as matrices (ADR 0078) is compared as
any other.

It compares the data, not a hash: a collision would be a wrong shadow nobody could explain.

### 5. The casters are the sun's

`ModelParams::shadow` `Mesh` or `Auto` casts, with or without `set_shadows`. The same surfaces
receive (opaque, on the screen, without `NO_SHADOW_RECEIVE`). The shadow scales the lamp's
diffuse and highlight alike, before they are added.

### 6. Nothing for who doesn't ask

The code is in modules and pipelines of its own (`linear::lamps_on`), built by the first frame
with a marked lamp some draw has. The others compile what they compiled before, and draw the same
bytes. A game under the linear light that marks nothing still carries a uniform of 128 bytes, a
texture of one texel and two entries in the bind group, which no shader of its reads.

### 7. Ask for the pipelines at the load

`PrecompileRequest::EVERYTHING` leaves the linear tier out: it can't know which of its modules a
game draws with. The game says so, at the load:

```rust
let passes = LinearPasses::of(&light).with_lamp_shadows();
r.precompile(&PrecompileRequest::EVERYTHING.with_linear(passes));
```

Without it the first marked frame builds them: 480 to 1020 ms of CPU over three runs of
`first_frame_cost` on the machine below, busy with other work, with Mesa's shader cache off. After
it that frame takes 0.9 ms. The twins of a scene that blends in linear light
(ADR 0068) are still built by their first frame.

## Measured

On an AMD RX 7800 XT (Vulkan, RADV), a room with 205 casters, one marked point light at the default
softness, 512 texels a face, High. Paired blocks of 60 frames at 8K, the pixel cost divided by 16:

| | per 1080p frame |
|---|---|
| no mark | 0 (the same modules, and the same picture byte for byte) |
| map kept | +0.11 ms |
| its six faces drawn again every frame | +0.5 ms more, whatever the picture's size |

**Not measured on an integrated GPU**: the machine had none. `lamp_shadow_cost_at_1080p` prints the
adapter and the three numbers; run it there with `TRINO_POWER=low`.

Against a ray caster over the same boxes, with the core's `LampMap` as the filter: worst pixel
1/255 on both T&L paths, away from the maps' own ties.

## Left out

- **More than two.** Each is a map more to filter per pixel; the array has room by a constant.
- **Scenes and the Inspector.** Scenes have no light component yet (#176, item 1); the mark goes
  in with it.
- **Render targets**, which have no sun's shadow either.
- **Translucent casters**, and cut-out ones drawn without `set_alpha_cutoff`, cast their whole
  triangles, as on the sun's map: a leaf that is transparent all over still casts a full shadow. Ask
  for a cutoff (ADR 0085 §2: the shadow gets the texture's holes), leave `ModelParams::shadow` at
  `None` on them, or cast from a mesh cut to the shape. The hull of an outline takes `None` too.
