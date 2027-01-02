# ADR 0125: Trim sheets — strips declared in text, checked against sheets and UVs

Status: accepted (January 2027). Issue #369. Format: `assets/trims/<layout>.trim.ron`
(version 1). No baked format: a trim sheet is a sprite and a model's UVs are TMDL's.

## Context

A trim sheet is a texture of horizontal strips that many models share: they tile sideways
along a strip and stay inside it across. The engine had nothing that knows where the strips
are, so a face across two strips, a sheet of another size, or a padding too thin for its mip
chain were found by looking at the picture.

## Decisions

### 1. One layout file, read by every tool

`(size, density, maps, strips: [(name, y, h, pad, use)], sheets: [..])` in
`trino_scene::trim`. The engine's check, `model inspect`, the editor and
`tools/blender/trim_tools.py` read this file; nothing else holds a strip position.

- A strip's `pad` rows are inside its `h`: faces use `y + pad .. y + h - pad`.
- `y`, `h` and the size are multiples of 4 (block compression).
- `maps: [normal, orm, height]` names the maps beyond color. Each sheet provides exactly
  those, written `(color:, normal:, ..)`; a sheet with color alone is a bare string. The names
  are the ones a material's maps use (ADR 0121), so no second mechanism appears. Two sheets
  with the same reliefs may name one map; a color sprite is one layout's, once.
- `use: Bevel` marks a strip whose rounding is painted in its maps: a chamfer of two
  triangles fills it, whatever its width.

Strips that make a layout reusable are each half the height of the ones before, with a last
row for odd parts (the `add-asset` skill).

### 2. Where a strip bleeds

Mip level `L` averages `2^L` rows on a grid from the sheet's top, and a bilinear sample at
row `v` reads the two level rows around `v / 2^L - 0.5`. `TrimLayout::bleed_level` returns
the first level where one of those rows belongs to another strip; for an aligned strip that
is `floor(log2(pad)) + 2` (pad 8: level 5; pad 4: level 4). The sheet wraps top to bottom.

A head-on surface shows level `L` with one texel per pixel at
`2^L * lines / (2 tan(fov / 2) * density)` metres, and trilinear filtering starts to mix it in
at the distance of level `L - 1`. `trim check` prints both (default: 60° vertical, 1080 lines
on the PC and the Web, 240 on the consoles). `xtask/tests/trim_bleed.rs` renders it: a
512 x 512 sheet, padding 8, a red strip between green ones on 270 lines. A hundredth of a
pixel inside the used rows the neighbour reads 0 of 255 at 7.3 m and 14.2 m (level 5 starts
to be mixed in at 14.6 m), 31 at 20.7 m (half a level in) and 61 at 29.2 m (all of level 5; a
quarter is 64).
The prediction is the level filter's alone, and the render uploads uncompressed texels. Block
compression mixes the rows of one block, which at level 1 covers 8 rows of the sheet, so a
compressed sheet whose strips are aligned to 4 only shares blocks before the printed level.
Align strips to `4 << L` to keep blocks apart down to level `L`; `doorway`'s are on 32.
The numbers are for a surface seen head-on. One seen at an angle covers more texels per
pixel along one axis: with anisotropy 1 it samples a coarser level and bleeds closer than
printed, and anisotropic filtering is what brings it back towards the head-on distance.
`trim check` says so above its numbers.

### 3. What is an error

`trim check`: strips outside the sheet or overlapping; a size or offset not a multiple of 4;
a sheet or map whose size or set of maps differs from the layout (a console or Web sheet may
be a power-of-two fraction of it); a strip whose left and right edges differ by more than
1.25 × the sharpest step between two neighbouring columns of it, plus 4 of 255 (a joint
drawn on the edge is like one inside); on a console, a sheet its texture memory cannot hold.
A layout that cannot be read is an error, in `trim check` and `model inspect` both. A
strip left with under 4 texels, or bleeding at level 0, is a warning, and so is one that
shares a 4x4 block with its neighbour on a smaller console or Web sheet in a block format.
`trim check` then runs the face rules below over the manifest's models that sample a sheet:
by the manifest's `texture` or `textures`, or by a material with a sheet that a prefab
gives them or a scene draws them with (overrides and the platform's variants included). It
does not follow a material a game's code sets, or one on the model of a LOD level.

The tiling rule finds a seam that stands out. One no sharper than the joints inside the
strip, or under 4 of 255, passes, and a sheet under 8 pixels wide is not judged.

`model inspect`, for a submesh whose texture is a color sheet of a layout (or with
`--trim <layout>` for any file): a face across strips, in padding, leaving its strip or on
none is an error naming the face and the strip; stretch over 1.25 and a density outside
3/4 .. 4/3 of the layout's are warnings. Bevel strips are exempt from the last two. A face
is a triangle, numbered in the loaded mesh's order (the glTF's, grouped by material when the
model has `submeshes`), with its centroid. Blender's `trim_report` counts polygons.

### 4. A sheet swap is a material swap

A sheet is a material's `texture`, so a prefab instance swaps it with the `material` override
it already has: no new field, no scene version. The Inspector shows "Trim sheet" on a model
that samples one and offers the layout's sheets and no other. A model with several submeshes
has one picker per slot on a sheet, written to `materials`. The pick is the project's material
equal to the current one with that sheet in everything, or a new file with that; another
surface that happens to use the sheet is never taken, and a file on disk is never written
over. A map the surface wore from the old sheet (the material's `maps`, or the manifest's
for the model, ADR 0121) is swapped for the new sheet's; any other map stays. The material
editor's Texture list offers a material's layout too, and a pick there takes the sheet's
maps the same way (Detail and liquid textures stay free).

`map_faces` keeps a row of quads straight only when it runs along `along`; a row across it
is unfolded, or mapped face by face when it bends and is too tall for the strip. It returns
the stretch and density warnings `model inspect` will give.

### 5. Consoles

The model's UVs do not change. Each console takes its own smaller sheet from
`assets/<platform>/` (the existing per-platform override). The N64 holds 64 × 64 at CI4, so
`trim check --platform n64` says which strips keep 4 texels. The shipped `doorway` layout:
64 × 64 CI4 is 2 080 bytes, the smallest strips keep 4 texels (3 used).

## Left out

- The shipped materials do not draw the normal map: the sheets' color already has the
  relief baked softly, and the light would count it twice. A material that does is lit through
  it: `xtask/tests/trim_doorway.rs` turns the light around a chamfer.
- No visual layout editor: a layout is a few lines of text, and `trim template` draws it.
- The sheet picker does not follow a prefab part whose whole model an instance replaced.
- No sheet picker on a prefab part whose model has several submeshes: an override holds one
  material, the whole model's. Swap on the entity, or in the prefab.
