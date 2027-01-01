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

The file carries the positions, normals and a hash of the mesh it was painted on.

### 3. A changed model takes its paint by place

Each new vertex takes the paint of the nearest point of the old surface whose normal
agrees. The report says how many vertices matched exactly, moved, and lost their paint.

- The editor transfers when a stroke starts and says so.
- `cargo xtask paint transfer` rewrites the files.
- A PC bake whose transfer would lose paint fails and names that command: paint is made on
  the PC's meshes, so nothing is lost there without a person saying yes.
- A console or Web mesh that differs from the PC's takes the paint by place and records a
  decision in the bake's report.

### 4. Automatic masks are rays over the placed scene

`auto_masks` runs before the paint, in the order written:

- `Ground(height)`: dirt by the height above the first solid hit straight down that is not
  the instance itself. It follows the ground when the ground moves.
- `Occlusion(strength, distance)`: how many of eight fixed directions of the hemisphere
  around the normal are stopped by a neighbour.
- `Wet(below)`: world height below a line.
- `Moss(up, north)`: faces that look up and north (`-Z`), into the wet channel.

Each takes a `strength`, and a `channel` when it should write another one.

The rays and directions are fixed and the math is the core's, so two machines bake the
same bytes (`tests/paint.rs::a_painted_file_is_the_same_everywhere` holds a hash).

`platforms.<p>.masks: false` leaves the instance as its model there.

### 5. PC and Web: one mesh, a mask per painted instance

The bake writes a `TPNM` blob per distinct mask and a `PNTM` chunk in the scene (TSCN v25:
node, blob id, ascending). `Renderer::set_draw_mask` names the mask of the next draws.

The GPU mesh pipelines use all sixteen vertex attributes, so until the palette's shader
reads the values from a second stream, a masked draw takes the CPU T&L with the recolored
vertex colors (`PcGpuReject::Painted`; the PC's console profiles recolor the mesh in their
own T&L, and a stereo frame records the mask) and leaves instancing: **each painted instance is a
draw of its own**. That shader's hook is `PcRenderer::mask_colors`: replace the recolor by
the bound stream and drop the reject.

`cargo xtask scene budget` counts those draws off the PC GPU path as `painted`.

`Entry` paint changes no color without a palette. The bake says so.

### 6. Consoles: a copy of the model per distinct mask

The masks are applied to the vertex colors of a copy, `paint-<hash>`, and the scene's node
names the copy. Nothing runs on the console for it. Identical masks share a copy. The far
LOD levels stay unpainted. `cargo xtask scene check` plans each console tier's memory with
the copies and fails past the budget.

The merge stage (#378) runs after this one and takes a painted static instance with its
colors: the mask blob over the model's colors on the PC and the Web, the copy on a console.

### 7. One undo step a stroke

A stroke paints in memory and the view draws it through a mask of the brush's own. When
the button goes up the editor writes the files and, where the entity had none, the
`paint:` lines, as one step (`doc::Beside::Paint`).

## What this leaves

- The second vertex stream on the GPU and the entry's look need the palette (#367).
- Exported Rust code carries no masks on the PC and the Web; baked scenes do. `scene
  export` warns.
- A prefab document cannot be painted: paint belongs to a placed instance in a scene.
