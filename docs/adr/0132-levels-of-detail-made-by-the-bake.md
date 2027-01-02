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
- **A skin slides too, and the slides add up.** What each corner's weights change by, times how far apart
  the two places are, is summed over the collapses a point goes through, held to the error and told with
  it. Corners are compared, not points: where an arm and a torso share a place, no triangle of the one
  takes a corner of the other. A rigid joint is never changed for another.
- **A heap of small parts stays a heap.** A loose part smaller than the error may go, the smallest first,
  up to a quarter of its submesh's surface and no more than four squares of the error in any place
  four errors wide. One pebble lost is a pixel; the gravel of a path is the path.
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
more per level. `lock` is `borders` (the default: open edges and the points around markers stay, and
the outline in the plane of a marker named `snap.*`, a kit's socket, facing its +Z),
`all` (also where normals, colors or the texture break), `sockets` (the markers alone) or `none`.
A per-vertex `_LOD` (0..1) locks a point at 1 and makes it cost more below.

A wall with thickness has no open edge. Two of them at different levels meet without a gap where
each has a `snap.*` marker on the face they share, or under `lock = "all"`, or with `_LOD` at 1
there. A capped part with none of the three may part from its neighbor by the error, about a pixel.
A socket holds what is within 1 mm of its plane. `model inspect` warns of one with no edge of the mesh
along that plane, and says how far off the nearest is: a corner that only touches it ends nothing.

A level that is no lighter than the one before it is never drawn (`useful_levels`). `model inspect`
warns of it, and a console's image leaves it out (`console_models`); a scene that names it by hand
fails the build. A level no scene asks for stays in, since code may draw it: `assets check` tells.

A model and its levels are units of the bake record of their own, so an edited error bakes one level
again. They read their master and trace its occlusion once (`ModelSources`).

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
platform that bakes the same mesh; the renderer that draws moves it. Where a console has a master of
its own, its levels and their errors are that mesh's (`platform_model_facts`), while the boxes that
colliders take stay the PC's, the same on every platform, a level's too when an entity names one. No level starts before the one it follows:
an impostor's reach is not its mesh's, and in a small picture it came first.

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
for a game that wants them. What a picker remembers is a `LodState` (four bytes: two of them say
whose it is, so an entity born in a dead one's slot starts anew): `NodeOpts::lod` for
`draw_nodes_opts`, and a slot of `LodStates` for `EntityStore::draw_in_opts`. `LodStates::none()` is
none at all, and not an `Option`, whose float the N64 may read before the test. It is presentation: never hashed, never
in a snapshot's decisions. One set serves one view: a mirror drawn with the screen's would take it
for a camera that jumps.

The editor's views keep no such state: they draw the same picture whatever was drawn before.

### 5. A quarter of a second between two levels

Where `Renderer::set_lod_fade` answers true (the PC's native profile and the Web), both levels are
drawn for 0.25 s. Each pixel belongs to one of them by a 4x4 order (`LodFade::has`), 15 shares from
one to the other, so depth, light, fog and shadows need nothing of their own. The share travels in
bits that were free: the GPU instance's padding, the cut's word on the CPU path. The maps of the sun
and of the marked lamps are cut the same way.

- A draw that blends, water and a liquid fade by their opacity instead: dither over a blend shows.
- An outline hull is drawn whole by the level that leads, and a blob shadow by the one that comes.
- A level reached while two others change waits for them: a fast camera crosses one pair at a time.
- Nothing is fading in most frames, and then nothing is different: the same draws, the same pipelines.

The consoles change at once, with the same 10 %: their code has no fade in it (`LEVELS_FADE`).

### 6. What is told

`model inspect` lists each level's triangles, bytes, error and start per platform (also `--json`),
`scene budget` the triangles drawn against the full meshes' by each platform's own levels, `assets report` counts the levels' RAM
as it counts any model's. In the editor: Model › Levels of detail writes the manifest, and an
entity's LOD section shows the made levels beside the ones written by hand.

### 7. Impostors keep the texture

An impostor is drawn under the textures baked into its model, its submeshes' too, with their holes
cut out. The hash in its table covers those textures, so an edit of one makes it stale. An impostor
of a model without any keeps its bytes.

Its settings may also name `material` and `materials` (`--material` on `impostor new`), as a scene's
entity does: each submesh is drawn with the material's texture, tint, shading, glow and sides, and
the hash covers what they say. Settings without them keep their hash. Surface maps and layers are
not baked into an impostor.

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

## Measured

The street of #361 at 1920x1080, every model with `lods` at 4, 12 and 40 mm
(`xtask/tests/lod_scene.rs`): from the street's camera 424,332 triangles become 281,394 and the
picture moves by 1.11 of 255 on average; from above 424,370 become 249,338. Its six cameras keep
between 59 % and 92 % of their triangles.

The showcase's and castle64's models, each level from where it starts
(`crates/platform-pc/tests/lod_levels.rs`): at most 2.04 of 255 on average and 1.71 % of the
object's pixels with nothing like them one pixel around. Three small round things of a few hundred
pixels are further off, up to 21.72 and 11.17 %: their outline holds, and the one broad gradient of
light their few triangles carry does not.

**The levels' and the fade's time** (#376). The old street at High, 1920 × 1080, native PC
(Radeon Renoir, 2027-01-02), cameras street / wall / threshold / inside: without its levels the
GPU frame is 1.2 / 0.4 / 0 / 0.3 ms longer (489,275 triangles against 366,733 at the street, 19
draw calls fewer). With every levelled item between two levels at once (948 drawn twice at the
street camera, a worst case no walk gives) it is 13.4 / 15.2 / 16.3 / 10.6 ms longer, about
14 µs an item; a real change of level is a few items for a quarter of a second.

**In a browser** (2027-01-02, Chromium 153, WebGL2 over ANGLE's Vulkan on a Radeon Renoir iGPU, 1920 × 1080, the
GPU time of each frame by a timer query, off and on alternated in one page over four rounds of
40 frames. The GPU clock was not pinned (400 to 1600 MHz sampled).) At Medium the levels save 7.1 ms at the street camera (rounds 2.4 to
8.1) and 2.4 ms at a wall (0.5 to 4.4); the same worst-case fade costs 15.0 and 13.4 ms.

## Consequences

- A project without `lods` bakes the bytes it baked to before (`no_lods_golden.rs` holds their hash on
  the four platforms, written by the engine of 88fe6c0c), and a scene without `Auto` keeps its version.
- A level costs its bytes on every target that loads the model: on the N64, in its group, in RAM.
  A level of a model with a skeleton repeats the skeleton and the clips.
- The code costs the N64's image 392 bytes of `.text` and gives back 68 of `.rodata`, in a game that
  asks for no level too: `Auto` and the picture's lines are in every picker. The 10 % band and the
  states are in the image only of a game that passes some (`NodeOpts::lod`, `draw_in_opts`). (The
  static library of the N64's app linked on the host: 1,392 and 72, with #365 on both sides, less the
  1,000 bytes that taking the states and a second sine out gave back, and 4 of `.rodata` more.)
- Double draws last a quarter of a second for each object that changes.
