# ADR 0054: `Camera3` roll, a configurable near plane and `world_to_screen`

Status: accepted (December 2026). Issue #193. No format changes: `Camera3` is a runtime
struct (scene RON and TSCN keep their camera of eye, target and field of view). The number
of this ADR may change if another PR takes it first.

## Context

`Camera3` was `eye`, `target` and `fov_y`. Three things every game that brings its own
camera asks for were missing:

1. **Roll.** `Camera3::view` always looked with +Y up. A camera that banks along a curved
   track, or a hit that tilts the picture, had no way to say so.
2. **A near plane.** It was the constant `NEAR = 0.05` of `render3d`, read in about thirty
   places: the T&L's clips and culls, the z-buffer value `1 - NEAR / z`, the RSP and GPU
   eligibility rules, the shaders' uniforms, the planar shadows, the outline and the
   portal visibility.
3. **A way to put a HUD marker on a world point.** Every game wrote the projection by hand
   (and the planar shadows and the portal visibility each kept a copy).

## Decisions

### 1. `Camera3::up`, and `rolled`

```rust
pub struct Camera3 { pub eye: Vec3, pub target: Vec3, pub fov_y: f32, pub up: Vec3, pub near: f32 }
```

`up` is the world-space direction that is up on the picture; `view()` passes it to
`Mat34::look_at`, which already took one. The default is +Y, so the default view matrix is
the very matrix as before (`the_default_camera_is_what_it_was` compares the bits). A zero
`up` means +Y. An `up` parallel to the view direction has no meaning (it was already so for
a camera looking straight up with +Y) and is the caller's to avoid.

`Camera3::rolled(radians)` is the convenience for the common case: it banks the camera about
its view axis, on top of the roll it already has. A positive angle turns the camera clockwise
as its operator sees it (the up vector leans toward the right), so the world turns
counter-clockwise on the screen and the horizon **rises toward the right**. A 2 degree roll
is a 1.1 pixel step per 32 pixels of width (`a_two_degree_roll_tilts_the_horizon_two_degrees`
measures the angle on the projection).

Everything that derived a basis from the camera by itself now goes through the view matrix:
the audio `Listener` (a rolled camera hears to its right as it sees it, bit-identical when
level), the stereo `eye_camera` (the eye moves along the rolled camera's right and keeps its
`up` and `near`), the outline ring, the portal visibility. The hardware paths needed nothing:
the PC's and the web's GPU T&L, the 3DS's PICA200 and the N64's RSP overlay all take the view
matrix (through `gpu_screen_matrix` and `rsp::clip_matrix_mv`), so a roll shows on all four
targets without a backend line. The N64's memo of RSP commands already compared the whole
view rotation, so a roll invalidates it like any turn.

### 2. `Camera3::near`, held to what the depth buffers can order

`TnlContext` gained `near` (`Camera3::near_plane()`), and every read of the constant
became a read of the context: the clips and culls of the T&L (the plain copy, the lit copy,
rings, billboards), `ScreenTri::z = 1 - near / w`, the PC GPU's clip-space depth row, the 3DS's
`gpu_screen_matrix`, the shaders' `near` uniforms (ambient occlusion, atmosphere, the shadow
map and the water), the planar and blob shadows, the outline ring and the portal visibility.
`NEAR_PLANE` stays as the default and as what the RSP overlay bakes. With the default camera
every expression is the one it was: the PC and N64 goldens did not change.

The near plane is clamped to `Camera3::NEAR_MIN ..= NEAR_MAX` (0.025 ..= 1.0), and a NaN or a
non-positive value is the default. The limits are the depth buffers':

| | what changes with `near` | number |
|---|---|---|
| The z the engine writes is `1 - near / w`, so one step `s` of the buffer is `s w² / near` in depth. | A farther plane resolves finer **where the format has fixed steps**. | N64 (18-bit z, 2^-18 steps past about 6 m): at 100 m `Caps::depth_resolution` is 0.76 m under 0.05, 0.13 m under 0.3. PC (22-bit): 0.05 m under 0.05. |
| Close up, the N64's compressed z has a mantissa step: a fixed fraction of the depth. | The near plane does not matter. | `w / 2048`, 1 mm at 2 m, under either plane. |
| Below `near = 2^-18 · w`, the last step of the N64's z is wider than `1 - z`. | Everything beyond `near · 2^18` is one depth. | 13 107 m at 0.05, 2 621 m at 0.01. `NEAR_MIN` keeps it past `RSP_MAX_DEPTH` (6 000 m) and under 1.6 m at 100 m. |
| `NEAR_MAX`: past a meter the plane slices whole characters, and the RSP overlay holds `near · 0x7FFF` in a signed 16-bit lane. | | 1.0 |

### 3. The RSP overlay keeps its plane: a custom near takes the CPU T&L

The overlay computes the z-buffer value from `1 / depth` with the constant
`NEAR · 0x7FFF = 1638` in its `VIEW_OFFSET` (`rsp_trino.S`, one copy per overlay and per
paired path). A camera whose `near` is not `NEAR_PLANE` would give RSP geometry a different z
than CPU geometry, and the two would fight where they touch. So `rsp_band_check` rejects such
a camera first (`RspReject::CustomNear`, "custom near plane") and `rsp_eligible`,
`rsp_check`, the water check, the ring check and the pan memo all inherit it: **every draw
under that camera runs the CPU T&L**. That is what the issue asked to check, and it has a
price: a custom near plane is a PC, Web and 3DS feature, and on the N64 it works but costs the
RSP's speed (the `n64-performance` skill measures what the RSP saves a draw). The follow-up that removes the price is to
put the constant in the draw command; it needs the overlay rebuilt and measured in ares, so it
is not part of this change. A roll does not have this cost: the overlay's matrix already holds
the whole view.

### 4. `world_to_screen`

```rust
Camera3::world_to_screen(&self, p: Vec3, screen: Vec2) -> Option<Vec2>
Camera3::world_to_screen_visible(&self, p: Vec3, screen: Vec2) -> Option<Vec2>
TnlContext::world_to_screen(&self, p: Vec3) -> Option<Vec2>
```

A camera does not know the picture's size (the N64 is 320x240, the 3DS 400x240, the PC any),
so the caller passes it: `Caps::screen_width` and `screen_height`. The point is the one `tessellate` gives a vertex there, **bit for
bit**: the same `focal_length`, the same `center + v * (focal * (1 / z))` with Y flipped
(`world_to_screen_is_the_projection_the_tnl_gives_a_vertex` compares the three projected
corners of a triangle with the emitted `ScreenTri` for seven cameras, rolled, near-shifted and
off-axis). A stereo eye's `TnlContext::with_eye` shifts the center, and the context's method
follows it.

The cases:

| Point | Result |
|---|---|
| in front of the near plane, on the picture | `Some(p)` |
| in front of it, outside `0..screen` | `Some(p)` for `world_to_screen` (an arrow at the edge needs the direction); `None` for `world_to_screen_visible` |
| at or behind the near plane (behind the camera, or nearer than the plane) | `None`: nothing is drawn there, and the projection would mirror it |

The PC test (`crates/platform-pc/tests/camera.rs`) draws a card and probes the pixels one side
and the other of each projected corner on the GPU T&L, the CPU T&L and both console profiles;
the console self-test step `camera` does it on the N64 and the 3DS.

## What is not here

- `screen_to_world` and a ray through a screen point. The issue does not ask for them; the
  inverse of the context's projection is a few lines when a game needs it.
- A camera in the scene format. `up` and `near` are not authored fields: a scene's camera is
  eye, target and field of view, and a game that wants a roll sets it at run time. Adding them
  is an optional, defaulted field (no version bump) when an authoring tool needs them.
- `GAME_API_VERSION`: a core change already needs a restart of the hot-reload host.

## Verification

- `crates/core/tests/camera.rs` (14 tests): the default camera is bit-identical, the roll's
  angle and sign, `rolled` stacking, `world_to_screen`'s three cases, its equality with
  `tessellate`, the near plane's clip and z, the clamp, the N64 depth resolution numbers, the
  RSP's `CustomNear`, the GPU depth row, the PC sort depth, the stereo eye and the listener.
- `crates/platform-pc/tests/camera.rs`: pixels on four PC paths.
- `castle64::selftest::camera`: pixels on every target (`TRINO_STEP:camera`).
