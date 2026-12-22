# ADR 0058: Ribbons: lines, trails and ropes over dynamic meshes

Status: accepted (December 2026). Implemented in `trino-core` (`ribbon`: `RibbonWriter`,
`RibbonStyle`, `Alignment`, `UvMode`, `RibbonError`, the `Strand` trait, `Trail`/`TrailConfig`/
`Along`, `Rope`/`RopeConfig`), checked by `crates/core/tests/ribbon.rs` and
`crates/platform-pc/tests/ribbon.rs` (three goldens). GitHub #192.

## Context

A game that draws a sword swipe, a comet tail, a grappling rope or a laser has a polyline in
space and wants a strip of quads along it: a width that changes along its length, a color
that fades, the flat side turned to the camera, round corners and ends. A Unity game gets
that from `LineRenderer` (points, width curve, gradient, alignment, corner and cap
vertices), `TrailRenderer` (a lifetime, a minimum distance between vertices, `emitting`,
`Clear`) and a script that moves the points of a line every frame (a rope). The engine had
the surface they draw into (`DynamicMesh`, ADR 0042) and nothing that builds it: each game
would write its own side vectors, its own corner joins and its own ring buffer of points.

## Decisions

### 1. A writer over the game's slices; no renderer call

`RibbonWriter::new(&mut [DynVertex], &mut [u16])` appends strands to buffers the game owns
and hands back a `DynamicMesh` that borrows them (`mesh()`), for the existing `draw_mesh`. No
new `Renderer` method, no ABI change, nothing in the backends: the same pixels as any
dynamic mesh, on both PC T&L paths, with translucency, fog and light. The core has no
allocator, so the buffers are the game's (arrays, or a `Vec` filled once): a ribbon rewritten
every frame allocates nothing (`crates/platform-pc/tests/ribbon.rs::a_trail_rewritten_every_frame_takes_no_new_buffer_once_it_is_full`
holds the GPU side to it: no new buffer, no growth of the resident bytes).
Several strands append to one writer and share one draw call (the renderer has 256 slots a
frame, ADR 0042 §2).

### 2. A strand is anything with points

`trait Strand { len, point, param }`, implemented for `&[Vec3]` (a line), `Trail<N>` and
`Rope<N>`; a game implements it for its own chain. `param(i)` names where point `i` sits
for the width curve and the gradient (0 to 1); by default it is the fraction of the length.
The writer takes `&dyn Strand`, so there is one copy of the geometry code however many types
feed it (code is RAM on the N64, and a game links what it calls).

### 3. The frame of a segment, and the three alignments

A segment has a direction `d`, a face `f` (what the flat side looks toward) and a side
`s = f x d`, so that `left = point + s * half_width`; the quad `(left, right, next left)`
winds so that its front faces `f` (the engine's winding: a triangle's cross product points to
the front, as `smooth_normals` assumes). `Alignment::View { eye }` takes `f` toward the eye
from the segment's middle (a line seen from the side still shows its width),
`ViewDirection { forward }` takes `-forward` for every segment (an orthographic or 2.5D
camera), and `Local { normal }` takes the normal (a ribbon lying on the floor). Positions
and the eye are in the space the mesh is drawn in; the simple rule is to build in world
space and draw with the identity. A segment with no length takes the previous frame; one seen
exactly end-on keeps the previous side (or invents one across `d`); NaN anywhere refuses the
strand (`RibbonError::NonFinite`) before a byte is written.

### 4. Corners: a miter, or an arc

With `corner_vertices == 0` a corner is one pair of vertices along the bisector of the two
sides, lengthened by `1 / cos(half the turn)` to keep the full width and cut at
`miter_limit` (default 4, at least 1). A turn sharper than the limit gets thinner rather than
spiking, and a turn near 180 degrees folds its quad over (back-face culling hides part of it
on a one-sided draw): round those. With `corner_vertices = k > 0` the corner is `k + 2` pairs:
the outer side sweeps an arc from one segment's side to the next's, the inner side stays on
the miter point, and the triangles keep facing front for any turn, a U-turn included.
Unity's `numCornerVertices` is the same idea. The inner side does not overlap itself, so a
translucent ribbon has no darker patch inside a bend. Turns under a milliradian are straight
joins.

### 5. Ends: flat or a quarter circle in `cap_vertices` pairs

`cap_vertices = k` adds `k` pairs at each end, a quarter turn from the full width to a tip
half a width beyond the end point, the last pair collapsed to that point (two equal
vertices, a zero-area triangle). V runs across the whole ribbon (0 on the `+s` side, 1 on the other), 0.5 at
a tip; U stays the end's.

### 6. Sizes are checked at the worst case, before writing

A strand of `n` points writes at most `RibbonStyle::max_counts(n)`: `2 * pairs` vertices and
`6 * (pairs - 1)` indices, with `pairs = n + (n - 2) * (corner_vertices + 1) + 2 *
cap_vertices` (the corner term only when `corner_vertices > 0`). The writer checks that
against the slices and against `with_max_vertices(Caps::max_dynamic_vertices)` first
and refuses with `TooManyVertices`/`TooManyIndices` leaving itself unchanged, so whether a
strand fits never depends on how it bends and a refusal never leaves half a ribbon. (The
exact count is smaller for a gentle curve; the buffers are sized for the worst.)

### 7. `Trail<N>`: points kept for a lifetime

`Trail::update(dt, position)` once a frame: ages every kept point, drops those at or past
`lifetime`, then follows `position`: while `emitting`, the point is kept when it is
`min_vertex_distance` from the newest kept one (the first is kept at once; `0` keeps every
update), the oldest dropping when all `N` are in use. The strand runs newest first
(parameter 0 = the live position, which is a point of the ribbon while emitting and not
already the newest kept one, so the head follows the object smoothly between kept points) to
the oldest. `Along::Length` (default) reads the curve and gradient at the fraction of the
trail's length, so a trail that stops shrinks and keeps its gradient over what is left; `Along::Age` reads the fraction of the lifetime
each point has lived, so the gradient's end is reached exactly as a point expires.
`emitting = false` stops new points and the live head, and the trail runs out. `clear()`
forgets everything. **Not done:** a trail does not break by itself when `emitting` turns back
on (a line joins the old tail to the new position) or when the object teleports: call
`clear()`. `dt <= 0`/NaN ages nothing and a non-finite position is ignored.

### 8. `Rope<N>`: Verlet with a length constraint

`N` points, `N - 1` segments of one length, integrated by position Verlet under a gravity
(an acceleration) with a damping per second, then relaxed `iterations` times to the segment
length (forward and backward sweeps; a pinned point has weight 0). `step(dt, gravity,
start, end)`: `Some` pins that end to the point the game moves, `None` leaves it hanging. Ends
pulled farther apart than the rope is long make it a straight line (the pins win, the
segments stretch evenly). Only `+ - * /` and the core's accurate `sqrt`: the same bits on every
target for the same inputs; step it from `FixedStep` for the same bits at any frame rate.
There is no collision (move the points after `step`), no bending stiffness and no sub-steps.

### 9. Tiers

The geometry is plain `f32` arithmetic and builds on every target; what a target draws is
`Caps::max_dynamic_vertices` (ADR 0042 §4): 65 536 on the PC and the Web, 0 on the N64 and
the 3DS, where `draw_mesh` draws nothing. A writer limited to a console's caps refuses every
strand with `TooManyVertices { max: 0 }`, so a game finds out where it asks rather than
building a mesh nobody draws (`the_vertex_count_stays_inside_what_each_target_takes`). A
game that wants a console trail draws billboards from the trail's points. A console path for
dynamic meshes is the follow-up ADR 0042 names; ribbons will ride on it.

The `ribbon` self-test step (castle64) hashes the vertices and indices of a line, a trail and a
rope (`RIBBON_HASH`, **recorded on the PC**, 148 vertices) and has the writer meet the target's
caps; it runs on the PC, the Web and the 3DS and is **left out of the N64 ROM**: the writer is
code the base console's heap has no room for (ADR 0052 › Consequences), and the N64 draws no
dynamic meshes. The browsers (`cargo xtask test web`) and Azahar (`cargo xtask test 3ds`, the
CI run of this change: 148 vertices, `hash=0x2c3340accc68da73`, `drawable=false`, on the old and
the New 3DS) reproduce the PC's hash; the N64 has no result because it does not run the step, and its ROM carries not even the step's log line (the 4 MB tier's heap has a few hundred bytes of margin, and a first version that logged "left out" tipped it over).

The base N64's heap is a cliff: adding the module to `trino-core` changed no byte of the N64's
code that uses it (nothing calls it there) but re-cut Thin-LTO, and the image grew 176 bytes
(`math3d::sqrt`, `anim::ik::solve` inlined differently). That moved the base console's free top
block before the self-test's palette meshes to 51 208 bytes, and their 10 KB allocation failed
(`TRINO_PANIC: memory allocation of 10168 bytes failed`), as the audio's and the surface layers'
code (ADR 0047) did before it. The base memo went 568 → 536 slots (`MEMO_SLOTS_BASE`), the same
lever those used.

## Out of scope

- **A closed loop** (Unity's `loop`): repeat the first point at the end and round the join.
- **Per-segment UV modes** (`DistributePerSegment`, `RepeatPerSegment`): `Stretch` and
  `Tile(len)` cover a texture along a line; a game wanting more writes `u` itself.
- **Shadows and `shadowBias`**: a ribbon casts none; it is a one-sided translucent strip.
- **Texture animation** (scrolling a ribbon's texture): the UVs are the game's per frame.
- **Bevel joins** for turns past the miter limit: the miter is cut thinner instead.

## Consequences

- `RibbonStyle` is `Copy` and `const`-friendly like `Curve` and `Gradient` (ADR 0052 §5), so a
  look is data: `RibbonStyle::new(alignment)` is one unit wide, opaque white, flat ends.
- The goldens (`tests/golden/pc/ribbon_{trail,rope,line}.png`) are drawn with back faces
  culled, so a wrong winding or normal empties them; each is also held to the CPU T&L path
  by the oracle (`tnl_oracle::compare`).
- Vertices are 36 bytes (`DynVertex`): a 64-point trail with round ends and one corner
  vertex is at most 2 * (64 + 62 * 2 + 2 * 4) = 392 vertices, 14 KB.
