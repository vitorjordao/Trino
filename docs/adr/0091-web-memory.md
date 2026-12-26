# ADR 0091: the memory a page holds

Status: accepted (December 2026). Issue #287. No format change.

## Context

A phone's browser gives a page far less memory than a PC, and does not say how much. A big game's page
stopped there with an empty canvas and nothing in the log. The causes, one by one:

- WebGL2 tells a refused allocation only to who asks (`getError`), and wgpu never asks. The texture
  stays without storage, every pass that draws into it fails, and the page looks frozen.
- Every static mesh went to the GPU as it was loaded, seen or not, and a second copy stayed on the CPU.
- A downloaded group's bundle stayed in memory as long as the group did.
- A new size made its targets before the old ones went.
- Targets were there for passes that nobody ran.

## Decisions

### 1. The host asks, and has a smaller picture ready

The host asks once after it made targets, and once after each group's assets went up
(`WebHost`, in `runtime.rs`: `getError` on WebGL2, the device's out-of-memory error on WebGPU), never in a
frame that allocated nothing. After a refusal it lets go of every target, waits some animation frames
(a browser frees a GL object between two of its tasks, not inside one), and makes smaller ones, down a
fixed ladder (`platform-web/src/memory.rs::Ladder`): the 3D's own targets first, then the canvas; the
shadow maps shrink with either. The refused meshes and frame buffers are made again; the triangles
of the sun's still casters (ADR 0025 §14) are not, until another renderer takes over.

With no step left, the page gets `trino-loading` `failed` with `cause: "memory"`, a word it translates.

The gate is before anything draws: a frame between two sets of targets would draw into ones that are
gone. `sync_size` does not keep a size whose targets were refused. The frame that was refused runs on to
its end, so between a refusal and the smaller targets nothing makes any (`Guard::may_retarget`), and what
that frame uploads again counts as refused with the rest. A pack's load that hears of a refusal puts back
the packs that came as bytes before it too: the browser doesn't say whose texture it was.

### 2. A lost context is called one, and comes back

`webglcontextlost` stops the frames; `webglcontextrestored` makes a new renderer on the same canvas,
fills it and goes on with the game's state. What has to be uploaded again is read again: the pack and
the bundles through `fetch` with `cache: "force-cache"`, so from the browser's HTTP cache when it kept
them and from the server when it did not. No copy stays in the page for that day, except of a pack
the page handed over as bytes (`load_pack_bytes`), which has no address to ask again. An address whose pack did not load is not kept. Ten seconds without
the event, or three losses in a row, and the page is told `cause: "context-lost"`. The ten seconds are
the page's own frames: a hidden tab, whose frames stop, does not use them up.

**A loss is counted where it is heard, not where a frame sees it.** The browser may send both events
between two frames. `isContextLost()` is then false in the next one, and every texture is gone all the
same. The page's listeners count the losses (`memory.rs::Losses`); the frame compares.

**The new renderer takes the old one's settings over** (`PcRenderer::take_over`). A game sets some of
them once, at its start, and nobody would set them again:

- the game's: surface layers and liquids by the ids it holds, sky tables, camera, light, clear color,
  texture filter, `set_dynamic_mesh_limit`, meshes, fonts, texture formats, and every
  `PrecompileRequest` it made (built again in the background);
- the host's and the player's: strict mode, hardware tier, looks and views, the color-vision filter,
  stereo view and slider, safe area and window insets, T&L path and threads, mipmaps, BC, the quality in
  force with its dynamic resolution, `MemoryPolicy`, how small the pictures had become;
- counters and what the last frame measured, so a report has no hole in it.

The function takes the old renderer apart field by field, with no `..`: a field added to `PcRenderer`
does not compile until somebody decides about it. What does not come over is what the lost GPU held.
Textures and LUTs are read again by the host. A runtime texture says it is not held
(`texture_version` is `None`), so the next `write_texture` sends it. **A render target's picture is gone
until the game draws it again**, and nothing tells a game that drew it once.

Before the game draws, the new renderer is asked §1's question too, as many times as it takes: a page
loses its context most often because there was no room.

### 3. A mesh goes up with its first draw

`MemoryPolicy::SAVE` (the Web) uploads a mesh when a draw inside the view first needs it, in that same
frame: nothing is ever missing from a picture. `KEEP` (the PC) uploads at the load, as always.

A frame that shows many new meshes is longer. There are two ways out, both the game's choice:
`trino_core::preload_model(r, model)` behind a loading screen, and `WebConfig::mesh_upload_budget`, the
most bytes a frame sends; a mesh over it is *not drawn* until a later frame has room, which is why it is
off by default. At least one goes up each frame, so a mesh bigger than the budget still arrives.
`mesh_burst` in the `TRINO_VRAM` line is the longest such frame so far.

### 4. The page's own copy of a mesh can go

Once the GPU holds a mesh, its vertices, weights and triangles on the CPU have readers left only in some
games: a shadow (mapped, planar or a lamp's), a draw that the GPU path refuses, `inspect_model`.
`WebConfig::release_meshes` lets go of a copy that nobody read for 120 frames, after the GPU was asked
and had room. What decides a draw stays (bounds, skeleton, clips, submeshes, markers, joint boxes):
`Mesh::without_vertices`.

A reader that comes later goes without: no shadow, no draw, `false`, until the host has read the bytes
again (§2's way); from then on that copy stays. That is a picture with something missing for a moment,
so **it is off by default** and a game turns it on when it knows its readers. Collision does not count:
it reads its own `TCOL` blobs.

### 5. A bundle lives until its group is up

The bundle's bytes go when its last asset is uploaded or copied out. What a game reads later
(`group_blob`) is a copy of that blob alone. The download goes into one buffer of the size the server
names, not a list of chunks and then their sum.
A page that must load a level again without a network says `WebConfig::keep_bundles`.

### 6. No target without a user

- The N64 filter's picture (`trino-vi`) is made for the console profiles alone.
- The water's copy of the depth is one texel until water reads it, and again after 600 frames without.
  On the PC (`KEEP`) it stays once made.
- A game's render target stays: `trino_core::target` promises its picture until it is drawn again, and
  a mirror behind a door may be shown a minute later. A game that draws every target it shows in the
  same frame sets `WebConfig::idle_targets = Some(600)`: one that nobody drew or showed for that many
  frames goes, and `begin_target` makes it again.

### 7. Measured, and held

`PcRenderer::video_memory` counts what the renderer holds by kind, the passes parked for the other
scene precision (ADR 0090) and the sky tables (ADR 0089) included; `video_memory_peak` is the most so
far, taken where something is made and not only at a frame's end (old and new targets side by side);
the page logs them as `TRINO_VRAM` and keeps them in `__trino.info.vram`. `tools/web-test/memory.mjs`
counts the same from outside, by wrapping the browser's own calls, and refuses past a limit as a driver
does. `run.mjs` runs it with a ceiling.

At 1280×720, High, WebGL2, the peak asked of the browser, before and after:

| Page | Before | After |
|---|---|---|
| castle64 | 26.8 MB | 24.3 MB |
| showcase | 11.6 MB | 8.4 MB |
| solid-eleven | 30.5 MB | 26.4 MB |

These games are small: their targets weigh most. The gain grows with what a level loads and does not
show.

## Not done

- 16-bit indices and a smaller vertex for static meshes: a triangle still takes 168 bytes on the GPU.
- WebKit runs the self-test but not the memory check.
