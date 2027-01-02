# ADR 0134: static merging and proxies

- Status: accepted
- Issue: #378 (epic #381)
- Builds on: ADR 0129 (scene products), ADR 0132 (levels made by the bake)

## Context

A scene made of pieces (a street, a house built from a kit) costs a draw per
piece. Every target pays it, the consoles most. Pieces that never move can be
one mesh with their transforms baked in, and a building seen from afar can be
one light mesh.

## Decision

Two stages of the scene products (ADR 0129), run by the bake, the editor,
`scene check`, `scene export` and `scene budget`. Nothing is added to a target's
runtime: a cluster is an ordinary model and node, a proxy an ordinary node with
one level.

### What may be merged

Only a `static` entity with a model (`static` is inherited). Left alone, with
the reason printed:

- animation, an animation graph, a character;
- a doorway's `stand_in`, which the game draws while the door waits, and a
  door's leaf (tagged `leaf:<portal>`), which the game moves (ADR 0133);
- water, a liquid, a toon surface, an outline, semantic colors, texture layers,
  decals;
- a model with a palette's surfaces, leaf flutter or a decal's second coordinate (TMDL `SURF`, `FLUT`,
  `UV2 `): a joined mesh would lose them. Equal copies still draw as one instanced call;
- anything translucent or additive: tint or vertex alpha below 255, a blend
  mode, or a texture whose master has partial alpha (the order of such draws is
  the picture);
- an impostor level, a skeleton, markers (a game asks for them by the node's
  model) other than a kit's sockets (`snap.*`, ADR 0126), which are read while
  a scene is authored;
- on the targets without a shadow map, a shadow caster (a blob or a planar
  shadow is one a caster); on every target, a blob caster;
- in the PC bake, a model with `grading`: it adds a graded twin of it for the
  console looks, and a joined mesh would have none;
- on the N64, a piece with an edge longer than `DEPTH_SPLIT` (3 m), in any
  level: a textured or fogged draw splits it on the CPU, the whole cluster
  with it, and the bake knows neither the fog nor the camera;
- a piece past the cluster limits.

`scene check` refuses `static` with `anim`, `anim_graph`, `character`, `props`
or a `platforms` `visible` variant, and on a model a prop refers to: what a game
looks up it moves or hides, as a door's leaf.

The issue says "a different `platforms` visibility". It is read as `visible`
only: a variant with `visible: false` keeps the collider and takes the look
(ADR 0009 §1), so the entity is there without being drawn. `disabled`, the
piece's own or on a piece that inherits `static`, is accepted: it leaves the
entity out of that platform's scene before the bake sees it, so nothing changes
while the game runs and each platform merges what it has.

### Clusters

A static item is cut into parts, one per submesh it draws, each with its own
state: the whole `ModelParams` but the texture, the texture it samples, its
surface maps and layers (ADR 0121; their frame comes from the screen, so a
turned or mirrored piece needs nothing), the alpha cutoff, its cell, on the
consoles the local lights that reach a lit piece, and the
shape of its levels of detail (a level placed by hand keeps its start: pieces
culled at 10 m and at 100 m share nothing). Parts of one state join within one
proxy, else one cell, else one square of the ground, in Morton order, up to the
target's limits. No cluster spans two cells, under a proxy either: a room's
pieces hide with it.

| Target | Square | Radius | Vertices | Largest piece |
|---|---|---|---|---|
| PC, Web | 8 m | 6 m | 65 535 | 2 m |
| 3DS | 16 m | 16 m | 8 192 | the radius |
| N64 | 8 m | 8 m | 1 536 | the radius |

The piece is the half-diagonal of its box. The N64's clusters are small: a
draw the camera or a lamp reaches leaves the RSP whole, and the CPU transforms
all of it. The 3DS's are larger: of the clusters the PICA200 can take (static,
untextured, opaque), only one with a vertex at the near plane, or that a lamp
reaches, goes to the CPU. Its check was the bounding sphere's; a draw centered
ahead whose sphere reaches the near plane now has its vertices walked
(`gpu_check_mv`, as `rsp_hull_check` on the N64), and the PICA200 clips the
rest in hardware.
An item is merged only if all its parts are; it then leaves the export (`Drop`)
or stays a marker without a model (collider, sound, glow, light, tags, cell).

### The picture

The vertices are what the target would draw of the originals:

- positions `M·v` less the cluster's origin (the node is a translation);
- PC and Web (`Caps::any_scale`): a mirrored member's triangles are rewound and
  a stretched member's normals go by the inverse transpose, as their renderer
  does per draw;
- the consoles and the PC's console profiles: normals go by the matrix and the
  winding is kept. Their T&L does exactly that, so a mirrored piece, which they
  draw inside out, looks the same merged. Fixing mirrors is "Bake it mirrored",
  not this stage.

Textures a cluster samples become its model's own; UVs are dropped when it
samples none. Colors, tint and palette are not baked together: two roundings
would differ from one.

### Levels of detail

A cluster's level `k` is its members' level `k`. It starts where no member
would switch earlier than alone: the farthest member's distance, plus how far it
stands from the cluster's origin over `LOD_RETURN` (the share of its start at
which a level already taken comes back). An automatic level carries those metres
in its reach, which nothing scales. A level placed by hand has no reach (a reach
would make the picture's height scale its distance), so they go in its distance,
over the lowest LOD bias a player can pick (0.6 on the PC and the Web, 1 on the
consoles).

### The decision

- Consoles: each draw is CPU time, so a cluster saves `(parts − 1)` of them. On
  the PC and the Web the copies of a mesh are one instanced call wherever they
  stand, so what a merge saves is counted in **calls** (mesh, submesh and
  texture, at every level of detail, over the whole scene; `scene budget`
  counts those of one camera): the calls that leave the scene altogether,
  less the meshes the clusters add. A cluster whose absence adds no call is
  left apart, and so are clusters that share meshes and save no call together.
  Joining copies therefore merges nothing: it adds a call per cluster.
- Every target: the clusters are taken in the order of draws saved per byte
  while their meshes fit `[products] merge_kb` of `trino.toml` (64 KB N64,
  256 KB with the Expansion Pak, 512 KB 3DS, 16 MB PC, 4 MB Web; a number caps
  the consoles, a table by target any). An item merged in one cluster is baked
  in all its parts: a part no cluster takes (a plinth's body past the vertex
  limit) is a mesh of its own, counted with the cluster that brings it and
  printed. The proxies' meshes come out of the budget first.
- N64 and 3DS: a cluster that a local light reaches, and no member did, is not
  merged: the light takes a lit draw off the RSP or the PICA200. What the bake
  cannot know (the camera: the near plane and what the hardware clips) stays as
  it is: a cluster around the camera goes to the CPU where its far pieces would
  not have, and `scene budget` shows it. `merge: Never` keeps such pieces apart.
- PC and Web: a big piece in a cluster costs more than the call it saves: a
  cluster is one draw with one depth in the front-to-back order, so what is
  behind a nearer wall is shaded before the wall hides it, and its culling and
  levels of detail get coarser. So only pieces up to 2 m join others, in
  clusters of 6 m, and a mesh the scene has more than eight copies of (counted
  over the scene, per texture) leaves its items alone: each copy would be baked.
- `merge: Always` skips the tests above (calls, copies, budget, lights, long
  edges) and the 2 m, not the other limits;
  `merge: Never` keeps a piece apart.
- The same rules hold under a proxy.

`scene budget` prints each decision and the draws before and after;
`assets report` counts the generated meshes.

### Proxies

A proxy holds the static items under its entity whose draws are all opaque or
glass (alpha blended; glass is an opaque face of its mean color). What it holds
leaves from one distance `D`, and nothing else does: what is not static (a
door's leaf hung by code), a doorway's `stand_in`, water, liquids, additive
parts, a material with an alpha cutoff (a fence would be a solid panel; a
texture with holes and no cutoff is proxied solid) and what a level of detail
culls by hand stay drawn past `D`, and so do sprites, glows and particles, which are
not models. The clusters are measured from the entity's origin: they get a cull level at
`D`, what was not merged a cull level at `D` plus its distance from
that origin (carried as a merged level's is, above), and the proxy appears at
`D`: no hole at any picture height or quality. A piece that casts on a console
joins no other, but is baked alone about that origin, in what the clusters left
of the budget, so that it is not drawn beside the proxy: near-coplanar walls.
What `merge: Never` or the budget keeps apart overlaps the proxy for its
distance from the origin.

The mesh is the static pieces' lightest levels, less triangles under the ground
below the entity, inside an interior cell (its own box, turned as it is), or
reached from none of sixteen fixed outside directions, then simplified (ADR
0132's simplifier), and coarser (the error doubled, up to 16 m) until one mesh
of the target holds it (under `At(d)` the error never grows: a coarser mesh
would drop what can be seen from `d`). A proxy that still does not fit, or
whose mesh is over the merge budget, is not made: the building keeps its
pieces, and the report says so. Colors are the vertex colors times the palette, tint and the
mean of what each face shows of its texture (its coordinates, so a trim sheet's
parts keep apart); no texture.

- `proxy: Auto`: the error is the radius over 50 (5 cm to 50 cm), and `D` is
  where that error is one pixel of the nominal picture, plus the radius. The
  error allowed, not the one measured, since the faces and colors dropped are
  not in the simplifier's measure.
- `proxy: At(d)`: the error that is one pixel at `d`.
- `proxy: Model("models/x", d)`: an authored model in its place.

A proxy of casters casts by `ShadowCast::Auto`: a blob on the consoles, as wide
as the building's footprint, its mesh in the PC's map. A console caster with
two or more submeshes joins no cluster, so it can overlap the proxy near `D`.
The proxy keeps the pieces' emissive color and is then lit like any draw: a lit
window goes darker in a night scene from afar.

`merge_kb` is a budget per scene; `assets check` sums the scene's assets with
the generated ones, and an authored `proxy: Model(..)` counts as one.

A door's leaf tagged `leaf:<portal>` that is `static` is
in the proxy as it stands, shut: past `D`, an opened door looks shut. Items the
merge takes out of the export move the indices of `Resolved::doors`, which
`products::apply` follows.

Products are named after the proxy's entity, with its place in the scene when
two have one name.

### Beside painting and decals

The stages run burns, masks, merge, proxies, foliage.

- An item an earlier stage changed (a burned decal's copy, a painted mask, a
  console's painted copy) is not merged, and the report says why: joined, it
  would lose them.
- Under a proxy it leaves like its neighbours: a copy takes the cull in its own
  chain, a painted mask stays beside the cull.
- A decal's mark on what a proxy stands for is grouped by that proxy and leaves
  with it, measured from the mark's own origin.
- The proxy's colors are the models' own: it reads no mask and no painted copy,
  so a painted or burned wall changes color where the proxy takes over. Reading
  them is left out; `static: false` or no `proxy` keeps such a house as it is.

### The sun's map (ADR 0135)

A cluster and a proxy are casters like any other draw, and the cascades' rules
are unchanged:

- A cluster is one caster with one sphere where its parts were several. It does
  not move, so it counts as standing still and its triangles are kept.
- At a proxy's switch the building's casters leave and the proxy, another
  model, comes with no successor, so the maps over them are stale and are
  drawn again: keeping one would keep the old shadow. Above the Low preset
  they are drawn twice. The proxy counts as a mover for 30 frames (the maps
  over it may get a still layer), and when it settles among the still casters
  they are drawn again; the far ones one a frame. Where the building is more
  than half of the casters, or of the still ones, every map is drawn in the
  frame of the switch, as for another level; more than half of all casters, and
  the proxy is not counted as a mover either.
  The picture is right either way; the cost is those frames (read from
  `cascades.rs`, not measured).
- On the targets without a map no caster merges, and the proxy casts its blob.

## Measured

Draws are nodes drawn; calls are what the renderer issues (on the consoles one
a draw; on the PC and the Web the copies of a mesh are one, counted by `scene
budget` from the camera).

**Where it earns: many different small pieces of one material.** Sixty small
pieces of ten fake objects of the repository (crates, stones, rocks, pillars,
..), one material, under one `static` group:

| plain / `static` | PC, Web | 3DS | N64 | N64 with the Expansion Pak |
|---|---|---|---|---|
| draws | 60 / 16 | 60 / 6 | 60 / 11 | 60 / 6 |
| calls | 10 / 6 | 60 / 6 | 60 / 11 | 60 / 6 |
| merged meshes | 57.6 KB | 77.7 KB | 63.2 KB (budget 64) | |

In ares with the Expansion Pak (emulated N64 time, the scene alone, one code
layout): 16.8 ms a frame plain, 10.3 ms merged (43 to 60 fps); the CPU's T&L and
submit 8.7 ms to 0.45 ms, RSP draws 60 to 6.

**Where it earns little: the street of #361.** Today's street (2027-01-02), `scene budget`,
from its camera:

| | PC, Web | 3DS | N64 |
|---|---|---|---|
| static entities merged | 0 of 480 | 6 of 14 | 0 of 14 |
| draws, plain / `static` | 1493 / 1493 | 45 / 33 | 45 / 45 |
| model bytes, plain / `static` | same | 77,486 / 76,958 | 77,486 / 77,486 |

- PC and Web: 479 entities say `merge: Never` (the street's parts already draw as instanced
  calls) and one is past a cluster's size, so the frame is the same with the stage and there is
  nothing to time. `static` itself can't be taken off there: the decals need static receivers.
- N64: nothing merges (10 have edges it would split, 4 are past a cluster's vertices); the frame
  is the same.
- 3DS: 35 draws of the six entities become 23 in 34 KB of merged meshes.
- The memory and ms of today's street on a 3DS or in ares were not measured. The timings below
  are of the street as first built, and were not repeated.

Of that first street: 317.6 ms a frame in ares from the street camera, plain and `static` alike,
311.5 ms with proxies; 234.8 to 235.1 ms at a wall. The first rule counted draws, not calls, and
is why this one counts calls: it took 17 entities (112.5 KB) for 12 draws fewer (1445 to 1433),
and the calls went **up**, 194 to 206 (207 with proxies).

**The 3DS: the check by vertex and its 16 m clusters.** `cpu_us` of the ARM11 in
Azahar as a New 3DS, the sphere test and 8 m clusters against what ships. Two
runs of one build are within 8 µs.

| castle64 level | mono | stereo |
|---|---|---|
| hub | 3327 to 3181 | 6088 to 5808 |
| lava-land | 2895 to 2733 | 5216 to 4911 |
| green-hills | 2736 to 2741 | 4888 to 4895 |
| sky-tower | 2676 to 2683 | 4793 to 4803 |
| throne | 3849 to 3860 | 7022 to 7036 |

The hub and lava-land each had draws that only their sphere kept off the GPU. In
the other three the check walks no vertex (the throne room's near draws are
reached by a torch, which is tested first), so it costs them nothing by what the
code does. The 5 to 14 µs they read higher (at most 0.4 %) is the known spread
between binaries, above the 8 µs between two baseline runs of one; the hub's and
lava-land's gains are ten times that.

| the street (`cpu_us`) | plain | `static` | `static` + `proxy: Auto` |
|---|---|---|---|
| street camera | 34 031 to 34 035 | 34 029 to 31 661 | 32 883 to 32 885 |
| wall camera | 26 668 to 26 677 | 26 672 to 26 882 | 26 653 to 26 658 |

Nearly every draw of the street is textured, so the CPU makes it whatever the
check says, and the differences are the clusters' (the PICA200 takes 3 draws,
180 triangles, of the `static` street). From the street camera they save 2.4 ms
(7 %). At the wall they cost 0.2 ms (0.8 %). Two merged draws there reach the
near plane; the likely cost is that a cluster is transformed whole where its
pieces apart were culled one by one.

**Why only pieces up to 2 m on the PC and the Web.** A first rule took any
piece up to the cluster radius (24 m). On the street that was slower: 7.81 to
9.65 ms a frame at a house's wall on a Radeon Renoir iGPU, all of it in the
main pass. A cluster is drawn at one depth, so the front-to-back order no longer
puts the wall before what it hides, and culling and levels of detail get
coarser. The rule as it ships was not timed on the PC or the Web: on the street
it merges nothing there.

**Pictures.** The consoles' looks are not exact to the bit: a vertex placed and
a normal turned at the bake round their last bit the other way from the
original's, and a color is cut to 8 bits, not rounded. Where the picture is
smooth that is 1 level of 255 on the 3DS look; on the N64 look 1 level before
the 16-bit write, so one 5-bit step (9 of 255) after it. The PC stays within
1/255 in the mean (0.0002 on the tests' scenes), which is what the issue asks
of the picture, but not at every pixel: in three 640 × 480 views of 54 draws
merged into 10, 1 to 4 pixels a view are more than 1 level apart. Each is a
single pixel on the line where two faces or two pieces meet: the baked vertex
differs in its last bit from the one the node's matrix places, so the
rasterizer gives that pixel to the other side. That is up to 12 levels where
the two sides' colors are close, and up to 61 across a strong edge. The sixty
pieces on the N64 look: 11 pixels apart, 5 at most, together on one smooth face
of a tree-top cone; with no 16-bit write (`TRINO_LOOK=off`), 19 pixels of that
face, all 1 level apart. On an edge (a silhouette, a crease, a texel) the other
side may show; those pixels are bounded by count, at most 16 a view
(`xtask/tests/merge.rs`).

Not measured: WebGPU times, an old 3DS, a real console.

## Consequences

- A scene without `static` bakes the same bytes as before.
- The N64 image does not grow: no console code, no self-test step (the base
  console's slack was short then). The pixel tests run on the PC
  (`xtask/tests/merge.rs`), which draws the console looks with the same rules.
- An entity a game finds by name must not be `static`, or needs a tag: a piece
  with nothing else on it leaves the export.
- castle64's hub is Rust data (`HUB_BLOCKS`), not an authored scene, so the
  stage does not reach it; moving it to a scene would change the game, its
  goldens and the self-test's budget. Not merged.
- Merged meshes cost memory the instanced originals shared: the budget is the
  guard.
- **An empty opening can show a hole past `D`.** A face is asked for at four
  points from the sixteen directions, so a large one seen only through a doorway
  may be dropped. In `xtask/tests/merge.rs` the back wall loses one of its two
  triangles and the ground shows through: 290 pixels of 640 × 480 on the PC's
  look at 30 m, 28 with a leaf in the doorway. A leaf, a `stand_in` card or a
  pane of glass hides it. More points on large faces would mend it, and change
  the bytes of the proxies that are baked today.
