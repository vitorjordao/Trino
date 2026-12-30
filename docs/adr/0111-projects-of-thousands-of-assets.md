# ADR 0111: projects of thousands of assets in the editor

Status: accepted (December 2026). Issue #412. No format changes, and the editor does what it did.

## Context

ADR 0099 made a large scene quick to edit. A project with thousands of assets was another matter: the
Assets tab laid out every card on every frame and made its list again each time, a thumbnail was drawn
of every model and prefab whether or not anyone looked, and every view sent every mesh of the project
to the graphics card as it opened.

The budgets are those of ADR 0099: 4 ms for an idle frame, 16 ms for a frame of a drag, 3 s to open.

## Decision

1. **The grid lays out the rows in view** (`panels/assets.rs`), with one more on each side and the row
   of the card that has the keyboard or an open menu. Every card has its place, so the scroll bar is that
   of the whole list. A card's id is its asset's, not its place: the keyboard, a menu and a drag stay on
   it wherever a search puts it. The Tab key steps into the row past the view, and the grid follows it.
   The label that goes with the pointer in a drag is no longer drawn by the card, which the wheel can
   take out of view.
2. **The list is kept** while the project, the library and the particle effects have the same revisions,
   and the cards chosen while the search, the folder and the group chip are the same. How many assets a
   group holds is counted when the manifest is read.
3. **A picture is made when it is shown** (`pictures.rs`): the cards in view, the Inspector and the
   material pickers say what they show, and the end of the frame makes some of what is missing or of
   what the asset was before (3 models, 4 sprites, 3 materials, 2 prefabs), and asks for another frame.
   They are kept. A bake drops the picture of the asset it brings again; a material's and a prefab's
   are compared with what they were made from. The renderer that draws them is made with the first one,
   and drops each mesh once it has its picture.
4. **A mesh goes to the graphics card when a view first draws it**: the editor's renderers use
   `MeshUpload::FirstDraw`, which ADR 0091 added for the Web. The picture is the same.

5. **The group chips leave the grid a row** (`panels/assets.rs::groups_strip`): a project of a few dozen
   groups had rows of them over the whole tab and no card in view. They scroll in what is left above one
   row of cards, two rows of chips at the least.

## Measures

`cargo test --release -p trino-editor large_project_table -- --ignored --nocapture --test-threads=1`
(`crates/editor/src/large_project.rs`).

On the generated project (5,000 models, 500 sprites, 200 materials, 50 prefabs, a hundred to a
folder), 1600x1000, a release build, the tree before this decision and after it, one run of each one
after the other. Times move with the load of the machine; the counts do not.

| | before | after |
|---|---|---|
| Open, four frames in | 5.8 s | 2.6 s |
| Memory after opening | 811 MB | 622 MB |
| Pictures of the assets | 5,500, over 1,656 frames and 83 s | the 7 in view |
| Memory once they are made | 1,042 MB | 622 MB |
| An idle frame, Assets on Models | 41 ms | 1.9 ms |
| An idle frame, Assets on Sprites | 4.9 ms | 1.7 ms |
| A frame of a drag, Assets on Models | 48 ms | 7.2 ms |
| An idle frame, Console in front | 3.0 ms | 3.6 ms |
| A frame of a drag, Console in front | 6.5 ms | 6.9 ms |
| Memory at the end | 1,049 MB | 624 MB |

The Console rows are the control: with the tab hidden there was nothing to gain, and nothing was lost
past the noise of a run.

## The rest of the opening

What a project costs to open beyond its cards is left as it is, since none of it is cheap to change:

- **Each view is given every sprite as it opens.** Textures are uploaded as they are loaded. Uploading
  one at its first draw needs the renderer to keep its pixels until then, as ADR 0091 did for meshes;
  it is the first thing to do for a project heavy in textures.
- **Each view makes a renderer of its own**, with its pipelines. One renderer for them all is a change
  of the viewport, not of the loading.
- **The bake record is checked** against every source (ADR 0064): that is what says nothing has to be
  baked.
- **The first frame lays out the panels** and resolves the scene, as for any project.

Heavier projects than the one measured still pass the budget to open; issue #420 follows it.

## Consequences

- A screen reader has the names of the cards in view, not of all of them, as with the rows of a long
  Hierarchy (ADR 0099). The Tab key, the search and the folders reach the others.
- A card scrolled to shows its glyph for the frames its picture takes: a screen of models is some
  twenty frames.
- `crates/editor/src/ui_tests_assets.rs` holds the budgets by the work and not by the time: how many
  cards a frame lays out (as many with four times the models), how many times the list is made, how many
  pictures a frame makes and that there are no more than the cards in view, and what the graphics card
  holds of meshes.
- The renderer of a view still keeps a copy of every mesh in memory, drawn or not.
