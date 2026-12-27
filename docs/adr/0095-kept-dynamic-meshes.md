# ADR 0095 — Dynamic meshes the game keeps

- **Status:** accepted, implemented for the PC and the Web
- **Date:** 2026-12-26
- **Extends:** ADR 0042 (dynamic meshes)

## Context

`Renderer::draw_mesh` (ADR 0042) takes geometry the game wrote this frame: it checks every vertex,
builds the GPU's stream from them and sends it, every call. A ported game builds much of its scene
that way (walls, panels, signs put together at a level's start) and then never touches it again. It
paid for the whole of it every frame.

## Decision

### 1. The game says that it didn't change

```rust
let wall = DynamicMesh::new(&self.vertices, &self.indices).kept(self.id, self.version);
r.draw_mesh(&wall, &matrix, &params);
```

`DynamicMesh::kept(id, version)` names the mesh: `id` is any number of the game's, `version` another
number for other content. Under the version it was last drawn with it is not compared, nor sent
again. The renderer never compares bytes: that is the walk the call is there to avoid.

**The data must stay valid, and the same, for as long as the version is the same.** Most frames don't
look at it, but any frame may have to read it again: after the GPU's copy is gone, and at the first draw
that needs what the mesh has not left yet (mirrored, flat, a decal, a shadow, the CPU path). It is
checked then, and a mesh that can't be drawn is refused with `DropReason::Invalid`, as any other.

- **Versions don't start over with a level.** With the old counts, uvs and texture under an old version,
  what the renderer holds of the old mesh is drawn. Count on, or let go of every id first: an id let
  go of is free from that call on, in the same frame too.
- **Strict mode compares:** it keeps a digest of what each mesh was made from and says once, on stderr,
  that one came with other data under its version (`PcRenderer::kept_meshes_changed` counts them).

The call stays the one of every frame, with the data, as `write_texture`'s is (ADR 0086). So there
is no state for the game to rebuild: a renderer that lost what it held (a lost WebGL2 context, a
device without room, a mesh nobody drew for 600 frames) takes it from the next call.

- The matrix and the `ModelParams` belong to the draw: a mesh that moves, changes its tint or its
  texture through `ModelParams::texture` keeps its version. One id may be drawn many times a frame.
- Another count of vertices or indices, other UVs or another default texture is another mesh whatever
  the version says.
- An empty mesh lets go of its id: `DynamicMesh::new(&[], &[]).kept(id, 0)`. So do 600 frames without
  a draw, which are ten seconds only at 60 a second. A new id every frame holds 600 meshes.
- It is one of the frame's `set_dynamic_mesh_limit`, like any `draw_mesh`.

### 2. A field, not a method

Create, update and release calls on `Renderer` were the other shape. A field costs the consoles
nothing (no entry in the N64's table of methods), passes through every `Renderer` that wraps another
without a line of code there, and falls back by being ignored: the N64, the 3DS and the PC's console
profiles read `draw_mesh` as before.

### 3. What is held

- **GPU path:** the stream, in buffers of its own, marked with the *writing* it holds
  (`GpuMesh::rev`). A draw that finds another mark, or no stream, sends it. A mesh has up to three:
  vertices shared through indices, the same with the triangles rewound for a mirrored draw, and one
  vertex per corner for flat shading and decals (ADR 0042 §5, 0090 §7). Its first buffers are exactly
  its size; one that grows gets room to grow.
- **CPU path and shadows:** the TMDL blob, made the first time something reads vertices on the CPU. A
  kept mesh casts as a model does, so the shadow maps see that it stood still.
- **A mesh that changes every frame should not be kept:** `kept` with a new version each time costs
  more than the plain mesh, with a blob made every frame when it casts a shadow or its texture
  blends, and its shape worked out up to 4 096 triangles instead of 64.
- **Two versions of one id in a frame:** the frame's draws read the buffers after the last write, so
  the second version is drawn as an ordinary dynamic mesh that frame.
- **At most 16 384 meshes, and `MemoryPolicy::kept_meshes` bytes** of buffers and blobs together:
  256 MiB on the PC, 128 MiB in a page (16 384 meshes of 52 KB would be 860 MB). What doesn't fit, a
  mesh or one more stream of it, is sent with each draw as an ordinary dynamic mesh, and takes its
  place when others go. `PcRenderer::kept_mesh_bytes` says how much is held.
- They count in `PcRenderer::video_memory().meshes`, are dropped with every other mesh when the device
  refuses memory (ADR 0091), and do not go over to the renderer that takes a lost one's place: the
  game's next draw fills it. `WebConfig::release_meshes` leaves their blobs alone, for no file holds
  a second copy.
- After the first refusal that finds meshes held, they may take only half of what they took then,
  for as long as that renderer lasts: what filled the memory is not all put back. Never less than a
  32nd of the policy (8 MiB on the PC, 4 in a page): what little is held when a window's targets are
  refused is not what there was no room for.

## Consequences

- **The same bytes of picture** as the mesh sent every frame, on both T&L paths
  (`crates/platform-pc/tests/kept_mesh.rs`): lit, flat, glossy, decal, translucent, additive,
  textured, cut out, stretched, mirrored and water surfaces, under the sun's map, planar and lamp
  shadows, fog, linear light and MSAA.
- **What is sent is tested by count, not by time:** a mesh at rest is given rubbish (NaN, indices out
  of range) under its old version, and the frame must send no byte of it and look the same. (A game may
  not do that: a draw that has to read it is refused.)
- **Cost** (`still_mesh_cost`, release: 24 meshes of 784 vertices and 1 458 triangles, none of which
  changes; the CPU time of the drawing thread, on a machine shared with other work), per frame:

  | | bytes of meshes sent | the `draw_mesh` calls | the rest of the frame |
  |---|---|---|---|
  | sent every frame | 1 263 648 | 0.23 ms | 0.09 ms |
  | kept | 0 | 0.01 ms | 0.07 ms |
  | sent, sun shadow | 1 263 648 | 0.25 ms | 0.21 ms |
  | kept, sun shadow | 0 | 0.01 ms | 0.27 ms |
  | panes whose texture blends, sent | 0 | 0.41 ms | 3.03 ms |
  | the same panes, kept | 0 | 0.01 ms | 0.08 ms |

  With a shadow the map is still filled from the CPU, 1.26 MB of triangles a frame, and a kept mesh's
  come out of its blob: the calls get cheaper and that part dearer, 0.46 → 0.28 ms in all. The panes
  sent every frame are too big to be asked whether their order shows (ADR 0016 §15), so they stay on the
  CPU path with 10 MB of triangles a frame; kept, they are asked once and go to the GPU.
- **A game that changes the vertices and not the version sees the old mesh.** That is the price of not
  comparing them; the self-test's `kept meshes` step holds the renderer to it, and strict mode says so.
- A `DynamicMesh` literal that names every field needs `..DynamicMesh::new(vertices, indices)`.

## Not done

- Kept meshes drawn as instances of one another (`draw_model_instances` takes baked models).
- The consoles, which draw no dynamic mesh yet (ADR 0042 §4). A mesh with a name is what they would
  want: RSP copies and vertex buffers are made once.
