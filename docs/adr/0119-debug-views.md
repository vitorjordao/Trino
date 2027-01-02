# ADR 0119: Debug views: what a surface is made of, and a material's preview at its real size

Status: accepted (January 2027, GitHub #362, part of #381).

## Context

The renderer could show the lit frame, the occlusion alone (`AoView`), the shadows alone
(`ShadowView`) and the frame without its post stack (`PostView`). When a wall looks wrong none of
them says whether its normal, its gloss, its layer weights or its LOD is at fault, and a person or
an agent guessed from the lit picture. The editor's preview of a material was the Inspector's
thumbnail: a sphere of no stated size, where a texture's scale can't be judged.

## Decisions

### 1. One list, in the core

`trino_core::DebugView` is the list: `off`, `base`, `normals`, `depth`, `gloss`, `metal`,
`occlusion`, `masks`, `lod`, `batches`, `overdraw`, `wire`, `steps` (#366, ADR 0122),
`density` (#363, ADR 0120). Its table (`VIEW_INFO`) holds each one's
key, label, sentence, kind of value and whether a console's look has it. The variable, the command
line, the editor's menus and their legends are made from that table and name no view themselves.

The core is also the reference of the values: `sample_value` is what a view writes for a surface,
`view_color` the picture of a value, `read_value` and `legend` what a person reads.

**Another view** is written in these places:

| Place | What |
|---|---|
| `crates/core/src/debug_view.rs` | the entry of `DebugView`, its row in `VIEW_INFO` and that table's length, its case in `sample_value` |
| `crates/render-wgpu/src/renderer/debug_view.wgsl` | the function `view_<key>` and its case in `view_value` (a unit test looks for both) |
| `xtask/tests/view_cli.rs` | its arm in the match, which does not compile without it |
| `tests/golden/pc/` | `view_<key>.png`, and `view_<key>_n64.png` and `_3ds.png` if a console's look has it |
| `docs/PLATFORMS.md`, §3 here | its row |

If it shows something no view has shown yet, also: a field of `DebugSample` and of the shader's
`ViewSurface` and `ViewRead`, filled by both `view_read` functions (`debug_view_plain.wgsl`, and
`debug_view_maps.wgsl` for a surface with maps). What only the draw knows travels in `ViewVertex` and
`ViewTri` on the CPU path and in `gpu_tnl.rs::view_misc` on the GPU path. A new *kind* of value also
needs `ViewKind::id`, `view_color`, `read_value`, `legend`, a `DebugProbe` and a case in
`debug_view_show.wgsl`.

### 2. A second pass over the frame's own draw calls

With a view on, `end_frame` draws the lit frame as ever, then draws the same triangles and the
same instances once more into a target of its own (`Rgba16Float` and a depth buffer, one sample),
and shows that in the lit frame's place. Each pixel holds the *value* and not its color, so a pixel
can be read as meters or as a normal (`PcRenderer::read_view`).

Turned down:

- *A branch in the lit shaders* (`if view == ..`): it costs every frame that shows none, and
  each tier has shaders of its own to put it in.
- *More targets beside the lit one:* WebGL2 and MSAA make that a second set of every pipeline.

What follows from it:

- **Off is the same.** No pipeline, buffer or target is made before the first frame with a view,
  and they go with it. The lit pass isn't touched.
- **Both T&L paths.** The CPU path's triangles carry a `ViewVertex` beside each `TriVertex`, made
  by `tessellate_surface`, which gives the same triangles as the lit tessellation. The GPU path's
  instances are read with their `misc` from a third vertex buffer, a copy of the instance's with
  the draw's tag in the bits no view shows (`view_misc`), and the vertex stage is the lit one's own
  function. Nothing is added to `ModelParams`, `TriVertex` or `GpuInstance`, and a view takes no
  vertex attribute: location 15, the last one WebGL2 has, stays free for the mesh's own streams.
- **Surfaces with maps (ADR 0121) have pipelines of their own in a view too** (`PipeKey::maps`): their
  group of textures is larger, and the module reads them through `surface.wgsl`'s `surf_pixel`, the
  function the light uses. The place a map is read is that function's answer as well, so that a
  parallax (#366) moves the views with the light.
- **No MSAA in a view**, whatever the lit frame has: an average of two normals, or of two draw
  calls' numbers, is the value of neither.
- **At the picture's resolution,** not the render scale's.
- A view is taken up at `begin_frame`: a change in the middle of a frame is the next frame's.
- 2D drawn before the frame's last 3D draw is covered, what is drawn after it (a HUD) stays.
- **Render targets keep their pictures.** A mirror in a scene shows its lit picture in `base`. What
  is drawn into one says nothing of itself to the view.
- **The values are the last frame's.** After a frame without 3D there is nothing to read.
- **The player's color filter doesn't run over a view**, which would no longer have its legend's
  colors. The simulation of a color vision does: it is asked for to see what someone else sees. A
  reading is right under both. A view is one picture in stereo too.
- **No `precompile::JobKind`.** A view's pipelines are made at its first frame, which takes longer
  for it. Who looks at a view waits for that once; a game that warms its pipelines would pay for
  ones it never shows.
- A draw that blends shows where its alpha passes a tenth, and hides nothing behind it.

### 3. What each view says

| View | Value | Notes |
|---|---|---|
| `base` | color before light | texture, detail, layers, a liquid's tones, palette and tint, multiplied as the draw's light does (`debug_view::base_color`): the linear light (ADR 0067) multiplies them decoded, and the same material is up to 7/255 darker or lighter there |
| `normals` | world-space normal | the one the light reads: normal and height maps, layer relief and water's waves included. A liquid's is the one its highlights read |
| `depth` | meters along the view | white at the near end of the range, black at the far one (0 to 50 m unless asked) |
| `gloss`, `metal` | 0 to 1 | the occlusion / roughness / metalness map's where the surface has one, else the material's; the frame's wetness is not in it |
| `occlusion` | 0 to 1 | the surface's own (its map's, else 1) times the screen's, when the scene asks for it |
| `masks` | three weights | a layered surface's control (times the vertex color of a weighted one), else the vertex color as baked. A palette draw (ADR 0123): how much the triangle's first and second corners weigh, and the painted dirt; its occlusion is the `occlusion` view's |
| `lod` | the level picked | §4 |
| `batches` | the draw call's number | copies merged into one call have one color |
| `overdraw` | how many times the pixel was shaded | counts the 3D, shadows once each, and the holes of a cut texture (they were shaded). An upper bound: the GPU may skip more |
| `wire` | the triangles' edges | over the lit frame |
| `steps` | samples of a parallax's march | ADR 0122 §9: none past its fade or with none; the shadow's and the normal's reads are not counted |
| `density` | texels of the surface's own texture per meter of the world | grey within the tolerance of the target, toward blue to a quarter of it, toward red to four times it (`texel_density::view_color`); dark grey (64) without a texture |

A palette surface's index has no look of its own: `masks` shows weights, a triangle names up to
three surfaces and a pixel has no single index. `base` shows what each surface puts there.

**`density`** is worked out per pixel from the screen's derivatives of `uv × texture size` and of the
world position: `sqrt(texels / area)`, ADR 0120's number, exact inside a triangle because both are
affine over it. The value is its logarithm, in two floats of 16 bits: one holds 65504 at most, and the
editor's near-orthographic view draws the world at 1/2000 and less, where a meter's texels are a
thousand times that and more. It reads the texture the draw binds, so each submesh reads its own material's; the
detail and the layers' textures are not it (the reports measure those). The target is what was asked
(`TRINO_VIEW=density:512[,0.25]`, `--density`, `set_debug_view_density`), else the project's
`[art] texel_density` for the platform shown with its `tolerance` (a game's window on the PC,
`scene shot`, the editor), else 512 px/m ±25 %. One target holds for the whole picture: a model's own
`texel_density` in `[models.*]` is read by the reports, not by the view.

A toon outline's hull is no surface and no view draws it. The ring of a ripple in a console's look is
light on the water: the views show the water under it, and `wire` shows its edges.

**Per look:** the PC's native profile and the Web have all of them. A console's look has `base`,
`masks`, `lod` and `wire`: its light is worked out per vertex, and its surfaces have no gloss or
metal. It has no `density` either: its CPU triangles carry no world position. A GPU that can't draw into a float target has none (`PcRenderer::offers_view`).
`set_debug_view` answers false and leaves the view off.

### 4. The level of a draw is said, not stored

`Renderer::set_draw_lod(LodTag)` is a note to the renderer, as `set_texture_filter` is, cleared at
`begin_frame`, and it does nothing by default. What picks a level says it: `SceneNode`,
`EntityStore`, `Impostor::draw`, `DrawItem::draw_with`. A game that picks levels by itself says it
where it picks. A field in `ModelParams` would have been paid by every draw on every target.

Each draw says the level it is: its place in the chain, which the picker gives, so a mesh that comes
twice in one is told apart. While a change of level dissolves (ADR 0132) both levels are drawn and each
says its own; a view leaves out the pixels that the other level has, as the frame does (`cut_out`, whose
13 bits ride over the draw call's 19 in the tag), and in `lod` the two colors share the surface. What
blends has no pixels to share and fades by its opacity: a view tests the alpha it had before that (a
tenth, `SHOWS`, fades with it), so thin glass stays in every view while its level changes, and the one
drawn last is read.

The editor has one limit: `DrawItem::draw_with`, which its views draw through, is given a mesh and not a
level, so of two levels that share a mesh it says the nearer. `scene shot` and a game say the real one.

### 5. Three ways in

- `TRINO_VIEW=<view>[:near,far]` (`density:<px>[,<tolerance>]`) in a game's window on the PC,
  `?view=` in a page. A name that is no
  view, or one the look doesn't have, is said in the log, and so is the view that is on. `apps/pc` starts in the N64's look, which
  has four of them: `TRINO_SIM=native` for the rest. A run without a window (`TRINO_HEADLESS`, the
  tests) doesn't read it, so that no machine's environment changes a golden: `scene shot` is for that.
- `cargo xtask scene shot <scene> --view <view> [--range near,far] [--density px[,tol]]
  [--probe x,y].. [--json]`, with no display. `--json` gives each probe's value and its words, the
  legend, and `density`'s target and tolerance.
- The editor: **Surface view** in the View menu and in the toolbars of the Scene and Game views, the
  value under the pointer and the legend in the picture's corner, `TRINO_EDITOR_VIEW`. A view hides
  the Scene view's grid, and a view still draws only when something changed.

### 6. A material at its real size

`material_preview.rs` draws the selected material on a plane, a cylinder, a sphere and an outside
corner, beside a figure of 1.8 m and a rule of two meters with a band to ten centimeters. The shapes
are unwrapped in meters: the texture repeats every meter, or every 0.25 to 4 m. It can be orbited,
lit by a white light or as the open scene is, drawn in each console's look, shown under any surface
view, and put in a window of its own. It draws through `DrawItem::draw_with`, the way a scene does,
so that water, liquids, cutoffs, toon bands and outlines are in it. The thumbnail stays.

## Consequences

- A frame with a view costs the lit frame and about as much geometry again. It is for looking, not
  for measuring: frame times with a view on say nothing about the game.
  Measured at 1080p with 4x MSAA on a Renoir integrated GPU (RADV, 2027-01-01), the test's scene and
  2,000 small boxes, frames with and without the view in
  turn and in both orders, its clock warmed first; median of the clock's samples in every row 2,000 MHz,
  the top (single samples between two frames go down to 400):

  | View | GPU T&L: lit ms | added ms | CPU T&L: lit ms | added ms |
  |---|---|---|---|---|
  | `base` | 7.20 | 1.96 | 13.03 | 4.99 |
  | `normals` | 7.40 | 1.89 | 12.89 | 5.34 |
  | `depth` | 7.27 | 2.23 | 13.21 | 5.26 |
  | `gloss` | 7.40 | 0.92 | 12.58 | 4.27 |
  | `metal` | 7.39 | 0.96 | 13.09 | 3.76 |
  | `occlusion` | 7.36 | 1.48 | 14.07 | 4.53 |
  | `masks` | 7.40 | 1.62 | 13.56 | 4.60 |
  | `lod` | 7.38 | 0.76 | 13.39 | 3.54 |
  | `batches` | 7.39 | 1.07 | 13.14 | 3.76 |
  | `overdraw` | 7.27 | 1.76 | 13.99 | 3.68 |
  | `wire` | 7.19 | 1.36 | 13.62 | 4.18 |

  (`what_a_view_costs_at_1080p`, run before the levels of detail were merged. The CPU T&L cells of
  `overdraw` and `wire` were measured later the same day, alone, with
  `TRINO_VIEW_COST=overdraw,wire`: median clocks 1,875 and 1,800 MHz.)

  `steps` and `density` were measured on 2027-01-02 with
  `TRINO_VIEW_COST=steps,density`, on a later tree whose lit frame took 9.3 ms (GPU
  T&L) and 13.9 ms (CPU T&L), median clock 2,000 MHz: `steps` added 0.65 and 3.65 ms,
  `density` 1.22 and 3.64 ms. The scene has no parallax surface, so `steps` marched
  nothing: that is the cost of the view, not of a march. In WebGL2 no view was timed.
- A new kind of `Segment` or `MeshPass` must be drawn by `draw_view` too, or it is missing from every
  view. `crates/platform-pc/tests/debug_view.rs` holds each view to a ray cast against the scene on
  both T&L paths.
- `batches` numbers follow the frame's order: two frames that draw the same things give the same
  numbers, and a frame that merges differently other ones.
