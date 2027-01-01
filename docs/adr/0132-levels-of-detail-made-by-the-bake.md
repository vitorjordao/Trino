# ADR 0132: Levels of detail made by the bake

Status: accepted (January 2027, #376, part of #381). Extends ADR 0009 §2 (chains and impostors) and
ADR 0023 (`lod_bias`).

## Context

Every level of `model.lod` was a model somebody made. A kit of twenty parts in three variants has
sixty models, and nobody makes a hundred and eighty more. The change of level was also hard: the
picker compared the distance with the level's start, so a camera breathing at a start flipped the
mesh every frame, and each flip popped.

## Decisions

### 1. Our own simplifier, in Rust

`crates/asset-pipeline/src/simplify.rs` is a quadric edge collapse with attributes. The issue
proposed `meshopt`; it was left out for the bytes. A bake must give the same file on Linux, Windows
and macOS, and a collapse order flips on one unit in the last place. A C++ library is compiled by
three compilers in our CI, one of which fuses multiply-adds by default. Rust never contracts, and
the file uses only `+ - * /` and `sqrt` in `f64`: no trigonometry, no hash map, no thread, ties
broken by integer indices. `two_bakes_same_bytes` holds the hash of ten levels of five models (the
showcase's, castle64's and the lamplighter), which the three systems of CI compare with. It holds the
mesh with its skeleton. The clips beside them and a placeholder's sphere take the system's own sine, as
they did before there were levels.

- **A point only moves onto a neighbor.** No level has a place the full mesh does not have, so its
  skin weights, markers, baked occlusion and slots come with it, and two parts of a kit still meet
  where they met.
- **Quadrics give the order, samples give the verdict.** Each corner and each face's middle of the
  full mesh is a sample, handed from the triangles that go to those that stay. A collapse that takes
  a sample further than the level's error is refused. The worst sample is what the level reports:
  a measure in metres, not an estimate from the quadrics.
- **Shading counts, in metres too.** How far the texture slides counts as it is; a normal turned by
  one radian counts 5 cm and a color channel's full range 25 cm, never more than the width of the
  patch that has them. So a 1 cm chamfer lost is a 1 cm error however far it is turned, and a
  wall's painted band is not lost for nothing.
- **Order of sacrifice.** It follows from that: chamfers are small and go first, displaced edges
  next, and the outline last, since it is the surface itself that moves.

What a wall was cut for and does not need is lost: one cut finer only for vertex light keeps those
cuts only while its shading differs across them. The `_LOD` attribute protects them.

### 2. `lods` in the manifest makes ordinary models

```toml
[models.wall_a]
lods = { levels = 3, error = [0.004, 0.012, 0.04], lock = "borders" }   # metres
```

The manifest's loader puts `models/wall_a.lod1..3` beside the model (`simplify::expand`), entries
like any other with a mark of what they come from. Every bake, group, memory plan, tier, report and
live reload therefore has them with no case of its own. `error` left out is 4 mm and three times
more per level. `lock` is `borders` (the default: open edges and the points around markers stay),
`all` (also where normals, colors or the texture break), `sockets` (the markers alone) or `none`.
A per-vertex `_LOD` (0..1) locks a point at 1 and makes it cost more below.

A level that is no lighter than the one before it is baked and never drawn (`useful_levels`), and
`model inspect` warns of it.

The bake's index keeps each level's measured error, so a level the bake record kept still says it.

### 3. Where a level starts

A level is drawn from where its error is one pixel. For the nominal picture of 1080 lines under 60
degrees:

```
distance = error · scale · 1080 / (2 · tan 30°) / pixels,  start = distance · lod_bias · lod_view + reach
```

`reach` is how far the object goes from its origin: its nearest point, not its middle, is where the
error shows. `Renderer::lod_view()` is 1 for the nominal picture and follows the picture's lines and
the camera's angle (`trino_core::scene::lod_view`): an N64's 240 lines draw a level from two ninths
of the distance, and a narrow lens from farther. The distance in the file is the same for every
platform; the renderer that draws moves it.

In a scene, `lod: Auto` (or `Auto(pixels: 2.0, cull: 300.0, impostor: "impostors/x")`) asks for it.
Levels written by hand keep their distances, moved by `lod_bias` alone as before. A generated level
is drawn under its model's own materials, each part under its own; a level of another model is not.

`Lods::Auto(&'static [(LodLevel, f32)])` carries the reach beside each level. In a baked scene
(TSCN v27, written only for a scene that has one) such a level's distance is stored negative and its
reach takes the place a mesh level leaves empty in the record.

### 4. Ten percent to come back

The picker knows which level it drew: a level once drawn starts 10 % nearer (`LOD_RETURN`). A
camera oscillating by 1 % changes level at most once. Inside that band the error may be up to 1.11
pixels. `SceneNode::lod_from` and the other pickers that ask nothing of the past stay as they were,
for a game that wants them. What a picker remembers is a `LodState` (two bytes): `NodeOpts::lod` for
`draw_nodes_opts`, and each slot of an `EntityStore`. It is presentation: never hashed, never
in a snapshot's decisions.

The editor's views keep no such state: they draw the same picture whatever was drawn before.

### 5. A quarter of a second between two levels

Where `Renderer::set_lod_fade` answers true (the PC's native profile and the Web), both levels are
drawn for 0.25 s. Each pixel belongs to one of them by a 4x4 order (`LodFade::has`), 15 shares from
one to the other, so depth, light, fog and shadows need nothing of their own. The share travels in
bits that were free: the GPU instance's padding, the cut's word on the CPU path. The maps of the sun
and of the marked lamps are cut the same way.

- A draw that blends, water and a liquid fade by their opacity instead: dither over a blend shows.
- An outline hull is drawn whole by the level that leads, and a blob shadow by the one that comes.
- Nothing is fading in most frames, and then nothing is different: the same draws, the same pipelines.

The consoles change at once, with the same 10 %.

### 6. What is told

`model inspect` lists each level's triangles, bytes, error and start per platform (also `--json`),
`scene budget` the triangles drawn against the full meshes', `assets report` counts the levels' RAM
as it counts any model's. In the editor: Model › Levels of detail writes the manifest, and an
entity's LOD section shows the made levels beside the ones written by hand.

### 7. Impostors keep the texture

An impostor is drawn under the textures baked into its model, its submeshes' too, with their holes
cut out. The hash in its table covers those textures, so an edit of one makes it stale. An impostor
of a model without any keeps its bytes.

## What was left out

- **A target of triangles** in the manifest: `SimplifyOptions::target_tris` exists for tools. A
  count says nothing of what is lost.
- **Levels per submesh** (ADR 0059): a level keeps the submeshes of its model and its materials.
- **A share per sample under MSAA.** The issue asks for the coverage mask where it exists. Each pixel
  goes whole to one of the two levels instead, all its samples with it, so none is counted twice or
  left empty, and the change has fifteen steps rather than sixty. WebGL2 has no mask as a fragment's
  output. Elsewhere the change shares its pipelines with every texture that has holes, and those would
  write a mask in every frame for the sake of a quarter of a second; pipelines of its own would be
  compiled at the first change of level, which is a hitch.
- **A material's own texture on an impostor**: the texture baked into the model is the one drawn.

## Consequences

- A project without `lods` bakes the same bytes, and a scene without `Auto` keeps its version.
- A level costs its bytes on every target that loads the model: on the N64, in its group, in RAM.
- Double draws last a quarter of a second for each object that changes.
