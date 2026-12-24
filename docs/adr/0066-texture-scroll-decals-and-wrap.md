# ADR 0066: Scrolling textures, decals and clamped textures

Status: accepted (December 2026). Issue #186, second part (the first is
[ADR 0065](0065-emissive-strength-and-metal.md)). Adds `uv_scroll` and `flags` to
`ModelParams` and `uv_scroll`, `decal` and `wrap` to `*.material.ron`. No format version
changes.

## Context

Three things a game's materials need on every target, none of which needs a shader:

- a texture that moves (a conveyor, a waterfall sheet, an energy field): only water moved;
- a mark in the very plane of a surface (a skid mark, a poster): it fought the surface, and the
  way out was to lift it by centimeters or shrink the world (BACKLOG P1 #5);
- a picture that fills its quad: past its edge the texture repeated, so filtering drew a line of
  the opposite edge.

## Decisions

### 1. Five bytes a draw

- `uv_scroll: UvScroll([i16; 2])`: repeats per second in 1/1024, up to ±32.
- `flags: DrawFlags(u8)`: `DECAL`, `CLAMP`; six bits are free.

`ModelParams` goes from 140 to 144 bytes (`f32` rates would have made it 148);
`SceneNode` (400) and `Entity` (352) stay, their padding took it (`crates/core/tests/props.rs`).

### 2. Scroll: one integer offset

`UvScroll::offset(time)` gives what the scroll has added, in 1/65536 of a repeat with the whole
repeats dropped. Every path adds **that number**: it is integer arithmetic, so the paths cannot
differ by rounding, and it does not lose steps as the clock grows (an `f32` of seconds times a
rate does after some hours). The clock is the water's: the `time` of `Renderer::set_water`,
cleared at `begin_frame`. One clock, set by the game, is what keeps a replay and a capture the
same frame; a game with no water passes `set_water(time, &[])`.

- **CPU T&L (every target):** `surface::place` adds it to the triangles.
- **PC GPU T&L:** two 16-bit halves in unused bits of the instance, added in the vertex shader.
  The instance does not grow.
- **N64, RSP path:** the textured overlay already adds an offset to S and T; it takes this one, in
  1/32 of a texel. S and T hold ±1024 texels, so a mesh whose UVs already use nearly all of them
  has less than one repeat of room: keep a scrolling texture's UVs small.
- **3DS:** every textured mesh is the CPU T&L's there, scrolling or not.

This is not the literal "tile shift on the N64, texture matrix on the 3DS" of the issue: the
same picture, through terms the two backends already had.

The offset belongs to the whole draw. A `materials` entry of a submesh cannot scroll by itself:
that would put four bytes in each of eight surfaces of a 20-byte record. `scene check` says so.
Water ignores it: it has `flow_speed`.

### 3. Decal: depth steps, plus the triangle's slope

A decal is drawn closer to the camera by:

1. **the steps a shadow is** (`shadow_z`, ADR 0025): a few of the target's own depth steps at
   that depth, the RDP's compressed z included;
2. **what a vertex's depth is rounded by** before it is interpolated: the RDP takes 15 bits;
3. **the slope**: a rasterizer rounds a vertex's position (a quarter of a line on the RDP, 1/16
   of a pixel on the PICA200, 1/256 on a PC GPU), and on a surface seen at a low angle a fraction
   of a pixel is many steps of depth. The two surfaces have different vertices, so they round
   differently. The shift grows by the triangle's depth change over that rounding, up to 64
   steps.

Without the third term every target lost pixels at grazing angles, the PC's float depth
included. With it, `crates/core/tests/scroll_decal_wrap.rs` loses **none** at 1, 10 and 50 m, on a
floor and a wall, at two heights, on each target's rounding and depth step; without the flag the
same frames lose from a fifth to more than half of the mark.

**`Z_MODE_DECAL` is not used.** The issue suggests it, and the RDP does have it. It passes where
the two depths differ by less than the pixels' own `dz`. That needs the mark's `dz` and the
floor's to be right at once; it draws nothing where the surface under it is missing or behind;
and it could not be shown correct here, without a console or an emulator. The shift is the
mechanism the N64's blob shadows already use, it runs in the same test on every target, and the
frame of the PC's N64 profile is the prediction it always is. The RDP's mode stays open as an
optimization for the RSP path.

A decal therefore leaves the RSP (`RspReject::Decal`) and the PICA200 (`GpuReject::Decal`). It is
two triangles most of the time. On the PC the GPU T&L keeps it.

**What it gives up:** something thinner than the shift, standing in front of the decal, is
covered by it. The tests hold an object in front visible from these distances:

| Camera at | N64 | 3DS | PC, Web |
|---|---|---|---|
| 1 m | 5 cm | 2 cm | 2 cm |
| 10 m | 80 cm | 5 cm | 2 cm |
| 50 m | 16 m | 40 cm | 20 cm |

The N64's column is its 16-bit z: with a near plane of 5 cm, two depth steps at 50 m are meters.
A world drawn at a smaller scale (BACKLOG P1 #5) helps there as it always did.

### 4. Wrap: a property of the draw

`wrap: Clamp` in a material, `DrawFlags::CLAMP` in code. The issue names it per sprite; it is per
draw because the same texture is a tile on a wall and a picture on a poster, because `ModelParams`
is what every backend already switches on, and because a sprite's key would need a new field in
each platform's baked sprite. The **2D** draws always clamped. The detail layer goes on tiling.

- **PC and Web:** a clamping sampler, or the texel fetch of the console looks.
- **N64:** the tile clamps instead of repeating, as a billboard's does, without its cut-out. **3DS:** `GPU_CLAMP_TO_EDGE`.
- Billboards and glyphs already clamped with a cut-out; `TexWrap` names the three cases, and
  `TexBind` keeps its size.

### 5. Formats

- **Material file:** `uv_scroll: (0.0, 0.5)`, `decal: true`, `wrap: Clamp`, not written at the
  defaults. A rate past ±32 or not finite, and any of them on water, are problems of the file.
- **TSCN:** three free bits of the node's flags; the rates take the first word of the water block,
  which a node without water leaves at zero. A submesh surface has two free flag bits. A scene
  without the fields bakes the same bytes.
- **Unity import:** a texture clamped on both axes gives `wrap: Clamp`. One clamped on a single
  axis stays repeating.

## Consequences

- A new draw path must do three things: add `UvScroll::offset`, move a decal (`surface::place` does
  both for a CPU path) and honour `TexBind::wrap`.
- A scrolled or flagged draw is never memoized on the N64 (`MemoKey`).
