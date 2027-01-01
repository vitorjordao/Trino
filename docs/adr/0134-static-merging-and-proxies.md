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
  model);
- on the targets without a shadow map, a shadow caster (a blob or a planar
  shadow is one a caster); on every target, a blob caster;
- a piece past the cluster limits.

`scene check` refuses `static` with `anim`, `anim_graph`, `character`, `props`
or `platforms` `visible`/`disabled`, and on a model a prop refers to: what a game
looks up it moves or hides, as a door's leaf.

### Clusters

A static item is cut into parts, one per submesh it draws, each with its own
state: the whole `ModelParams` but the texture, the texture it samples, its
surface maps and layers (ADR 0121; their frame comes from the screen, so a
turned or mirrored piece needs nothing), the alpha cutoff and the shape of its
levels of detail. Parts of one state join
within one proxy, else one cell, else one square of the ground, in Morton order,
up to the target's limits:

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
would switch earlier than alone: the farthest member's distance plus how far it
stands from the cluster's origin (for `lod: Auto`, the reach carries that).

### The decision

- N64 and 3DS: every cluster saves `(parts − 1)` draws; they are taken in the
  order of draws saved per byte while their meshes fit `[products] merge_kb` of
  `trino.toml` (64 KB N64, 256 KB with the Expansion Pak, 512 KB 3DS; a number
  or a table by target).
- PC and Web: copies of one mesh already draw as one instanced call, so a
  cluster is baked only with at least two meshes and none in it more than eight
  times.
- `merge: Always` and `merge: Never` skip the test, not the limits.

`scene budget` prints each decision and the draws before and after;
`assets report` counts the generated meshes.

### Proxies

Under a `proxy` entity every static piece is baked about the entity's origin
(one-piece clusters too), and everything under it leaves at one distance `D`:
clusters get a cull level at `D`, what was not merged (or moves) a cull level at
`D` plus its distance from that origin, and the proxy appears at `D`, measured
from the same origin as the clusters: one frame, no hole.

The mesh is the static pieces' lightest levels, less triangles under the ground
below the entity, inside an interior cell's box, or reached from none of sixteen
fixed outside directions, then simplified (ADR 0132's simplifier). Colors are the
vertex colors times the palette, tint and the texture's mean; no texture.

- `proxy: Auto`: the error is the radius over 50 (5 cm to 50 cm), and `D` is
  where that error is one pixel of the nominal picture, plus the radius. The
  error allowed, not the one measured, since the faces and colors dropped are
  not in the simplifier's measure.
- `proxy: At(d)`: the error that is one pixel at `d`.
- `proxy: Model("models/x", d)`: an authored model in its place.

A proxy of casters casts by `ShadowCast::Auto`: a blob on the consoles, its
mesh in the PC's map.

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
