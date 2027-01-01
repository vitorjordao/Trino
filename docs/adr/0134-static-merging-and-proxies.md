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

| Target | Square | Radius | Vertices |
|---|---|---|---|
| PC, Web | 16 m | 24 m | 65 535 |
| 3DS | 16 m | 16 m | 8 192 |
| N64 | 8 m | 8 m | 1 536 |

The N64's are small so a cluster is still culled whole and stays on the RSP.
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
- PC and Web: copies of one mesh already draw as one instanced call, so a
  cluster is baked only with at least two meshes; a mesh in it more than eight
  times leaves, and the rest is packed again.
- `merge: Always` and `merge: Never` skip the test, not the limits.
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

Products are named after the proxy's entity, with its place in the scene when
two have one name.

## Measured

The reference street (#361, `scenes/old-street.scene.ron` on its branch), on a
copy with its seven houses `static`, and `static` with `proxy: Auto`. The street
leaves its PC kit or its console copy out per platform, which `static` refuses,
so each copy was flattened per platform first (the left-out entities removed).
Frame of the street camera, `scene budget`:

| | plain | `static` | `static`, `proxy: Auto` |
|---|---|---|---|
| PC, Web draws | 1552 | 870 | 869 |
| merged or proxy meshes on PC, Web | | 13.5 MB | 13.4 MB + 1.3 MB |
| N64 draws (estimate) | 47 (260 ms) | 47 (260 ms) | 44 (257 ms), 18 KB |
| 3DS draws | 47 | 42, 39 KB | 43, 43 KB |

- The N64's copy of a house is one mesh past a cluster's 1536 vertices: nothing
  merges there, and the time is the street's own.
- The PC's frame on a desktop GPU (windowed, uncapped, High, 900 frames, three
  rounds): 9.7 to 10.3 ms plain, 11.2 to 12.2 ms `static`, 10.9 to 11.1 ms with
  proxies; the time is the GPU's, and the heap grows from 64 to 100 MB.
  **Halving the draws made this GPU-bound frame slower.** The PC and Web rule
  merges whatever has two meshes and no more than eight copies of one, with no
  cost measured; it wants revisiting before the street is marked (the Web, where
  a draw costs more, was not timed).
- The consoles' looks are not exact to the bit: a vertex placed at the bake can
  round the other way from the one the node's matrix places, which on CI's
  driver is 8 pixels of 76 800 by one level in one view of the tests. Accepted:
  the criterion "pixel-exact on console profiles" is held as no pixel apart by
  more than one level of 255, and at most 16 such pixels in a view.
- Pictures at that camera: the consoles' looks are the same to the pixel, the PC
  0.018/255 apart in the mean (58 pixels of 307 200 by more than 8/255).
- Not measured: ares, Azahar and WebGL2 times.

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
