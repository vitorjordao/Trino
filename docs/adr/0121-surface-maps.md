# ADR 0121: Surface maps: normal, occlusion / roughness / metalness and height textures

Status: accepted (January 2027, #365, part of #381): data textures in the pipeline, one interned
set per surface, both T&L paths in the base and the linear tier, `material.ron`, TSCN v23, the
`surface` quality level, `bake_light` for the consoles.

## Context

A draw had one color texture, one `gloss` and one `metal`. Everything finer than that had to be
geometry or paint. `docs/unity/MIGRATING.md` said "Normal map: not planned"; that was reversed
for the PC and the Web, the way ADR 0047 and ADR 0065 added layers and metal: a field that
refines the picture where there is the hardware for it and leaves the consoles' frame alone.

Two things were missing. Every texture was taken for sRGB color: levels averaged in linear
light, `auto` measured color error, KTX2 was written as sRGB. And a material had no field for a
map, nor a submesh one for a surface of its own.

## Decisions

### 1. `kind` says what a texture holds

`kind = "normal" | "orm" | "height" | "mask" | "nrh"` on `[sprites.*]`. Without it a sprite is a
color and its bytes, on every platform, are the ones it had.

| Kind | Channels | Levels | PC `auto` | Web | Measured by |
|---|---|---|---|---|---|
| `normal` | RG, green up (glTF) | vectors, renormalized | BC5, BC7, RGBA8 | UASTC | angle: mean and p99 |
| `orm` | R occlusion, G roughness, B metal | plain mean | BC1, BC7, RGBA8 | UASTC | worst channel's PSNR |
| `height` | R | plain mean | BC4, BC7, RGBA8 | UASTC | PSNR of R |
| `mask` | every channel it uses; R alone when green and blue are 0 | plain mean | BC4, BC7, RGBA8 | UASTC | PSNR |
| `nrh` | RG normal, B roughness, A height (#367) | plain mean | BC7, RGBA8 | UASTC | angle and PSNR |

- ADR 0017 left BC4 and BC5 out because wgpu has no swizzle for a *color* texture. The shaders
  that read these maps know their channels, so that reason doesn't hold here. The BC4 encoder is
  our own (`texture/bc.rs`): the library's gave other bytes from one of its versions to the next.
  Its blocks are read back with `bcdec_rs` in the tests.
- **BC7 of a data map goes through modes 4 and 5** besides the mode 6 that colors use
  (`texture/bc7_planes.rs`). Mode 6 has one line of colors for a block, and the occlusion, the
  roughness and the metal of a texel don't rise and fall together: one line left such a map at 22
  to 25 dB, and `auto` went to RGBA8. Modes 4 and 5 lay one channel apart on a line of its own.
  Colors keep mode 6 and the bytes they had.
- **A data map always has its levels**, so its sides are powers of two: `mipmaps = false` or a
  side of 300 fails the bake. Far away, one level of a normal map is noise.
- **Byte 128 is the middle** of a normal's channel: decoded `(v - 128) / 127`, written
  `v · 127 + 128`. With `v / 255 · 2 - 1` no byte is 0 and a flat map leans.
- KTX2 files of data are linear (the transfer function and the color space in the descriptor) and
  UASTC only: ETC1S gives a block two endpoints for all its channels, which bends normals. The
  file carries what its levels are averaged by in `TrinoMipAlpha`. A browser with BC7 or ASTC
  transcodes it (ASTC before the ETC2 that colors take); one with ETC2 alone takes RGBA8, four
  times the memory, for the same reason.
- The quality's limit for a normal is a mean angle: 2.0, 1.0 and 0.5 degrees for low, normal and
  high, and four times that for the 99th percentile. `max_angle` on the entry replaces it. It is
  twice that where no block holds two channels alone (the Web's KTX2, the packed `nrh`): the next
  format up is RGBA8, four times the download and the memory, for half a degree.
- Both are asked of the first level, as a color's are. A smaller level has the same bumps in fewer
  blocks and loses more: see the table.
- The quality's limit for the other maps is 25, 30 and 35 dB in the **worst** channel, 5 dB under a
  color's: a color's error is a mean over four channels, and the same loss in one of them alone
  reads up to 6 dB less.
- **The consoles bake none of them** (`SpriteDecl::bakes_on`). `texture inspect`, `texture report`
  and the editor then speak of the PC and the Web alone.
- `flip_green = true` turns a DirectX-style map. `texture inspect` says that a map looks flipped by
  asking which sign of green makes its slopes the slopes of some height, and how much of it is of
  unit length.

### 2. One id names a whole surface

`trino_core::surface_set::Surface` is the maps, the layers (ADR 0047), the detail texture and, for
the next two lanes, parallax (#366) and a palette (#367). `Renderer::surface(&Surface) -> LayersId`
interns it by value and answers an id tagged `0xC000`, beside the tags of layers, toon and liquids.

One id and not two, because maps, layers and parallax shade the same pixel in one function, a draw
has two bytes for it, and one id is one key of the bind group. `ModelParams` stays 144 bytes.
`SubmeshSurface::layers` is new: each submesh may name its own.

`Renderer::surface` answers the id of the plain layers for a surface without maps, and `NONE` where
`Caps::surface_maps` is false (the consoles, the PC's console profiles): the draw is then the base
texture's, and no code of this is in a console's image.

### 3. Where it is shaded

Per pixel, always, by two modules of their own (`renderer/surface.rs`, `surface.wgsl`), built at the
first draw that asks: a game without maps compiles nothing new and its frames keep their bytes. They
are copies of the base and the linear modules with their lighting call replaced, so a lamp, a shadow,
a reflection or a linear blend that those learn later arrives by itself; the replacement is asserted
when the module is made.

- **The frame** comes from the screen's rates of change of place and texture coordinate (Mikkelsen's
  surface gradients). No tangents in TMDL: the vertex stream has one attribute left. A mirrored or
  turned picture needs nothing. A mesh without texture coordinates ignores the surface.
- **Every source of slope adds up** as a gradient in the surface's plane: the normal map, the
  layers' relief, a height without a normal map. Then the normal is tilted once.
- **Occlusion** darkens the ambient and the reflection, never the sun nor a lamp.
- **Roughness and metal** scale the draw's own: the gloss used is `(1 - roughness) · maps.gloss`,
  the metal `blue · maps.metal`, through the formulas there were. No new light model.
- **Base tier:** the light arrives per vertex, so the surface takes it apart: the sun's share is
  judged again with the tilted normal, the ambient's with the occlusion.
- **A height alone is a relief** (`relief_mm`). With a normal map it does nothing until #366.

`trino_core::surface_set` is the reference, and `crates/platform-pc/tests/common/surface_ref.rs`
works a whole frame out of it, pixel by pixel.

### 4. Files

```ron
maps: (normal: "sprites/plaster_n", normal_scale: 1.0, orm: "sprites/plaster_orm",
       gloss: 1.0, metal: 1.0, height: "sprites/plaster_h", relief_mm: 0),
layers: (mask: "sprites/road_ctl", mask_repeats: 16.0, untile: true, relief_mm: 20,
         slots: [(texture: "sprites/cracks", scale: 0.5), (texture: "sprites/sand", blend: Height(sharpness: 0.8))]),
```

Both blocks are optional and absent from a file that doesn't use them; `MATERIAL_VERSION` stays 1.
`scene check` asks the manifest too: a picture that isn't declared, or whose `kind` is another,
is an error that says what to write where. So is a key of `[models.x] maps` that is no material of
the glTF, and maps on a model that bakes without coordinates. A material with maps in a project that
ships a console, whose color has no `bake_light`, is a warning.

**TSCN v23**, only for a scene with such a material, on the PC and the Web: 8 bytes of the
environment point at a table of sets (104 bytes each, each once). A submesh's record names its set
in spare bits; a whole model's has a small block in the place where the submeshes' records go. The
pack already holds the fields of parallax and palette. `BakedScene::surface_sets()` is the table,
and `scene::draw_nodes_surfaced(renderer, nodes, &view, sets)` draws with it; `draw_nodes` knows no
table and draws the base textures: such a node carries `LayersId::UNNAMED`, and the renderer says so
once. `BakedScene::draw(renderer, &view)` has the table at hand, `EntityStore::spawn_surfaced(renderer,
nodes, sets)` gives each entity its set. Exported code has `surface_sets()` beside `NODES`.

**The maps a glTF names** are not baked from the file: a picture has one name and one entry, in
the manifest. `[models.x] maps = { "<material name | #index | #default>" = { normal = "sprites/..",
orm = ".." } }` says which, `model inspect` lists what the file names, and a scene's entity without
a material draws with them. A model that has them and no texture keeps its coordinates on the PC
and the Web. `Renderer::draw_model` in a game's code does not know them: it says `layers`.

### 5. The quality level

`QualitySettings::surface`: `Off` (Low), `Medium` and `High` with the same maps today, the
step for parallax (#366). `Off` draws the layers alone, as they drew before: the same frame.
The graphics page (`GraphicsOptions`) has it as the `Surface maps` row, where the host offers
presets.

### 6. The consoles

`bake_light = { normal, orm, dir, ambient }` on the **color** sprite multiplies the occlusion and a
soft directional shade of the normal map into the color at the bake for the N64 and the 3DS, scaled
so that a flat open texel keeps its color. The master stays free of painted light. The PC bakes that
picture beside it (`<id>.graded.sprite`) for its N64 profile and the editor's N64 look, and the 3DS's
in its 3DS preview; a package for players has neither.

## Measured

How far each format bends a normal map's directions (degrees, mean / 99th percentile; 128×128,
`data_textures.rs::angle_table`):

| fixture (steepest slope) | BC5 | BC7 | KTX2 UASTC |
|---|---|---|---|
| plaster, 2 mm over 0.5 m (3°) | 0.00 / 0.00 | 0.11 / 0.64 | 0.15 / 0.64 |
| plaster, 20 mm (30°) | 0.65 / 1.64 | 1.19 / 2.85 | 1.52 / 3.73 |
| bricks, 10 mm (36°) | 0.24 / 1.80 | 0.55 / 4.22 | 0.64 / 5.02 |
| scratches, 4 mm (14°) | 0.32 / 1.43 | 0.62 / 2.63 | 0.82 / 3.53 |
| white noise, 5 mm (31°) | 1.25 / 2.68 | 2.09 / 4.89 | 2.92 / 6.36 |

`auto` at `normal` gives all but the white noise BC5 on the PC and UASTC on the Web; the noise goes to
RGBA8. Level by level, the bricks in BC5 lose 0.24, 0.58, 1.88, 0.77, 0.28 and 0.00 degrees. UASTC's
slowest search took over 10 s for one of these pictures and gave 0.06 degrees (1.52 to 1.46), where
the default does this whole table in 11 s: the default stays.

What they leave of the worst channel of the other maps (dB):

| fixture | BC4 | BC1 | BC7 | KTX2 UASTC |
|---|---|---|---|---|
| height: plaster | 47.2 | | 52.0 | 52.0 |
| height: bricks | 34.2 | | 45.6 | 48.0 |
| height: scratches | 40.0 | | 45.2 | 47.6 |
| orm: plaster, no metal | | 39.2 | 51.2 | 51.2 |
| orm: bricks and a grain | | 32.4 | 40.2 | 35.9 |
| orm: bricks and a strong grain | | 22.7 | 37.9 | 31.9 |
| orm: rusty iron, flat roughness | | 25.2 | 39.0 | 33.8 |
| orm: rusty iron, a strong grain | | 21.9 | 29.0 | 27.7 |

At `normal` (30 dB) the heights take BC4; the packed maps BC1 twice, BC7 twice and RGBA8 for the last.
With mode 6 alone BC7 left the last four at 34.7, 23.5, 25.6 and 22.4.

A bake of the engine's own project (606 files for the PC and the Web) has the bytes it had before.
The N64's image, linked from the Rust alone (`AGENTS.md`'s host proxy, the CI's nightly): `.text`
1 487 616 → 1 488 072 bytes, `.rodata` 138 074 → 138 158. The one new symbol is the trait's default of
`Renderer::surface`, 8 bytes; the rest is the linker's inlining falling another way.

Of the 88 frames `surface_maps.rs` compares with the reference (sets, lights, tiers, ways to draw, both
T&L paths, 40 106 pixels or more each), 82 have no pixel past 2 of 255 and the worst (a height alone, in linear light) has four, at 3.

Against the relief of the height it was made from, a normal map's wall differs by 0.148 of 255 on average
and 3 at most, where that relief moves the picture by 1.691 (base tier).

The cost of a wall that fills 1080p, with 4x MSAA and 1024 textures, on the integrated GPU (Renoir, RADV;
`surface_maps.rs::surface_maps_cost_at_1080p`): the scene pass by the GPU's own timer, medians, both tiers
in every round. The issue asks for at most 1.0 ms over the same draw without maps.

| Surface | base, ms | linear, ms |
|---|---|---|
| no maps | 2.11 | 2.44 |
| normal | 2.27 (+0.15) | 2.87 (+0.43) |
| normal + orm | 2.27 (+0.15) | 2.88 (+0.44) |
| 2 layers, untiled | 2.26 | 3.14 |
| the same + normal + orm | 2.84 (+0.58 over the layers) | 3.63 (+0.49) |

The GPU ran at 1.2 to 1.5 GHz of its 2.0 meanwhile, on a machine with other work. A slower clock makes all
of it dearer: in an earlier run that measured one tier after the other, the base tier without maps took 3.09 ms
and normal + orm 1.34 ms more, past the limit, while the linear tier took 0.67 ms more.

**In a browser** (2027-01-02, Chromium 153, WebGL2 over ANGLE's Vulkan on a Radeon Renoir iGPU, 1920 × 1080, the
GPU time of each frame by a timer query, off and on alternated in one page over four rounds of
40 frames. The GPU clock was not pinned (400 to 1600 MHz sampled).) the old street with its maps and parallax off is 0.5 ms cheaper at
the street camera and 0.3 ms at a house's wall, at Medium (a frame there is 8.9 and 7.2 ms).

## Consequences

- A floor, a wall or a tomb holds its grain and its ornaments in textures, and the base color has no
  painted light: alone it looks flat and pale.
- A scene file that exported submeshes writes one field more (`SubmeshSurface::layers`): export it
  again.
- A game draws its baked scenes' maps by `BakedScene::draw`, `draw_nodes_surfaced` or
  `EntityStore::spawn_surfaced`. An entity has one set: `EntityStore::draw` never had the surfaces of
  submeshes.
- A project with a data map has the surface pipelines built at the load (`PcRenderer::note_data_map`,
  called where a host uploads one), whatever scene comes first.

## Rejected

- **Tangents in TMDL:** 16 bytes a vertex, and the last vertex attribute.
- **A second id for maps beside layers:** two keys, two uniform slots and no byte to hold it.
- **Maps inside the base and linear modules** behind a branch: every game would compile and pay for
  the reads (ADR 0113 counts pipelines for that reason).
- **Data maps on the consoles:** the N64 has no second look-up to spare and the 3DS's bump unit
  would be a third light model. `bake_light` gives them the shade.
