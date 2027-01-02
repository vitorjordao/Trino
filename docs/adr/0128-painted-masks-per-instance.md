# ADR 0128: Painted masks per placed instance

Status: accepted (January 2027). Issue #372. Code: `crates/asset-pipeline/src/paint.rs`
(the file and the brush's maths), `products/masks.rs` (the bake), `crates/core/src/paint.rs`
(what a value does to a color, the `TPNM` mask), `crates/editor/src/tools/brush.rs`,
`xtask/src/paint.rs`.

## Context

Buildings of a street share one mesh. What tells two of them apart is where dirt gathers,
where a wall is wet, which corner lost its plaster. That has to be data of the placed
instance, not of the model, and it has to start from what the surroundings say before
anyone paints.

## Decisions

### 1. Four values a vertex

Palette entry (0..15), dirt, occlusion (255 = none) and wet, the four bytes the palette's
`SURF` section reads. A mask is over the vertices of the **baked** mesh, in its order.

### 2. The file is `paint/<scene>/<entity>.tpnt`, binary

Each channel is a value and a cover a vertex, so paint goes *over* what the model and the
automatic masks say and an unpainted vertex follows them when they change. A channel with
no cover is not written. The entity keeps one line, `paint: Some("paint/town/house_3")`.

A RON file would be thousands of lines that no person or agent edits by hand. Agents paint
with `cargo xtask paint fill`, and `paint info --json` reads a file back.

The file carries the positions, indices and a hash of the mesh it was painted on.

**One file, one instance.** A duplicated entity copies its `paint:` line, a renamed one leaves
its file to the next one of its name, `a/b` and `a.b` meet in one file name, and two scenes of
one name share a folder. So the brush and `paint fill` take the named file only while no other
instance, scene or prefab names it, and a default path that exists only when it is the
instance's; otherwise the instance gets `<path>-2` (or more), a copy of what it showed, and
is told so. `scene check` refuses a `paint:` outside `paint/` and `assets/`, which the bake
watches.

### 3. A changed model takes its paint by place

Each new vertex takes the paint of the nearest point of the old surface that faces its way
(normals from the triangles of both meshes): a face added behind a painted wall takes
nothing. The report says how many vertices matched exactly, moved, and lost their paint.

- The editor transfers when a stroke starts and says so.
- `cargo xtask paint transfer` rewrites the files.
- A PC bake whose transfer would lose paint fails and names that command: paint is made on
  the PC's meshes, so nothing is lost there without a person saying yes.
- A console or Web mesh that differs from the PC's takes the paint by place and records a
  decision in the bake's report.

`paint` and `auto_masks` belong to the entity that draws the model: a group or a prefab
instance hands neither down (a prefab's parts say their own `auto_masks`, an instance's
paint is an override per part), and the pieces of a kit run take neither, by the brush, the
CLI or the bake. `scene check` says so.

### 4. Automatic masks are rays over the placed scene

`auto_masks` runs before the paint, in the order written:

- `Ground(height)`: dirt by the height above the ground straight down: a flat triangle of a
  solid item tagged `ground`, or named so (`ground`, `ground-2`, `yard/ground/tile`). It
  follows the ground when the ground moves. Any other flat solid (a foundation, the storey
  below) gives no dirt; a scene that asks for `Ground` and has none is told.
- `Occlusion(strength, distance)`: how many of eight fixed directions of the hemisphere
  around the normal are stopped by a neighbour. A doorway's `stand_in` card and a door's
  leaf (`leaf:<portal>`, with what is on it) are no neighbours: they are not there while
  the door is open.
- `Wet(below)`: world height below a line.
- `Moss(up, north)`: faces that look up and north (`-Z`), into the wet channel.

Each takes a `strength`, and a `channel` when it should write another one.

The rays and directions are fixed and the math is the core's, so two machines bake the
same bytes (`tests/paint.rs::a_painted_file_is_the_same_everywhere` holds a hash).

`platforms.<p>.masks: false` leaves the instance as its model there.

### 5. PC and Web: one mesh, a mask per painted instance

The bake writes a `TPNM` blob per distinct mask and a `PNTM` chunk in the scene (TSCN v25:
node, blob id, ascending). `Renderer::set_draw_mask` names the mask of the next draws.

The mask rides on `SceneNode` and `Entity` (`mask`, the blob's id), so a baked game's
`BakedScene::draw`, `draw_nodes*` and `EntityStore` draw it with no table to look up by
index. The field is compiled out on the consoles (their nodes are as before); on the host a
node is 408 bytes and an entity 360.

A mask starts from **the model's own four values**, channel by channel: `SURF` for a
palette model (ADR 0123), the plain surface (no dirt, no occlusion, dry) for any other. The
automatic masks and the paint go over them, so an unpainted vertex follows the model. A
paint that names a surface the palette does not have is an error at the bake.

A masked draw leaves instancing: **each painted instance is a draw of its own**. The
instances without a mask stay in their instanced calls. How it is drawn depends on the model
(`PcRenderer::mask_draw`):

- **A palette model** reads the mask as its surfaces on both T&L paths: the GPU path binds a
  second `SurfVertex` stream in the slot the palette already uses (built on the first draw of
  a mask over a mesh, kept while both last), and the CPU path takes the same values for its
  corners. Entry, dirt and occlusion are the palette's own; wet darkens the vertex's color
  and roughness is the palette's.
- **A model without a palette** takes the CPU T&L with the recolored vertex colors
  (`PcGpuReject::Painted`; the mesh pipelines use all sixteen vertex attributes).

The PC's console profiles recolor the mesh in their own T&L, and a stereo frame records the
mask. Over a palette model's console twin they add only what the mask adds to the model's own
surfaces, which the blob holds in a section of its own (`paint::own_section`): the twin's
colors have them already. A painted entry shows there as no change, unlike a console's copy. `cargo xtask scene budget` counts the draws off the PC GPU path as `painted`.

A painted instance keeps its paint at every level of detail: the bake takes each level's
mesh through the same automatic masks and the paint by place, and the `TPNM` blob holds one
section per mesh (a console gets a painted copy of each level). An impostor is a picture of
the bare model, unpainted. The brush's preview covers the instance's own mesh; the levels
follow with the products. A debug view (ADR 0119) shows the painted colors.

`Entry` paint changes no color of a model without a palette: the bake says so, and the draw
stays on the GPU path, as does one whose colors weigh surface layers (`vertex_weights`: those are no
look to recolor; the bake and the brush say those parts draw unpainted). A mask takes 4
bytes a vertex, and 4 more for its colors once drawn. A palette instance on the GPU path also
has a stream of 8 bytes a triangle corner: it is video memory like a mesh's (counted, held to
the upload budget, let go with its mesh or mask). A mask nothing names any more is
removed (the editor's view, an unloaded group).

### 6. Consoles: a copy of the model per distinct mask

The masks are applied to the vertex colors of a copy, `paint-<hash>`, and the scene's node
names the copy. Nothing runs on the console for it. Identical masks share a copy. A palette
model's copy is folded again from its surfaces, painted: a console shows an entry as its
mean color and tint group, dirt as the palette's dirt mean and occlusion as a darkening. A
level of detail is simplified with its surfaces kept, so its painted copy's triangles can
differ a little from the unpainted level's. A copy is made only where the folded colors
change: two surfaces of one mean color and tint make none. The levels
of detail get painted copies too. `cargo xtask scene check` plans each console tier's memory with
the copies and fails past the budget.

The merge stage (#378) runs after this one and takes a painted static instance with its
colors: the mask blob over the model's colors on the PC and the Web, the copy on a console.

### 7. One undo step a stroke

The press hands the chosen instances to a thread that reads their meshes and files; the
pointer's way is kept and painted over when they arrive. A stroke paints in memory and the
view draws it through a mask of the brush's own; a dab tests only the instances whose box it
reaches. When the button goes up the editor writes the files and, where the entity had none,
the `paint:` lines, as one step (`doc::Beside::Paint`).

A stroke whose file can't be written stays in the document (`Doc::unwritten`): the Console
says so once, the document is unsaved, the scene names no missing file, a later stroke on
the instance is painted over it, and every save tries it again. It finds its entity by name once the list has
moved; with the entity renamed or deleted it stays kept, and the save says so. A save writes the scene file
either way.

A file written since the press (by `paint fill`, an agent) is never written over, and a scene
that changes under the brush drops the stroke. The files are written at each stroke while
the scene's lines wait for a save, so what discards a scene's edits (Don't Save, Revert) puts
the files written since the last save back; undoing a revert paints them again.

## Measured

The old street at High, 1920 × 1080, native PC on the same iGPU, 2027-01-02, unpainted against
`auto_masks` (ground and occlusion) on its 134 foundation and wall stone parts, alternated (A B B A).
Their models have no palette, so a painted draw takes the CPU T&L:

| camera: street / wall / threshold / inside | unpainted | painted |
|---|---|---|
| GPU frame, ms | 20.5 / 19.3 / 23.4 / 16.3 | 23.1 / 23.8 / 24.5 / 17.2 |
| CPU frame, ms | 8.6 / 6.9 / 6.3 / 8.4 | 22.0 / 17.1 / 14.6 / 17.9 |
| draw calls | 286 / 205 / 145 / 361 | 1331 / 914 / 684 / 641 |

Masks: 134, 1,175,228 bytes. `scene budget` (PC): 1493 draws both ways, GPU-path draws 1322 and
1054, 277 off it as "painted". N64: 45 draws and 77,486 bytes of models both ways. One of the
two painted runs of the street camera had the GPU's clock down and is not counted there.

**In a browser** (WebGL2 at 1080p on the Renoir iGPU, GPU time;
[how](0118-old-street.md#a-features-time-in-a-browser)): a palette card painted against plain, eight
layers over the whole picture: no difference (under 0.3 ms). It stays on the GPU path.

The base N64's image grew by 2,016 bytes (1,536 of `.text`) and its self-test's least slack went from
65,536 to 61,440 bytes, against a gate of 32,768 (ares, one code layout each).

## What this leaves

- A palette draw that can't take the palette (a toon ramp, a liquid, no light set left)
  shows the mean color with the mask's recolor, not the entry's look.
- The PC's console profiles draw a level's console twin, simplified after the fold: where a
  generated level of a palette model has another vertex count there than on the PC, its
  paint does not show on it, and with the same count in another order it would land on
  other vertices.
- A model without a palette keeps the CPU T&L for its painted draws.
- Exported Rust code carries no masks on the PC and the Web; baked scenes do. `scene
  export` warns.
- A prefab document cannot be painted: paint belongs to a placed instance in a scene.
