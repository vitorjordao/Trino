# ADR 0120: Texel density and the texture budget

Status: accepted (January 2027). Issue #363. No format, scene, prefab, TSCN or
TMDL version changes: these are tools reading the manifest, the masters and the
scenes.

## Context

Art made piece by piece drifts: one wall has 40 pixels per metre, the door in it
900, and a 1024² texture sits on a coin nobody sees up close. Nothing measured
it. The PC and the Web also have no texture memory budget, and `texture report`
counted a mipmapped texture without its mip chain, so its total was not what the
GPU held.

## Decisions

### 1. The number

A triangle's density is `sqrt(texels / area)`: the texels its UVs cover over its
surface in m². It does not depend on how the UVs are turned. U and V alone are
`width / |∂P/∂u|` and `height / |∂P/∂v|`, and the stretch is the larger over the
smaller. A surface is reported as its area-weighted median and 5th and 95th
percentiles.

`trino_core::texel_density::triangle` is the one function. `trino_core::density`
is the display's pixels per point, so nothing here is called `density` alone.

The `density` view ([ADR 0119](0119-debug-views.md) §3) draws it: per pixel,
from the screen-space derivatives of `uv * size` and of the world position.
`texel_density::view_color` is its CPU reference: grey (128) within the
tolerance, toward blue to a quarter of the target, toward red to four times it,
linear in the density, so the shader needs no logarithm.

### 2. `[art]` in the manifest

```toml
[art]
texel_density = { pc = 512, web = 256, n3ds = 64, n64 = 32 }  # pixels per metre
tolerance = 0.25
max_texture = { pc = 1024, web = 1024 }
texture_budget_mb = { pc = 512, web = 192 }                   # MiB, mips included
```

Every key is optional and checks only what it says. **Without `texel_density`
no tool says anything about density**, and without `[art]` no tool changes what
it prints, but for the mip chains of point 5. A number applies to every
platform; in a table the Web takes the PC's, and a platform left out is measured
and not judged. `tolerance` is 0.25 when absent.

A model with a reason to differ has `texel_density` in its `[models.*]` entry
(a number or a table; what it leaves out is the project's). It is not called
`density`, to keep that word for the display. It changes no baked byte, and its
`Debug` is constant so the bake record does not rebake a model for it.

### 3. What is measured

`trino_asset_pipeline::texel`, used by `model inspect`, `scene check`,
`scene budget`, `texture report` and the editor's Inspector:

- every submesh's base texture (the material's over the baked one); a trim or an
  atlas is a submesh with its own texture;
- the detail texture at its `2^n` repeats, reported and not judged (it is
  denser on purpose);
- `SurfaceLayers` layers at their repeats, judged: the ones a material file
  names (`layers:`, ADR 0121), per submesh where the materials differ;
- the instance's matrix, so a scale of 2 halves the density;
- each platform's own bake, variants and texture overrides (`scene budget
  --platform n64_expanded|n3ds_new` takes that tier's variants);
- the bind pose, the full mesh (no LOD level); impostors and 2D sprites are not
  surfaces;
- on the PC and the Web, each surface of a palette model (ADR 0123), in the
  place of the submesh's own textures: the surface's color texture over the
  triangles that name it, on the model's UVs times its `uv_scale`, or, for a
  `project` surface, on the world's plane nearest the triangle, `span_m /
  uv_scale` metres a repeat (a scale of the instance leaves that density). A
  triangle of several surfaces counts a third of its area for each corner. The
  advice names the surface's `uv_scale`, or one size for all of the palette's
  textures. A console draws the mean colours, so it has no surface to measure.

The editor reads the selected entity by its path in the scene, so a prefab
instance reads all its parts and two entities of one name stay apart. A scene of
up to 200 draws is read in the frame; a larger one on a thread once it stops
changing (`later::Later`, as the budgets are), with the reading before it staying
meanwhile. A picture is decoded once per state of the assets, and only for a
surface above its target.

### 4. Worst first by area on screen

For each surface the pixels it covers are computed from the scene's cameras
(the environment's and each camera entity), on the reference screen of the
platform (320×240, 400×240, 1920×1080), clipped to the near plane and the
picture, back faces left out, and the largest over the cameras is kept. Hidden
surfaces are not removed: a wall behind a wall counts, and so does every layer
of a pile, so the figure can be larger than the screen (the lines say "overdraw
included"). The order is what to fix first, not a pixel count to gate on.

"Larger than any view can use" means: at its nearest visible point over every
scene camera, a texel covers at most half a pixel along the axis where it covers
most (U or V, whichever has fewer texels per metre), so the top mip level is
never sampled. A mean of the two axes would ask to halve a stretched texture
whose sparse axis is already seen.

**Cost.** A surface's spread is worked out once per mesh, surface and linear
matrix, whatever the number of entities that draw it, and a camera whose frustum
misses the draw's bounding sphere is not asked about its triangles.
Measured (2027-01-01, release, Ryzen laptop shared with other builds) on a
scene of 10,000 boxes on the PC, 2,190 of them outside the camera: 105 to 155 ms
for a whole reading, of which 26 to 74 ms is resolving the scene, and one spread
(`cargo test --release -p trino-asset-pipeline --test texel -- --ignored
--nocapture`). It was not measured without the reuse and the culling. This is
why the editor reads a scene that size on a thread. Detail textures are left out: they are dense on purpose. It knows only the cameras in scene files: a game whose camera walks up
to a thing needs that camera in a scene, or to ignore the line.

### 5. The memory report and budget

`TextureReport::memory_bytes` counts the mip chain of a `mipmaps = true` sprite
on the PC and the Web (`trino_core::mip`'s levels, per format), which is what
the renderer uploads. `texture report` totals it per platform (`memory_bytes`,
"in memory with mips") and lists the biggest in memory first;
`crates/runner-pc/tests/texture_report.rs` holds that total
(`texture::memory_total`) equal to what `TRINO_TEXTURES` counts. On the Web the browser
transcodes, so no native test reads the upload: the same file holds the
report's figure equal to what the renderer counts for the chain of the baked
KTX2 file's levels in BC blocks (ETC2 blocks are the same size; ASTC's too). `assets report` and the editor's texture panel read
the same number. On a GPU without BC the runner uploads decoded pixels and holds
more; the report states the compressed bytes and says so. Render targets, runtime textures
and the renderer's own 1×1 sprites are not assets and are not counted.

A surface palette has one line on the PC and the Web, `surfaces/<name>`: its
colour and maps arrays with their chains, the padding layer included, and its
dirt (`palette::texture_bytes`, the figure `assets report` uses); on the Web the
line's download is the KTX2 files the bake writes. No PSNR is measured for it.
The totals, `texture_budget_mb` and `max_texture` (on the layers' size) count it.

With `texture_budget_mb`, `texture report` totals `boot`, `boot + <group>` for
each group and each scene (boot, its `requires` and its cells' groups), and
fails when one is over. Textures are counted by format and mips, whatever they
hold, so the data maps of #365 need nothing more.

### 6. Resizing help

A surface over its target is told the power-of-two size that lands closest at
the same tiling, and, when it tiles, how many times less often to repeat it
instead. Tiling is advised only where the UVs already repeat (past 1.05): an
unwrap or an atlas can't. No advised size passes `max_texture`; a surface that
would need more is told so. A picture that repeats within itself exactly (its left half is its
right one) is told the one period that, tiled that much more often, is the same
picture. A surface under its target is told the smallest power of two that lands within
the tolerance, and, when it tiles, to tile more often instead.

### 7. Defaults: a proposal, and what was measured

The engine applies no default target: a project writes its own. The proposal is
the table of point 2, with `tolerance = 0.25`.

Measured (2027-01-01) on copies of the repository's content with that table
declared, with `scene budget` and `texture report`:

| Content | Textured surfaces | px/m | Texture memory (PC) |
|---|---|---|---|
| showcase: pillars and crates, 32² tiles | `tex_bricks`, `tex_planks` | 31 to 32 | 0.02 MiB (boot + scene) |
| showcase: the river, 32² `tex_water` | 6 pieces per platform | 7 to 10 | in the above |
| lamplighter: a character, 1024² | `sprites/lamplighter` | 316 | 0.72 MiB (mips) |
| lamplighter on the N64: face cells | 32² eyes, 32×16 mouth | 268 and 395 | not measured apart |
| castle64 | only the crate and pillar proxies are textured | 32 | boot, see above |
| Solid Eleven | none: its models are vertex colored | none | 0.08 MiB |

- **N64 32** is what the repository's tiled surfaces already are, so they pass
  as they stand. The river is under it on purpose (a soft scrolling layer):
  such a model takes its own `texel_density`.
- **PC 512, Web 256, 3DS 64** are the issue's numbers. Nothing in the
  repository is art made for them (the one 1024² character reads 316), so they
  are the target for the art of #361, to be revised against that scene.
- **`max_texture` 1024 and the budgets (512 and 192 MiB)** are the issue's
  numbers too. The largest total measured is 0.72 MiB: no content here can
  confirm or refute them.

### 8. The engine's own `[art]`

`assets/manifest.toml` holds the old street to its own densities (ADR 0118):

```toml
[art]
texel_density = { pc = 430, n3ds = 104, n64 = 26 }  # the Web takes the PC's
groups = ["old_street"]
```

The street's repeating textures are 1024 px on the PC and the Web, 256 on the
3DS and 64 on the N64, over 2 to 3 m: stone, plaster and tiles at 341 px/m,
cobbles at 512, and 3DS and N64 in the same proportion. Brick (569), planks and
leaf cards stay off the band, and the report says so.

`groups` is new: the project's target holds the models of those asset groups,
and another model is judged only by its own `texel_density`. It is there
because a target for the whole manifest warned on every textured scene of the
repository: 149 lines of `scene check` over 10 scenes (2027-01-01, the targets
of section 7's table but for `pc = 448`, `n3ds = 104`, `n64 = 26`). A group no
model is in is an error. The kit's own `texel_density` (ADR 0126) and the
density view's target are not narrowed by it: they hold what they are pointed
at.

## Consequences

- A project opts in with one table; nothing else changes for the others.
- `model inspect` measures density for `models/<name>` (the texture binding is
  the manifest's); given a file path it says nothing about it.
- The check is a gate between modelling and dressing (#364): run
  `model inspect` before placing, `scene budget` after.
- Left: trim strip names (#369), and the mask of a `liquid` material (data
  tiled by its own `repeat`, drawn on the PC and the Web), which is not
  measured. An instance's painted surfaces (`paint:`, ADR 0123) are not read
  either: a painted wall is measured with the model's own surfaces.
