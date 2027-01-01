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
turned or mirrored piece needs nothing), the alpha cutoff, its cell and the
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

- N64 and 3DS: every cluster saves `(parts − 1)` draws; they are taken in the
  order of draws saved per byte while their meshes fit `[products] merge_kb` of
  `trino.toml` (64 KB N64, 256 KB with the Expansion Pak, 512 KB 3DS; a number
  or a table by target).
- PC and Web: a draw saved is worth about 0.6 us of CPU on the PC and 1.5 us on
  WebGL2, which is little. A big piece in a cluster costs more: a cluster is
  one draw with one depth in the front-to-back order, so what is behind a
  nearer wall is shaded before the wall hides it, and its culling and levels
  of detail get coarser. So only pieces up to 2 m join others, in clusters of
  6 m. Copies of one mesh already draw as one instanced call, so a cluster is
  baked only with at least two meshes; a mesh in it more than eight times
  leaves, and the rest is packed again.
- `merge: Always` skips the test and the 2 m, not the other limits;
  `merge: Never` keeps a piece apart.
- The same rules hold under a proxy.

`scene budget` prints each decision and the draws before and after;
`assets report` counts the generated meshes.

### Proxies

Under a `proxy` entity the clusters are measured from the entity's origin, and
everything under it leaves from one distance `D`: clusters get a cull level at
`D`, what was not merged (or moves) a cull level at `D` plus its distance from
that origin (carried as a merged level's is, above), and the proxy appears at
`D`: no hole at any picture height or quality. A piece that casts on a console
joins no other, but is baked alone about that origin, in what the clusters left
of the budget, so that it is not drawn beside the proxy: near-coplanar walls.
What `merge: Never` or the budget keeps apart overlaps the proxy for its
distance from the origin.

The mesh is the static pieces' lightest levels, less triangles under the ground
below the entity, inside an interior cell (its own box, turned as it is), or
reached from none of sixteen fixed outside directions, then simplified (ADR
0132's simplifier). Colors are the vertex colors times the palette, tint and the
mean of what each face shows of its texture (its coordinates, so a trim sheet's
parts keep apart); no texture.

- `proxy: Auto`: the error is the radius over 50 (5 cm to 50 cm), and `D` is
  where that error is one pixel of the nominal picture, plus the radius. The
  error allowed, not the one measured, since the faces and colors dropped are
  not in the simplifier's measure.
- `proxy: At(d)`: the error that is one pixel at `d`.
- `proxy: Model("models/x", d)`: an authored model in its place.

A proxy of casters casts by `ShadowCast::Auto`: a blob on the consoles, as wide
as the building's footprint, its mesh in the PC's map.

A doorway's `stand_in` is neither in a proxy nor culled by it. A door's leaf is
in the proxy as it stands, shut: past `D`, an opened door looks shut. Items the
merge takes out of the export move the indices of `Resolved::doors`, which
`products::apply` follows.

Products are named after the proxy's entity, with its place in the scene when
two have one name.

## Measured

The street of #361 as lane street2 has it (`env/street2`, 87b95f5f: levels of
detail on, its houses `static`), on copies of its camera at the street and at
the wall of a house, on a Radeon Renoir iGPU. "Every piece" is the first PC and
Web rule (any piece up to the cluster radius, 24 m, in squares of 16 m); "to
2 m" is the rule above.

| | view | plain | every piece | to 2 m |
|---|---|---|---|---|
| PC frame, windowed, High, uncapped (600 frames, mean of 3) | street | 9.27 ms | 9.54 ms | 9.04 ms |
| | wall | 7.81 ms | 9.65 ms | 7.42 ms |
| WebGL2 frame, Chromium (900 frames, mean of 2) | street | 6.90 ms | 6.56 ms | 6.52 ms |
| | wall | 5.82 ms | 6.19 ms | 5.56 ms |
| shades a pixel (`--view overdraw`) | street | 1.81 | 1.91 | 1.72 |
| | wall | 1.64 | 2.69 | 1.55 |
| draws | both | 1552 | 925 | 1307 |
| GPU triangles on the PC | street | 226 k | 245 k | 195 k |
| merged meshes | | | 32 MB | 10 MB |

- Why every piece was slower: the main pass. Its GPU zone grew from 3.4 to
  5.8 ms at the wall (5.0 to 5.7 at the street); the shadow map, AO and post
  zones did not move. A cluster of 24 m is drawn at one depth, so the depth sort
  no longer puts the wall before what it hides (2.7 shades a pixel), and its
  farther levels of detail and wider culling drew up to half as many triangles
  again.
- CPU (trace zones): fewer draws shorten the draw zone (1.73 ms to 1.56 at the
  street, 1.14 to 1.01 at the wall, about 0.6 us a draw); encode plus submit
  are the same within 2%.
- The GPU passes of "to 2 m" are within a traced run's noise of plain; the
  overdraw, which is exact, is lower.
- The consoles' looks are not exact to the bit: a vertex placed at the bake can
  round the other way from the one the node's matrix places, which on CI's
  driver is 8 pixels of 76 800 by one level in one view of the tests. Accepted:
  the criterion "pixel-exact on console profiles" is held as no pixel apart by
  more than one level of 255, and at most 16 such pixels in a view.
- Not measured: ares and Azahar times, WebGPU.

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
  guard on consoles.
