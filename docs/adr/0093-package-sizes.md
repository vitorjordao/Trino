# ADR 0093: a package holds one form of each texture

Status: accepted (December 2026). Issue #309. A new form of the PC's baked `.bc` file, for packages.

## Context

- A Web bundle (`TBND`) held each texture twice: the KTX2 file the page reads, and in front of it the
  RGBA8 master. The page took the KTX2 file whenever there was one, so nothing read the master. The
  pack (`boot`) already held one of the two.
- A PC package held the BC blocks and the RGBA8 master. The runner read the master for two facts, not
  for its pixels: what the alpha is for (`SpriteAlpha`), and which chain of mipmaps the sprite asks
  for.
- The packager listed files. A pack or a bundle is one file, so nobody could say what the textures
  weigh.

## Decisions

### 1. Web: the KTX2 file alone

A Web bundle has one entry per texture: `SpriteKtx2` where the bake made one, `Sprite` (RGBA8) where no
browser format holds it (sides that are not multiples of 4, or `web = "RGBA8"`). The loose folder keeps
the masters; tools read them, and it does not ship.

**A browser that samples no compressed format gets every texture**, decoded from the KTX2 file to RGBA8
by the transcoder the page already has (`TextureTarget::Rgba8`). This is not new: it is what such a
browser got before, with the master beside it unread. So the raw copy bought nothing. The mipmap chain
is made from the decoded picture as the sprite asks (`mip_alpha`). It costs video memory (4 bytes a
texel instead of ½ or 1), not a texture. If the transcoder itself does not load, the load fails and the
page is told, as before.

The Web suite has a run for it: Chromium on WebGL2 with every compressed texture extension hidden from
the page (`chromium-webgl2-noblocks`), the whole self-test and the same golden frames.

Which browsers it is: the engine takes BC on WebGL2 only with all four of `s3tc`, `s3tc_srgb`, `rgtc` and
`bptc`, then ETC2, then ASTC. A GPU or driver without one of the four and without the others takes the
RGBA8 way.

**A lost WebGL2 context brings them back** (ADR 0091): the page reads the pack and each resident group's
bundle again, asks the new context what it samples, and transcodes every KTX2 file for that. Nothing on
the page keeps the texels in between. The suite takes the context away with a group up, with and without
compressed formats, and compares what every texture is given before and after (`textureLossCheck`).

`package web` refuses a bundle with a `Sprite` and a `SpriteKtx2` of one texture.

**A loader's trap.** Previews and blocks are entries that belong to the asset before them, and a KTX2 file
used to be one. Alone, it begins an asset. A loader that still takes it for a variant drops the second of
two textures in a row and says nothing. `Entry::begins_asset` is the one rule, for the page's loader and
the host's. Bundles baked before (both entries) still load.

**The module and the bundles go out together.** The reverse does not work: a module from before
this drops textures of a bundle from after it, and a tab opened before a new version is published asks for
its next group then. That tab has to be reloaded. `bundle::VERSION` did not go up: the layout of a bundle is the same.

### 2. PC: what the package's profile draws

| `[pc] profile` | A BC sprite in the package |
|---|---|
| `native`, `n64`, `web` | the blocks alone (`BakeOptions::for_pc_package`, `Blocks::Alone`) |
| `3ds` | the RGBA8 master and the 3DS preview, no blocks (`Blocks::Out`) |

The N64 look has always been drawn from the blocks; only the 3DS look reads the master. A development
bake keeps both files: one folder serves every profile and the tools.

A sprite of blocks alone is a `sprite` entry whose file is the `.bc`, with its own first bytes:

| Bytes | `TBCS` |
|---|---|
| 0..4 | `TBCS` |
| 4..16 | width, height, `BcFormat::code` (u32, little endian) |
| 16 | the chain: 0 none, 1 alpha is opacity, 2 alpha is data |
| 17 | the master's alpha: 0 opaque, 1 a mask, 2 blends |
| 18..20 | 0 |
| 20.. | the blocks: every level when there is a chain, else one |

The alpha class is written because compression moves alpha: a class taken from the blocks could send a
mask to the blended triangles. An engine before this one refuses the file (`bad sprite blob`) instead of
drawing something else.

**An adapter without BC runs the game**: the runner decodes the blocks to RGBA8 (`bcdec`), as it did
before, with one line in the log. We decode rather than refuse: the picture is the same, the decoder was
there, and refusing would take the game from a player whose only fault is an old driver. The cost is video
memory. There the renderer takes the alpha class from the decoded pixels, not from the file: a mask
whose alpha the blocks moved can be drawn as a blended texture.

`package pc` refuses an index or a bundle with blocks beside a master.

A texture the game must have exact on the PC says `formats = { pc = "RGBA8" }`, as before. The choice of
format did not change: `auto` measures each texture and keeps the smallest that reaches the threshold.
The BC7 encoder still writes mode 6 only, which is a matter of quality, not of this decision: the blocks a
package has are the ones the game already drew.

### 3. The packager says what each kind weighs

`package web` and `package pc` print, and give in `--json` as `kinds`, one line per kind: textures by the
form they ship in, music, sounds, models, fonts, each kind of blob (scenes, collision, UI, ...) and the
program. The numbers add up to the zip's files (its own headers aside).

A pack or a bundle is deflated as one stream, so an asset inside has no size of its own in the zip. Its
share is what it deflates to alone, scaled so that the parts make the file. A texture in two groups'
bundles counts twice: it is there twice.

## What it saves

Zips of the same projects packed before and after, the asset part (the program stood in by a small file, so
its size is not in the table):

| Project | Web | PC (native) |
|---|---|---|
| the castle64 template | 608,074 → 607,977 | 483,881 → 430,512 (−11 %) |
| the showcase template | 608,074 → 607,977 | 483,883 → 430,514 (−11 %) |
| the football template | 823,918 → 823,918 | 673,794 → 640,913 (−5 %) |
| the showcase with twelve 256×256 textures, mipmapped, in three groups | 3,692,327 → 1,170,851 (−68 %) | 3,447,597 → 878,541 (−75 %) |

The templates keep nearly every texture in `boot`, which the Web's pack already held once: their pages
gain nothing. The gain is a game's with textures in groups.

## Rejected

- **A raw fallback beside the bundles, fetched only by browsers without a compressed format.** The
  transcoder gives them the picture without a second download.
- **Decoding the blocks at the bake to classify alpha at the load.** The class would be the blocks', not
  the master's.
- **Dropping the master from development bakes.** The editor, the 3DS profile and `texture inspect` read
  it, and it never ships from there.
- **BC blocks deflated further or a smaller format (ETC1S transcoded to BC at the load, as on the Web).**
  It would make the PC's packages smaller again, at the price of a transcoder in the runner, a slower
  start and other pixels. Not needed for this issue.
