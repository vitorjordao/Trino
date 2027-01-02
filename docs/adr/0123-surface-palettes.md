# ADR 0123: Surface palettes — one material, the vertex chooses the surface

Status: accepted (January 2027). Issues #367 and #188 (ground layers). Formats: `TPAL`
v1 (`surfaces/<name>`), TMDL section `SURF`, `TSCN` 24.

## Context

A district of buildings shares a few surfaces (plaster, brick, stone, timber). With one
material per surface each facade is several draws; `SurfaceLayers` (ADR 0047) holds four
textures and takes its weights from `COLOR_0`, which also carries the tint. The Witcher 3's
architectural material (a texture array and vertex colors that choose from it) is the model.

## Decisions

### 1. The asset is a palette, the vertex names an entry

`assets/surfaces/<name>.palette.ron`, declared in the manifest as `[palettes.<name>]`
(`file` relative to `assets/`), logical path `surfaces/<name>`. Up to 16 entries and 4 tint
groups; a tint group is one of the draw's four color slots, so an instance's colors are
`ModelParams::palette`, which exists and keeps `ModelParams` at its size.

Each entry states its `index` (0 to 15, unique, gaps allowed), which is what a vertex
holds. Reordering or renaming entries changes no baked byte, and removing one a model still
names fails the bake with the index, the vertex count and what the palette has. A position
in the list would have made both silent.

An entry may ask for `untile` (a second, turned read mixed in by the variation's noise) and
`project` (read on the axis plane nearest the surface's normal, `span_m` a repeat, and not
by the model's coordinates); `dirt_project` does the same for the dirt.

Every texture of a palette has one size (a power of two, 4 to 4096): the first entry's
color. A different one fails the bake with the entry's name. The maps are one texture per
entry (normal x and y, roughness, height), named as `maps` or packed by the bake from
`normal`, `orm` and `height`; a missing part is flat, matte and level.

`palette_only = true` on a sprite keeps it out of every platform's sprites, so a palette's
large masters are not stored twice and never reach a console.

### 2. PC and Web: `TPAL` and two arrays of layers

The bake writes the table (`trino_core::palette`: parameters, per entry the mean color and
tint group, the layers' handles) and one blob per layer: `surfaces/<name>/color/<i>` and
`.../maps/<i>`, `<i>` the entry's index (and `surfaces/<name>/dirt`, of a size of its own), a `TBCS` file (BC7, or BC1 for color with `color_format: "BC1"`) on the PC,
a KTX2 file (UASTC, or ETC1S) on the Web, each with its mip chain. A layer is an ordinary
blob, so loaders, bundles and the Web pack needed no change, and it is not uploaded as a
sprite.

The array has one layer more than it has entries when that number is 1 or a multiple of 6
(`array_layers`): the OpenGL backend reads a square array of six as a cube map, and one
layer as a plain texture (ADR 0084). The padded layer names the last entry's, so no file is
written for it.

### 3. The mask is its own TMDL section

`SURF` holds the palette's id (the model's own: a renderer needs no material to know which
arrays to bind, and a material that names another palette is told) and four bytes per
vertex: entry, dirt, occlusion (255: none) and one free value.
`COLOR_0` keeps meaning color. The source, in order: the scalar attributes `_ENTRY`,
`_DIRT`, `_OCCL`, `_WET` (Blender exports custom attributes as float scalars); a `_SURF`
four-component attribute; with `surf = "color1"`, the second color set as the Witcher
paints it (red occlusion, green entry in steps of 16, blue dirt; the stored values are read
as they are); else entry 0. A value more than 0.01 from a whole entry fails the bake with
the count, as does a vertex naming an index the palette lacks: a rounded entry is another
surface.

A palette model keeps its texture coordinates (a glTF without `TEXCOORD_0` is refused by
name), takes no `_SLOT` colors and no toon outline: those use the vertex stream and the
color slots the surfaces need.

The values are read only when the model names a palette, so a model without one bakes byte
for byte as before.

### 4. Consoles take the mean color at the bake

A console's bake writes no `SURF`. Each vertex color is `COLOR_0 × entry mean × dirt ×
occlusion` (8-bit, in display space, as the consoles modulate), where the dirt factor is the
mean over the dirt texture of what the vertex's dirt value lets through. `SLOT` holds the
entry's tint group, so the console's existing palette draw recolors the model. The tints are
not baked in: a draw that should show the palette's own colors passes them in
`ModelParams::palette`. The PC bake writes the same mesh as the twin its console profiles
draw (the `graded` column of the index, ADR 0033).


### 5. PC and Web: one shading family with the surfaces

A palette draw is a pipeline variant of the surface family (ADR 0121) with its own group 1
layout: the arrays, the dirt and the palette's numbers stand where a surface's maps do. A
game without palettes builds no pipeline it did not build before.

Each triangle names its three surfaces flat, so entries 0 and 3 meet without 1 and 2
between them. On the GPU T&L path they ride a vertex stream of their own (location 15, 8
bytes per corner: the three indices, the tint set, the corner's weights, dirt and
occlusion); WebGL2 has no seventeenth attribute, so a palette receiver takes no second UV
set. The CPU path draws a per-corner copy of the mesh with two extra passes for the
weights and carries the flat number where the draw's gloss was: a palette draw has no
detail layer, alpha cutoff or emissive. A mesh past 21 845 triangles is refused.

The blend is by height: a surface's score is its share plus its height times `blend`,
faded out where the share is small, so a surface that has no share never shows.
An entry's `gloss` multiplies what its roughness map gives, and the product stops at a
mirror's (1): a gloss past it is no lobe the light terms know.

Tints are `ModelParams::palette`, interned into 32 sets a frame; set 0 is the file's own.
A 33rd set draws as set 0, is counted (`PcFrameTimes::palette_tints_refused`) and panics in
strict mode. A prefab instance gives a part its own tints with the override's `palette_tint`,
the whole list in place of the part's.

A draw the palette can't shade (no light set left, toon, a liquid) takes the mean of its
corners' surface colors in its tints. The mesh is walked once for each palette
(`PcFrameTimes::palette_means`) and the sums by tint group are kept until either is uploaded
again.

A palette file edited outside reaches the open editor and the scene player: the resolver
hands the draw the file's tints, so a library that kept the old ones would draw them over the
new bake.

A palette material with `parallax` (ADR 0122) marches the palette's own heights, the two
heaviest of a triangle's three, once; every surface is then read at the shifted point. The
march's numbers are a uniform where a surface's fourth slot would be, and the draw's texture
key keeps the material's surface id for it, so its pipelines, `write_depth` and the views are
those of any marched surface. On the strip of `relief_edges` it marches nothing, by whole
triangles (ADR 0124 §6). A palette without a parallax links no march. The depth views read the shown point; `density` reads the array
layer that counts most at the pixel, at that surface's tiling (the draw's own texture is the
white texel).

Parallax over a fourth or a projected layer slot is not marched: the march reads three slots
by the mesh's UVs. `scene check` refuses the material, and the renderer draws it without the
parallax.

A warm-up asked before the first palette was loaded does not promise its pipelines. When one
comes, those requests build the palette's pipelines for what frames draw with then (samples,
scene format, linear light or not, blend format), not for every setting they name; another
builds at its first use. A warm-up asked with a palette loaded, or before the first frame,
builds all it names. In a browser on software WebGPU the whole set cost the frames after a
level's first palette upload about 100 s. A frame without a model says nothing of what a
level is drawn with: until one comes after the last request (a level that loads under a
loading screen or a story's panel), and wherever that request names a light, its light and
its blend count too.

### 6. A palette only console models name costs the PC nothing

`Manifest::palette_bakes_for`: on the PC and the Web a palette's arrays are not baked (and
not in the memory report) when models name it and `platforms` leaves all of them out there.
A palette no model names is baked, so that it can be looked at while it is written.

The consoles' own pictures come from such a palette. `models/selftest_palette` (five squares,
`tools/palette_wall.py`, `platforms = ["n64", "3ds"]`, group `selftest_palette`) names three
entries of `surfaces/selftest-console`; the N64 and 3DS self-tests draw it in their bake's
mean colors, probe each square (`castle64::palette_mean::picture`) and keep the
frame as `tests/golden/{n64,3ds}/palette_mean.png`.

### 7. The editor writes the same file

The palette panel (Assets › Materials) edits the fields of `*.palette.ron`; there is no
second store. A change is written when the interaction ends, over the file's own text
(`PaletteDef::to_ron_over`), so comments and layout stay; a comment that can't be kept is
named in the Console. Three rules keep it from destroying work: nothing is written over text
the panel has not read, over a file that does not parse, or while the file's own validation
refuses the change (it is said beside the field). An edit from outside is taken as it is and
clears the panel's undo history. Undo and redo are the panel's, apart from the scene's.

A tint group renamed in the panel renames the entries that name it; a scene's
`palette_tint` is another file and is left to `scene check`. A surface's `index` is shown
and not edited: it is what every painted vertex holds.

## Ground layers (#188)

- A fourth slot, weighed by the control's alpha (1 where `untile` takes it, or without a
  control) times the vertex alpha with `vertex_weights`; that alpha is then no opacity. Its
  numbers ride the rows of the layers' uniform that only a liquid used.
- A slot lies on the UVs, on the world seen from above (`World(tile_m:)`) or on three
  planes weighed by the fourth power of the normal (`Triplanar(tile_m:)`). A projected slot
  does not scroll.
- `waterline: true` in `layers:` with `Renderer::set_waterline(Some(y))`: below `y` the
  surface keeps 0.55 of its color and shines at least 0.8, over a 5 cm edge. It is opt-in
  per set, so a game's other layered draws keep their pipelines.
- Layers and water blocks are written in material files, and a scene entity gets them by naming
  a material (#188 point 5): there is no `layers` or `water` block on an entity. That is the
  chosen way, so a surface is described in one place.
- A set with any of the three takes the surface path (`SurfaceLayers::is_extended`): lit
  draws only. An unlit draw, or quality `surface: Off`, draws the three UV slots alone.
- `TSCN` 24, v23's layout: written when a set has a palette or one of these.
- The three are in the shaders of the sets that have one alone (`surface::Fill::Ground`,
  `surface_ground.wgsl`), as the march is in a parallax's (ADR 0122): a surface of three slots
  by the mesh's UVs links nothing of them, and no pipeline of theirs is built before such a set
  is seen. A warm-up asked before the first one builds them for what frames draw with then, as
  it does a palette's.

## Cost

1080p, 4x MSAA, Radeon Renoir iGPU (RADV), a wall covering the picture, the median of six
alternated rounds of 120 frames (`platform-pc/tests/palette_bench.rs`, ignored):

| Wall over the whole picture | GPU ms | over one texture |
|---|---|---|
| one texture | 3.29 | |
| palette, one surface | 4.02 | +0.73 |
| palette, two surfaces | 4.28 | +0.98 |
| palette, three surfaces | 4.73 | +1.44 |

The first surface pays for what the one-texture wall does not do at all (the maps, the
normal, the height blend's weights); the second blended surface added 0.25 ms and the
third 0.46 ms. Timings of one machine, not gates.

The ground layers of #188 on the same machine and picture (2027-01-02, a wall over
the whole picture, every slot painted fully, `platform-pc/tests/layers_bench.rs`,
ignored):

| Wall over the whole picture | GPU ms |
|---|---|
| three slots | 3.46 |
| four slots | 3.23 |
| four slots, one seen from above (`world`) | 3.29 |
| four slots, one from three sides (`triplanar`) | 3.66 |
| four slots, half under a waterline | 3.25 |

So a slot from three sides added 0.43 ms over four slots on the UVs. One from above
(+0.06 ms) and the waterline (+0.02 ms) are within the rounds' spread. A fourth slot,
a projected slot or a waterline puts the draw in the ground's own pipeline; three
slots on the UVs, in the other one, drew this wall 0.23 ms slower than four, and why
was not looked into. The consoles and WebGL2 were not measured here.

Ten houses with ten tints, against ten materials:

- Draw calls: 1 with the palette, 10 with ten materials (ten textures over ten instanced
  copies; `tinted_copies_are_one_draw_and_a_33rd_set_is_counted`).
- Texture memory on the PC, three surfaces of 512 × 512 with their chains
  (`palette inspect`, `texture report`):

  | | bytes |
  |---|---|
  | three materials: BC1 color, BC5 normal, BC1 ORM | 2 097 120 |
  | palette, BC7 color (the default) | 2 097 120 |
  | palette, `color_format: "BC1"` | 1 572 840 |

  The palette holds no metalness or occlusion texture: metal is none, and occlusion is
  per vertex.
- Pipelines (`pipes=`, everything warmed): 240 on the base and on this branch without a
  palette, 360 once a palette is loaded; drawing it then builds none
  (`a_palettes_pipelines_are_built_once_one_is_loaded`).

Shader statistics (RADV Renoir, `RADV_DEBUG=shaderstats`, commit `e4a95e78` against
`6b14696c`). The plain mapped surface did not grow: one frame of the street builds it
at 1330 instructions, 6940 B, 64 VGPRs and 4 waves on both, and the other surface variants are
the same on both too. The palette's own variants, which only a palette draw builds:

| Fragment shader | instructions | bytes | VGPRs | waves |
|---|---|---|---|---|
| the plain mapped surface, for scale | 1330 | 6 940 | 64 | 4 |
| palette, no march, base tier | 1102 / 1147 | 5 672 / 5 984 | 84 / 116 | 3 / 2 |
| palette, marched, base tier | 3012 / 3077 | 15 824 / 16 192 | 124 / 120 | 2 |
| palette, no march, linear tier | 1503 / 1521 | 7 728 / 7 860 | 84 / 116 | 3 / 2 |

(Two numbers: the two entries each is built with.) The marched palette is the heavy one: 2
waves, and 2.7 times the instructions of the unmarched.

**In a browser** (WebGL2 at 1080p on the Renoir iGPU, GPU time;
[how](0118-old-street.md#a-features-time-in-a-browser)): eight layers over the whole picture of a
three-surface palette took 2.1 ms more than the same eight with one texture (two of the four rounds
gave a time). The one-surface palette: not measured, the timer queries of its windows were
discarded.

**On a street that already draws instances** (the old street, 2027-01-02,
[table](../OLD_STREET.md#a-surface-palette-and-painted-masks-measured-and-left-out-367-372)):
a palette saved up to 36 of 296 draws and at most 0.5 ms of CPU, and added GPU time where it
covered the picture (0.4 to 0.6 ms with the upper walls on it). Draws do not fall per house
there: a part's copies are one call already, so what a palette merges is a part's material
ranges and its tints. It was not adopted.

A palette has no `groups`: it is in the boot group, so every game that shares the manifest
loads its arrays.

## Changes of level

A palette draw dissolves in a change of level of detail as any opaque draw does (ADR 0132),
whatever the other level is. The GPU path and the base tier's CPU path have their own place
for the cut; in the linear tier the share rides over the triangle's flat number (bits 17 to
22, `pal_share`), which the surfaces (bits 0 to 11) and the tint set (12 to 16) leave free; bit
23 says a triangle of `relief_edges`' strip (ADR 0124 §6).

## Limits

- The consoles and the PC's console profiles draw the mean colors: no blend between
  surfaces beyond the vertex colors', no dirt pattern, no maps.
- Depth pipelines of a palette are built only for a palette surface with `write_depth`.
- A palette draw is not wet below a waterline (`Renderer::set_waterline`), which ground
  layers and surfaces with maps are.
- A game's `surface` setting at `Off` turns a material's maps and layers off; it does not
  turn a palette off, whose surfaces are the model's colors.
- A palette draw the renderer cannot shade (a toon ramp or a liquid over it, or no light
  set left in the frame) is drawn with its own texture in the mean of its surfaces' mean
  colors: one color for the whole model, where a console has one per surface.
- The editor's panel does not renumber a surface (`index` is what the vertices hold; the
  file does it), does not follow a tint group's rename or removal into a scene's
  `palette_tint` (`scene check` names those), and drops a change its validation still
  refuses when the editor closes (the panel says it is not saved). The format has no
  normal-strength or roughness number: roughness is the ORM texture's, and `gloss` is the
  one number per surface.


## What was rejected

- **A weight per surface in vertex colors.** Sixteen weights do not fit, and `COLOR_0`
  would stop being color.
- **A new index kind for the layers.** Every loader and packer would learn it for nothing:
  a blob already reaches the host by its handle.
- **Dirt times the mean dirt color.** The factor is taken per vertex value instead, so a
  console's dirt follows the texture's alpha as the PC's will.
