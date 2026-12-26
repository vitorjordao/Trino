# ADR 0086: textures a game writes while it runs

Status: accepted (December 2026). Issue #222 (item 1). No format change: two fields in `Caps`, two in
`FrameStats`, three `Renderer` methods with defaults.

## Context

Every texture came from the bake. A game that paints one (a canvas, a player's emblem, a minimap, a
picture downloaded or opened from a file) had render targets, which draw with the engine's own
primitives, and nothing for pixels of its own. Hosts can call `PcRenderer::upload_sprite`; a game sees
only `Renderer`.

## Decisions

### 1. One call, made every frame

`Renderer::write_texture(sprite, &TextureImage, version)` creates, replaces and resizes. The handle is
a `SpriteId` the game names, `SpriteId::from_path("runtime/canvas")`, like a render target's: it is
known before the first write, and it goes wherever a `SpriteId` does, in 2D and 3D, because the
renderer keeps it as a sprite.

The version is the game's number for the pixels. With the one the texture has, at the same size,
nothing is read, compared or uploaded. So the code is one call before the draws, with no "is it up
yet" beside it, and that call also fills a renderer that was made anew. `texture_version` is for
pixels that cost something to make.

### 2. A frame shows one picture of a texture

The last one written before `end_frame`, in every draw of the frame, those made before the write
included. The GPU takes a frame in one submission after the uploads, and a picture per draw would
need a copy per write. A render target is a submission of its own, at `end_target`: it has what was
written by then. How a draw blends (opaque, cut or blended, from the pixels' alpha) is decided when it
is made: write before drawing.

### 3. A destroy waits for the frame

`destroy_texture` frees once the frame is drawn, so a draw already made never loses its texture, and
one made after the call in the same frame has it too. Written again before that, it stays. A baked
sprite is not the game's to free: `false`.

### 4. Ceilings and refusals

`Caps::max_runtime_textures` held at a time (256 on the PC, 128 on the Web) and
`Caps::max_runtime_texels` in all (16 Mi, 64 MB; 8 Mi on the Web). A write returns `Uploaded`,
`Unchanged` or the reason it did nothing: `Unsupported`, `Size`, `Pixels`, `Count`, `Memory`, `Taken`,
`DeviceLost`. The texture keeps the picture it had. The room of a destroyed one comes back with the
next frame, so what is held never passes the ceiling.

A handle that is a baked sprite's or a render target's is `Taken`; a target won't begin over a game's
texture; an asset loaded under a game's handle takes it over, as assets win everywhere.

### 5. `FrameStats::{texture_uploads, texture_upload_bytes}`

What was sent since the frame before, writes made between two frames included. 0 while every version
stands: a number a test or a budget can hold.

### 6. A lost device

wgpu says when the device is gone (a driver reset, a GPU unplugged). The renderer then refuses with
`DeviceLost` instead of calling a picture uploaded. The engine doesn't make a new renderer by itself
yet; whoever does gets every texture back by the game's next call, because the versions are the
renderer's and the pixels the game's. No copy of the pixels is kept for it.

The refusal doesn't come in two places: a device shared with another program (the editor's) keeps its
owner's callback, and wgpu 29 doesn't watch a WebGL2 canvas for `webglcontextlost`.

### 7. Where

The PC's native profile and the Web. The N64 and the 3DS convert textures in the bake, to formats and
layouts the hardware samples; doing it in the frame would cost what neither has. They refuse, by the
trait's default: no code in either backend. The PC's console profiles refuse too.

## Consequences

- A write reads the pixels once for their alpha and copies them. Median of 120 frames, 1080p, release,
  on an integrated GPU (AMD Renoir):

  | Texture | The call, new version | The whole frame, against an unchanged one | The call, unchanged |
  |---|---|---|---|
  | 256² (256 KB) | 0.07 ms | +0.2 ms | under 0.001 ms |
  | 512² (1 MB) | 0.22 ms | +0.6 ms | under 0.001 ms |
  | 1024² (4 MB) | 0.93 ms | +2.3 ms | under 0.001 ms |
  | 2048² (16 MB) | 3.5 ms | +7.2 ms | under 0.001 ms |

  A 1024² canvas painted every frame is a seventh of a 60 fps frame there: write when it changed.
- The same size again is written into the same texture; another size makes a new one, and the bind
  groups that had the old are made again.
- No mipmaps: a texture drawn small in 3D shimmers. Write it near the size it is seen at.

## Rejected

- **Handles given out by a `create` call.** A game would keep and pass them, and lose them with the
  renderer. Names cost nothing and are how sprites and targets already work.
- **Comparing or hashing the pixels.** It reads all of them every frame to learn what the game knows.
- **A copy of the pixels in the renderer** to restore after a loss: twice the memory for a case the
  next call covers.
- **Writing a part of a texture.** Useful for a big canvas; left out until something needs it.
