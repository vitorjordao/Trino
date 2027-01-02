# ADR 0124: Relief that breaks the outline: sharp edges cut and displaced by the bake

Status: accepted (January 2027, part of #381) for the baked strip (approach A of #368).
Screen-space displacement (D) is closed. A shell on the edges (C) came out closer to the
reference than the strip and is not built: see "The comparison with C and D".

## Context

Parallax and normal maps keep the polygon's outline: a stone wall's corner stays a straight line
and its shadow stays a straight shadow. The choices were geometry or nothing. Geometry over a
whole wall is too expensive, and it is wasted in the middle, which parallax covers. The outline
is read at edges: corners, wall tops, column sides.

## Decisions

### 1. The bake makes the strip

```toml
[models.wall_corner]
file = "models/wall_corner.glb"
relief_edges = { material = "materials/stone", width = 0.25, divisions = 6, angle = 40 }
```

The pipeline (`trino_asset_pipeline::relief`) cuts the sharp edges and moves them by the
material's height. It is mesh data: shadow maps, ambient occlusion, picking, decals cut later,
merging and foliage rules see it with no code of their own, on every target, in the same frame.
The strip itself changes no scene or prefab version and needs no shader; what a parallax on the
same model needs to know about it is a TMDL section and a march variant (§6).

A runtime path (tessellation, a shell, screen-space displacement) would have to be repeated by
every one of those readers. That is the argument for trying it after this one, not before.

### 2. The height is the surface's

- The picture is the material's `maps.height`, by the model's own UVs, wrapped or clamped as the
  material says, bilinear as the renderer reads it (red channel).
- The span is `Surface::height_span`: parallax's depth where it marches (ADR 0122), else the
  layers' `relief_mm`, else the maps'.
- `trino_core::surface_set::below_face(h, span) = (1 - h) · span`: height 1 is on the polygon,
  0.5 half the span under it. Displacement is **inward only**, so a model never leaves its
  box, its collision, or the space a kit part was placed in.

A material that has no height, no span or no such sprite fails the model's bake with the line to
write. A material with a normal map may still give `maps.relief_mm`: `scene check` reports it as
doing nothing only when no model's `relief_edges` uses that material.

### 3. Which edges, and what stays

- **Sharp:** a convex edge whose faces turn more than `angle` degrees. Inside corners are not
  read against anything and stay.
- **`lock = "borders"` (default):** open edges and the outline in the plane of a `snap.*`
  socket stay, and so does every point cut on them. This is the rule of `lods` (ADR 0132): an
  open edge is where the next kit part starts. An open edge gets no strip: cutting beside a
  joint that can't move would draw a groove along it.
- **`lock = "sockets"`:** only the sockets' outlines stay; other open edges move (a broken wall,
  a card, a ruin with no neighbors).
- A mesh with nothing to break fails the bake: a silent no-op would read as a working strip.

Two parts side by side meet: the joint's points do not move, and both parts cut it the same way
because they cut the same edges.

- A corner of one face lying on another's side (kit art has them) cuts that side there first, so
  the two faces share their edges: otherwise both would read as borders.
- A closed piece with no `snap.*` socket moves its ends in, and two of them side by side leave a
  groove. `model inspect` says so.

### 4. Cutting, welding, moving

- Positions are welded (0.1 mm), whatever the normals and UVs. Cutting bisects a triangle's
  longest edge, its neighbor's first when that one is longer, until the edges within `width` of
  a sharp edge are at most the diagonal of a cell of `width / divisions`. Every split cuts all the triangles of the edge,
  so there is never a point left on an edge.
- One move per welded point. The faces that meet there (grouped by `angle`) each ask to sink by
  the mean height of their own vertices, and the move is the least squares of those asks, so a
  box's corner goes back along both faces and a seam never opens. The move is held to twice the
  span.
- The vertices of a face near a sharp edge also go back across the face as far as the edge moved
  across itself, fading over half the width (three spans at least), or up to the edge across from
  them on a narrower face, where the two pulls add. The vertices of an edge go back along it the
  same way from its corners. Without it a relief deeper than a small triangle is long folds the
  face next to the corner over the other face. The texture is pressed a little there: the UVs stay.
- A face never sinks more than 0.4 of the way to the model's other side (a ray against the faces
  looking back), so the two sides of a board don't pass each other.
- Noisy heights at two edges can still turn a small triangle's back. The bake looks: the points of
  a triangle left with under a twentieth of its area on its face move half as far, and after four
  tries not at all. So no triangle of the strip faces against its face, whatever the height.
- The move fades with the distance from the sharp edge: whole within half the width, none at the
  width. The middle of a face is untouched, so the strip has no step against what parallax draws
  there. (This is the move inward. The move across a face, above, reaches three spans however
  narrow the strip: 0.18 m for a 60 mm relief.)
- Colors, UVs, slots, toon data, the `_LOD` mask, joints and blend weights are the mean of the
  two ends. Submeshes keep their ranges. Markers, collision (which is the file's) and the
  outline are unchanged.

### 5. Normals: the face's where the pixel tilts the light

On the PC and the Web a surface with a normal or a height map tilts the light per pixel by the
same slope the geometry now has (ADR 0121: counting both doubles it), so the vertices keep the
faces' normals. On the N64 and the 3DS, which draw no maps, the normals turn with the moved
faces, keeping what the author gave them (a smooth column stays smooth).

The issue asked for normals from the displaced surface everywhere. The maps are why not.

### 6. Parallax on the same model: the march takes what the strip did not

The shader's march starts on the face, and the strip's vertices are already under it. Marched
whole, the relief counts twice where the strip moved, and on the leaning triangles of the notches
the march tears the edge into slivers at grazing angles: its frame is the triangle's coordinates
laid on the vertices' normal, which shortens them there, and it steps far across the picture.

So the bake writes, per vertex, the share of the parallax's depth left to the march: one minus the
share of the strip's move. It is none within half the width of a sharp edge, rises to all of it at
the width, and is all of it past the strip and on locked points. Only what the strip did move is
taken: where the model's depth caps a sink (§4), where the move is clamped or where the fold check
takes it back, the march is given that much back. The march multiplies its depth by
it, and the written depth and the self shadow follow. Near an edge the strip's triangles are the
relief, in the middle the march is, and across the band between them the two add up.

![the edge before and after the weight](../media/relief-parallax-weight.png)

Left marched whole, right with the share. At that angle a few short dark lines, a pixel or two
wide, are still left at some upright joints.

Cost, GPU time at 1920×1080 on a Radeon iGPU (RADV Renoir), medians of six alternating runs: a
relieved wall filling the screen 4.45 ms marched whole and 4.30 ms with the share (the march has
less to walk), the grazing view 4.26 and 4.03 ms. The same wall flat with the parallax (2.5 to
2.9 ms) and the strip without a parallax (3.46 ms) did not move.

- **Data:** TMDL section `RLFW`, a byte a vertex (255 all), written by the PC and Web bakes of a
  still model with `relief_edges` (whether or not the strip's material has a parallax: the draw's
  material decides). Every other model bakes the bytes it did.
- **Who reads it:** the march's shader variant alone. The GPU's vertex stream marks such a vertex
  with a joint no skeleton has (255) and carries the share in the second skin word; the CPU path
  puts it in the paint's alpha, only on a draw whose surface marches (no layer of one reads it;
  elsewhere it is a painted liquid's border). A surface without a parallax links none of
  it. The core's `march` and `self_shadow` take the share as an argument.
- **A palette draw and a ground** have that alpha taken (the occlusion, the fourth slot's
  weight), so neither carries the share there. A ground with a fourth slot does not march. A
  palette's strip is said per triangle, in bit 23 of its flat number: a triangle whose corners
  leave the march less than half on average does not march, the others march whole. The ramp
  across the band is a hard step on a palette model.
- **The base tier** (one shift) uses it too. The N64 and the 3DS have no march.
- **Copies of the mesh** keep it: static merging (ADR 0134; a part without it marches whole) and
  burned decals (ADR 0129) and painted
  copies (ADR 0128). A proxy has no march and leaves it behind.
- **Another material's parallax** on the same model gets the same share of its own depth: it is
  right where that depth is the strip material's.
- **A skinned model** writes none, since that word is its joints', and marches whole: give a
  skinned relieved model a material without `parallax`. `scene check` and `model inspect` warn
  when one is drawn under a material with `parallax`.
- **The debug views** march the strip whole: their vertex stages have no share.

Tried and removed first: fading the march by how far a triangle leans from its normal (none past
45 degrees). It switches triangle by triangle, so the slivers became saw teeth. Not built: a
second cut at the width plus a fade, with the share rising over that ring alone. The strip's own
fade is already a ring to rise over, with no more triangles.

### 7. Levels of detail are cut without it

`lod1` and on come from the model without the strip, and their error includes the furthest a
point of the strip moved (a corner of three faces moves more than the span): the switch can move
the outline by that much, and the distance is worked out from it (ADR 0132).

### 8. Platforms

`divisions` is a number or one per platform. A number applies to the PC and the Web. **A console
has no strip unless it is named** (`n64`, `3ds`), and its bake is byte for byte what it was: one
3 m wall at 6 divisions is some 28 000 triangles. A project without `relief_edges` bakes the
same bytes for every platform.

The PC's console profiles (the editor's N64 and 3DS views, `TRINO_SIM`) draw the console's strip,
not the PC's: a development bake writes a twin of the model, as `grading` does (`graded`, and
`graded_3ds` where the 3DS differs from the N64). `model inspect`'s N64 estimate and the editor's
console budgets read the console's mesh too.

### 9. Limits

- 0..=16 divisions, width up to 5 m, angle 1..=179°.
- 200 000 triangles while cutting; the TMDL's 65 535 vertices at the end.
- The count is printed by `model inspect` (`relief edges: +N triangles`, `--json`
  `relief_edges`), the editor's model inspector, and is part of the memory plans and budgets
  because those count the baked mesh.
- The material file and the height picture are inputs of the model's bake unit (incremental
  bakes and hot reload).

## The comparison with C and D

The three were drawn by one small renderer written for this (wgpu, not in the repository), on
the engine's own bakes: a 1.4 m box, a 3 x 1.2 x 0.4 m wall, an eight-sided column and a box
pushed into the wall, a 60 mm stone relief, 24 march steps, one light.

- **Reference:** the height field as a solid, every pixel marched against every face, 256 steps.
- **Parallax:** the march alone on the flat faces.
- **A:** the baked strip (width 0.2, divisions 6), with parallax on the material.
- **C:** a band 0.2 m wide along each edge, marched against its face and three neighbors, with
  `discard` and written depth; parallax in the middle.
- **D:** the scene pass writes, per pixel, how far the height moves it on screen; a second pass
  gathers which pixel lands where, searching 32 samples along the largest move nearby. This is
  the cheap form, not Lobel's two pyramids.

![comparison](../media/relief-compare.png)

### Against the reference (640 x 360)

Share of all pixels with a channel more than 32 of 255 from the reference. Still: one frame.
Moving: an orbit of 60 degrees at 3 degrees a frame, mean / worst of 21 frames. "False change":
pixels whose change since the last frame is not the reference's.

| Still | parallax | A | C | D |
|---|---|---|---|---|
| corner | 0.97 % | 1.07 % | 0.25 % | 3.08 % |
| wall top | 0.98 % | 1.06 % | 0.03 % | 1.07 % |
| column | 1.88 % | 1.76 % | 0.23 % | 1.43 % |
| grazing | 1.38 % | 3.54 % | 0.23 % | 3.26 % |
| object pushed in | 3.05 % | 3.43 % | 0.45 % | 7.82 % |
| wall filling the screen | 0.00 % | 0.88 % | 0.00 % | 0.96 % |

| Moving (mean / worst; false change) | parallax | A | C | D |
|---|---|---|---|---|
| corner | 1.05 / 1.40; 1.71 | 1.08 / 1.15; 1.51 | 0.25 / 0.32; 0.46 | 2.91 / 3.17; 4.36 |
| wall top | 1.03 / 1.16; 1.39 | 0.96 / 1.06; 0.85 | 0.08 / 0.09; 0.16 | 1.01 / 1.12; 1.46 |
| column | 2.08 / 2.70; 1.40 | 1.76 / 2.75; 1.52 | 0.28 / 0.43; 0.26 | 1.52 / 1.94; 1.73 |
| grazing | 3.32 / 7.40; 5.70 | 3.32 / 6.08; 3.98 | 0.23 / 0.49; 0.46 | 3.86 / 6.79; 6.81 |
| object pushed in | 3.51 / 4.13; 4.28 | 3.48 / 3.77; 3.98 | 0.52 / 0.67; 0.79 | 7.33 / 8.36; 10.41 |
| wall filling the screen | 0.22 / 1.07; 0.41 | 0.99 / 1.99; 1.10 | 0.04 / 0.16; 0.07 | 1.53 / 3.13; 2.47 |

Read these with their bias: the reference is C's method taken further, and "A" here has parallax
on the material, marched whole: these numbers and times are from before §6's share. The outline is what parallax alone cannot do, and a
share of all pixels weighs it lightly: look at the pictures.

### Milliseconds at 1920 x 1080

Radeon integrated graphics (Renoir), the other builds paused. Native: Vulkan (RADV), GPU
timestamps, median of 200 frames, the techniques taking turns. WebGL2: headless Chromium
(ANGLE on Mesa's OpenGL), no timestamps, so the wall time of 40 submitted frames divided by 40, median
of 7 rounds, each picture read back once to see it was drawn. "Flat" is the scene with no relief
at all; "A" is the strip with parallax on the material, as in the tables above.

| Native / WebGL2 | flat | parallax | A | C | D |
|---|---|---|---|---|---|
| corner | 0.24 / 0.70 | 0.58 / 1.45 | 0.99 / 1.97 | 1.69 / 3.42 | 2.57 / 3.82 |
| wall top | 0.22 / 0.65 | 0.80 / 1.79 | 1.34 / 2.33 | 1.95 / 3.40 | 2.94 / 4.13 |
| column | 0.14 / 0.54 | 0.35 / 0.86 | 0.70 / 1.49 | 1.39 / 2.72 | 1.96 / 2.67 |
| grazing | 0.25 / 0.64 | 0.59 / 1.33 | 1.20 / 2.30 | 1.95 / 3.51 | 2.86 / 3.65 |
| object pushed in | 0.47 / 0.88 | 1.05 / 1.81 | 1.70 / 2.35 | 2.76 / 3.48 | 3.48 / 3.85 |
| wall filling the screen | 0.40 / 0.70 | 1.17 / 1.43 | 1.66 / 1.85 | 1.52 / 1.85 | 4.53 / 4.73 |

A without parallax (the strip's triangles alone) took 0.48 to 1.15 ms native and 0.86 to 1.52
in WebGL2.

### Memory

| | box | wall | column |
|---|---|---|---|
| A: triangles (flat 12, 12, 32) | 14 208 | 27 800 | 18 080 |
| A: TMDL bytes (flat 992, 992, 2 048) | 355 088 | 683 600 | 457 376 |
| C: mesh | the faces split in bands, under 400 vertices | | |

D keeps two targets whatever the scene: 16 588 800 bytes of moves and an 8 294 400 byte copy of
the picture at 1080p.

### What was seen

- **A** breaks the outline and everything that reads the mesh follows: shadows, occlusion,
  picking, an object cut by the stones. Its outline is as fine as `divisions`: the edge of a
  notch is wavy where the reference is sharp.
- **C** is the picture closest to the reference, the object included, and adds no triangles
  worth counting.
- **D** stretches the picture into streaks where a stone's side comes into view, since those
  pixels were never drawn, most at grazing angles and while moving. It cannot cut an object at
  the wall: what is behind the flat face was depth-tested away before the pixels moved. The
  light itself reads right (a pixel moves with its color), so the issue's first stop did not
  apply; these did.
- **Not measured:** the camera by eye in real time (the moving numbers are the substitute), a
  sun shadow for C and D, 4x MSAA.

### The decision

- **A ships.** It is the only one that works on every target, in every pass, with no renderer
  code.
- **D is closed.** It is no closer to the reference than parallax alone at most views, costs
  more than C at every view natively (at all but the column in WebGL2) and holds 25 MB.
- **C is not closed.** It beats A on the picture and on memory, which the issue gives as the
  bar to survive. It costs about 1.5 to 2 times A's milliseconds at five of the six views, and no
  more on a wall filling the screen. What the prototype did not have, and a real one
  needs: the neighbors' planes as vertex data (15 of 16 attributes are used), edges that are
  not convex, the march repeated in the shadow map (or a caster mesh), and the passes that read
  the flat mesh (ambient occlusion, decals) seeing its depth. That is a feature of its own,
  for the PC and the Web at the top preset, if the edges of A are not enough.

## Alternatives not taken

- **A structured strip** (quads along each edge) gives fewer triangles on boxes, and needs the
  faces' polygons and a corner case per meeting of edges. The bisection takes any mesh. If the
  triangle counts hurt, that is the place to look.
- **Outward displacement** breaks the bounds and pushes kit parts into each other.
- **A `depth` key on the model** would be a second height to keep equal to the material's.
- **The layers' height (slot alphas)** as the source: the mask weighs it per vertex and per
  pixel; left for later (`docs/BACKLOG.md`).

## Consequences

- A corner, a wall top or a column costs thousands of triangles, so it is for the edges the
  player reads. Counted by `model inspect` on a 1.4 m box (12 triangles), `width = 0.2`:
  7 728 with `divisions = 4`, 14 208 with 6.
- Every convex sharp edge is cut, a base's too: a closed box that stands on the ground shows
  gaps under its notched foot. Stand it a span into the ground.
- Relief edges are for hero pieces seen from about 2 m, not for a kit: on the old street's
  corner stone (36 small blocks) the strip takes 440 triangles to 88 348 at `divisions = 3`
  ([OLD_STREET.md](../OLD_STREET.md), #361).
- Parallax and the strip are tuned by the same `height` and `relief_mm`.
- The outline is broken on every target that has the strip, and the strip alone takes no renderer
  code. Only its join with parallax does (§6).
