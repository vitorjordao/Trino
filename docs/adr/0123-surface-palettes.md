# ADR 0123: Surface palettes — one material, the vertex chooses the surface

Status: accepted for the asset side (January 2027). Issue #367. Formats: `TPAL` v1
(`surfaces/<name>`), TMDL section `SURF`. The PC and Web shading is the next part of the
issue and is not in the code yet: until it is, a palette model draws on the PC and the Web
with its vertex colors and base texture alone.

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

Every texture of a palette has one size (a power of two, 4 to 4096): the first entry's
color. A different one fails the bake with the entry's name. The maps are one texture per
entry (normal x and y, roughness, height), named as `maps` or packed by the bake from
`normal`, `orm` and `height`; a missing part is flat, matte and level.

`palette_only = true` on a sprite keeps it out of every platform's sprites, so a palette's
large masters are not stored twice and never reach a console.

### 2. PC and Web: `TPAL` and two arrays of layers

The bake writes the table (`trino_core::palette`: parameters, per entry the mean color and
tint group, the layers' handles) and one blob per layer: `surfaces/<name>/color/<i>` and
`.../maps/<i>` (and `surfaces/<name>/dirt`, of a size of its own), a `TBCS` file (BC7, or BC1 for color with `color_format: "BC1"`) on the PC,
a KTX2 file (UASTC, or ETC1S) on the Web, each with its mip chain. A layer is an ordinary
blob, so loaders, bundles and the Web pack needed no change, and it is not uploaded as a
sprite.

The array has one layer more than it has entries when that number is 1 or a multiple of 6
(`array_layers`): the OpenGL backend reads a square array of six as a cube map, and one
layer as a plain texture (ADR 0084). The padded layer names the last entry's, so no file is
written for it.

### 3. The mask is its own TMDL section

`SURF` holds four bytes per vertex: entry, dirt, occlusion (255: none) and one free value.
`COLOR_0` keeps meaning color. The source, in order: the scalar attributes `_ENTRY`,
`_DIRT`, `_OCCL`, `_WET` (Blender exports custom attributes as float scalars); a `_SURF`
four-component attribute; with `surf = "color1"`, the second color set as the Witcher
paints it (red occlusion, green entry in steps of 16, blue dirt; the stored values are read
as they are, and a green between two entries is rounded and counted by `model inspect`);
else entry 0. A vertex naming an entry the palette lacks fails the bake with the count.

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

## What was rejected

- **A weight per surface in vertex colors.** Sixteen weights do not fit, and `COLOR_0`
  would stop being color.
- **A new index kind for the layers.** Every loader and packer would learn it for nothing:
  a blob already reaches the host by its handle.
- **Dirt times the mean dirt color.** The factor is taken per vertex value instead, so a
  console's dirt follows the texture's alpha as the PC's will.
