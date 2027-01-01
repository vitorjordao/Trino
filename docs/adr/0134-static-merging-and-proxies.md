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
N64 the local lights that reach a lit piece, and the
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

The piece is the half-diagonal of its box. The N64's are small so a cluster is still culled whole and stays on the RSP.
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

- Every target: a cluster saves `(parts − 1)` draws; they are taken in the
  order of draws saved per byte while their meshes fit `[products] merge_kb` of
  `trino.toml` (64 KB N64, 256 KB with the Expansion Pak, 512 KB 3DS, 16 MB PC,
  4 MB Web; a number caps the consoles, a table by target any). An item merged
  in one cluster is baked in all its parts: a part no cluster takes (a plinth's
  body past the vertex limit) is a mesh of its own, counted with the cluster
  that brings it and printed. The proxies' meshes come out of the budget first.
- N64: a cluster that a local light reaches, and no member did, is not merged:
  the light takes a lit draw off the RSP. What the bake cannot know (the near
  plane, the guard band from the camera's place) stays as it is: a cluster
  under the camera can go to the CPU where its far pieces would not have, and
  `scene budget` shows it. `merge: Never` keeps such pieces apart.
- PC and Web: a draw saved is worth about 0.6 us of CPU on the PC and 1.5 us on
  WebGL2, which is little. A big piece in a cluster costs more: a cluster is
  one draw with one depth in the front-to-back order, so what is behind a
  nearer wall is shaded before the wall hides it, and its culling and levels
  of detail get coarser. So only pieces up to 2 m join others, in clusters of
  6 m. Copies of one mesh already draw as one instanced call, so a cluster is
  baked only with at least two meshes, and a mesh the scene has more than eight
  copies of (counted over the scene, per texture) leaves its items alone.
- `merge: Always` skips the tests above (cost, copies, budget, lights, long
  edges) and the 2 m, not the other limits;
  `merge: Never` keeps a piece apart.
- The same rules hold under a proxy.

`scene budget` prints each decision and the draws before and after;
`assets report` counts the generated meshes.

### Proxies

A proxy holds the static items under its entity whose draws are all opaque or
glass (alpha blended; glass is an opaque face of its mean color). What it holds
leaves from one distance `D`, and nothing else does: what is not static (a
door's leaf hung by code), a doorway's `stand_in`, water, liquids and additive
parts stay drawn past `D`, and so do sprites, glows and particles, which are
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
of the target holds it. A proxy that still does not fit, or whose mesh is over
the merge budget, is not made: the building keeps its pieces, and the report
says so. Colors are the vertex colors times the palette, tint and the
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

## Measured

**Where it earns: many different small pieces of one material.** Sixty small
pieces of ten fake objects of the repository (crates, stones, rocks, pillars,
..), one material, under one `static` group:

| | PC, Web | 3DS | N64 | N64 with the Expansion Pak |
|---|---|---|---|---|
| draws, plain / `static` | 60 / 16 | 60 / 6 | 60 / 11 | 60 / 6 |
| merged meshes | 57.6 KB | 77.7 KB | 63.2 KB (budget 64) | |

In ares with the Expansion Pak (emulated N64 time, the scene alone): 16.8 ms a
frame plain, 10.3 ms merged (43 to 60 fps); the CPU's T&L and submit 8.7 ms to
0.45 ms, RSP draws 60 to 6.

**Where it earns little: the street of #361**, as lane street2 has it
(`env/street2`, 372ed7a8), its seven houses marked `static` (and the consoles'
own looks of the street):

| draws from the street camera | plain | `static` | `static` + `proxy: Auto` |
|---|---|---|---|
| PC, Web | 1445 | 1433 | 1428 |
| 3DS | 45 | 33 | 42 |
| N64 | 45 | 45 | 42 |
| N64 frame in ares, street camera | 317.6 ms | 317.6 ms | 311.5 ms |
| N64 frame in ares, wall camera | 234.8 ms | 234.8 ms | 235.1 ms |

- PC and Web: the street's parts repeat and already draw as instanced calls;
  17 of 485 static entities merge (112.5 KB). Merging earns nothing worth
  having here. The proxies take over from 177 to 298 m (15 508 triangles,
  1.2 MB).
- N64: nothing merges. Each house is a few big meshes on the consoles (the far
  house is one model already): of 18 static entities, 11 have edges the N64
  would split, 4 are past a cluster's vertices and 3 are the doorway's. The
  proxies are 19 KB. The street as a whole is far past the N64 (textured draws
  split on the CPU), with or without this stage.
- 3DS: 6 of 18 static entities merge (41.2 KB). Not timed: nothing in Azahar
  plays a scene of the project.

**Why only pieces up to 2 m on the PC and the Web.** The first rule took any
piece up to the cluster radius (24 m). On the street that was slower: 7.81 to
9.65 ms a frame at a house's wall on a Radeon Renoir iGPU, all of it in the
main pass. A cluster is drawn at one depth, so the front-to-back order no longer
puts the wall before what it hides (1.64 to 2.69 shades a pixel), and culling
and levels of detail get coarser. A draw saved is about 0.6 us of CPU there.
With the 2 m rule the same views are no slower than unmerged, on the PC and on
WebGL2.

**Pictures.** The consoles' looks are not exact to the bit: a vertex placed at
the bake can round the other way from the one the node's matrix places. The
tests hold them to no pixel apart by more than one level of 255 and at most 16
such pixels in a view; larger scenes have a few pixels apart by up to one step
of the consoles' 5-bit color (8/255): 8 and 18 pixels on the street's 3DS look,
11 on the sixty pieces' N64 look.

Not measured: Azahar times, WebGPU times, a real console.

## Consequences

- A scene without `static` bakes the same bytes as before.
- The N64 image does not grow: no console code, no self-test step (the base
  console has 8 KB of slack for the whole epic). The pixel tests run on the PC
  (`xtask/tests/merge.rs`), which draws the console looks with the same rules.
- An entity a game finds by name must not be `static`, or needs a tag: a piece
  with nothing else on it leaves the export.
- castle64's hub is Rust data (`HUB_BLOCKS`), not an authored scene, so the
  stage does not reach it; moving it to a scene would change the game, its
  goldens and the self-test's budget. Not merged.
- Merged meshes cost memory the instanced originals shared: the budget is the
  guard.
