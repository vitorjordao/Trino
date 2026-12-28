# ADR 0106: materials put where they are seen, folders in the browser, a project's own shading

Status: accepted (December 2026). Issue #336. No scene, prefab, material or baked format changes.

## Context

`ModelComponent.materials`, a material per submesh (ADR 0059), was written by hand: the Inspector had no
field for it, and the editor's views drew the whole model with its first material, so what was written
did not show either. A material could not be dragged anywhere. The asset browser was one flat list per
kind. And a project that shades its models in its own code sees the engine's materials in the Scene view.

## Decisions

### 1. A drop names a surface, and the surface decides what is written

`dress.rs` has it apart from the interface: a `Target` is an entity, a part of the prefab it is an
instance of or none, and a submesh or none.

- **What is under the pointer** is what the view draws there. A bound of each model comes first: its box, or,
  for one with joints, a sphere around what they move in the pose it has (`Mesh::joint_reach`, once per model,
  and `posed_sphere`; no vertex is posed for it). Then the triangles, only of the models whose bound the ray
  enters, nearest first, up to a surface nearer than the bounds left: this is asked every frame of a drag, and
  a scene may have thousands of models. The triangle gives the submesh. Drawn means: in the pose it
  has in the view, at the LOD level seen from there, not in a cell out of view, with back faces only on
  the submeshes that show them, and with a mirrored model's outside where the target draws it
  (`Caps::any_scale`; a console profile shows its inside). `Viewport::sight` picks the level and the cells
  for the picture and for the pointer alike, so that the two cannot part. While the material is over the
  view its outline shows and a label says what will be written: `materials/wood on bench/seat`.
- **A model with several submeshes** takes it on the one hit; `Alt` on the whole model. The list is made
  as long as the model has submeshes and not longer than it needs: what is not set is `""`, which keeps
  the entity's `material`.
- **A prefab's part** takes it as this instance's override, never in the prefab: the other instances did not
  ask. Editing the prefab itself is one double click away.
- **On a row of the Hierarchy** it goes on that entity's whole model, and in the Inspector on the field it
  is dropped on. On empty space nothing is written.
- Each drop is one step to undo, like any other edit.

A drop that would write something other than what is under the pointer, or something that would not
show, writes nothing, and the label and then a toast say why and where to change it (`dress::check`):

- **a submesh of a prefab's part that has its own material there.** An override has one `material` for the
  part and no list, and that material goes on the *other* submeshes (what a list has past the model's last
  submesh is on nothing, and refuses nothing);
- **a part of a prefab inside the instance's own**: its materials are changed in that one;
- **a part whose name another part has**, itself or on the way to it: an override finds its part by name, and
  finds the first;
- **an entity or a part with a variant for the view's platform that decides the material**: the variant's own
  `material`, or another `model`, whose submeshes the entity's list is not for. The message names the
  variant (the Web's may be the PC's) and points at Inspector › Platforms;
- **a model drawn as an impostor, or as a lighter model** that has one material where the entity has a list
  (`Alt`, the whole model, is taken there);
- **the row of an instance whose prefab's root has no model.** That row does not light up either;
- **the Scene view as wireframe or colliders only** (ADR 0101): no material shows there;
- **the Game view while Play here runs**: it shows the game's entities, not the document's.

### 2. A list written for another model is said, not mended

`materials` may have more or fewer entries than the model has submeshes: the model was replaced, or its
artist merged two. The game draws it (extra entries do nothing, and a submesh past the end of the list is
not drawn), so opening the file changes nothing. The Inspector says it and has a button that makes the list fit.

### 3. Folders follow the logical paths

`materials/props/metal/rust` is in `props`, then `metal`. There is no new notion of a folder in the
project: the path is the name everything refers to, and the tree is only a way to look at it. A folder
picked limits the grid and the search, and is where a new material starts. Each kind of asset has its own.
Moving an asset to another folder is renaming it, with every file and line of code that names it, and is
not done here.

The library reads a folder with any name. A new material or prefab may go in one that is there whatever it
is called, and only what is new in its path has to be lowercase letters, digits, `-` and `_`.

### 4. A project's own shading in the Scene view: no

The question was how a project could supply the Scene view's picture of materials that only its code
draws. Two ways were looked at.

**A table from the project's material to engine parameters. It exists: it is the material file.** A
`*.material.ron` is text, has no manifest entry, and holds everything of a surface that a scene can
name: tint, texture, detail, gloss, metal, emissive with its strength, scroll, decal, liquid, water. A project
whose materials live in its code writes one per material with its own tool, and the editor follows the
file live. A second table beside it would say the same things in another place, and the two would
drift. What a material file cannot say (a look that depends on the game's state, a pass of the project's
own) no table of engine parameters could say either.

**A preview process of the project that the editor embeds.** Moving the picture is not what stops it. Measured
with a throwaway test on an integrated GPU, on a busy machine: reading a frame back takes 1.8 ms for a panel
of 933x577 and 9.9 ms for 1920x1080, and a pipe to another process and back 6.6 ms and 57 ms, which shared
memory would mostly save. What does is everything around the picture:

- The editor draws its grid, gizmos and outlines **into** the scene with its depth, picks and drops on
  the triangles it drew, and shows edits before they are saved. The process would have to give back
  depth and take every unsaved edit in the frame it is made, a protocol that is a second engine
  interface to keep compatible.
- It is the project's code: it takes a build before the first picture and after each change, it may
  stop, crash or allocate without end, and the Scene view would wait for it, at the moment when a person
  most needs to look at the scene.
- It would show a game that runs, and the Scene view is there to see what does not: hidden entities, triggers,
  a level whose code does not build yet.

What a person wants from it is to check the real look at the place being edited. Playing the open scene from
the view's camera, in the project's own binary, which reloads the scene at each save, gives that with no new
interface (#328). The Scene view stays the engine's, fast and always there; the game shows the game.

It is worth looking at again if the engine gets materials whose shader a project writes: the editor
could then compile the same source, in its own process, and none of the above applies.

## Found on the way

- The Scene view, the Game view and the prefab thumbnails drew a model with one material and without its
  liquid. They go through `DrawItem::draw_with` now, the function the scene player uses.
- Nothing showed where an asset dragged over the Scene view would land: egui gives no hover position while
  something is dragged.
- An asset dropped on a row of the Hierarchy was lost: asking egui for a dropped row takes the asset away.
  `theme::dropped` asks for the type first.

## Tests

`crates/editor/src/ui_tests_materials.rs` (the drop on each kind of surface, with the picture it gives; what
is under the pointer against the view's own picture, every few pixels, mirrored, from behind, at a LOD level,
posed, in a crowd and with a cell out of view; how many models a hover goes through; each refusal; the Inspector's slots; the folders), and the unit tests of `dress.rs`, `panels/assets.rs` and
`trino_asset_pipeline::manifest::edit::valid_path`.
