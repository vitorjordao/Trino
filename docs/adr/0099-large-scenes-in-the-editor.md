# ADR 0099: scenes of ten thousand entities in the editor

Status: accepted (December 2026). Issue #329. No format changes, and the editor does what it did.

## Context

Nobody had measured the editor on a large level. On every frame it compared the scene with a copy of
it, resolved it whole, laid out a Hierarchy row per entity and drew a mark per item; every undo step
was a copy of the scene; and the parser and the save looked for each number from the start of the
file. With ten thousand entities a file took over a minute to open and three and a half to save.

The budgets of the issue, for 10,000 entities: 4 ms for an idle frame, 16 ms for a frame of a drag,
3 s to open, 1 s to save. The machine below is faster than those the editor is used on, so the goal
here was three times less than each. The issue does not say a drag of what: here the 16 ms are for a
drag of one entity, or of a selection of ordinary size. A drag that moves the whole level is measured
against them too, and is over (see Measures).

## Decision

1. **The scene notes where it is written** (`changes.rs`). `Doc::scene` is a `Tracked`: asking for one
   entity to write (`get_mut(path)`) notes its path, asking for the whole scene (`DerefMut`) notes
   everything, so code that says nothing is slow, not wrong. A level is often one entity that holds the
   rest, so what edits an entity and not its children (the Inspector, the transform tools) asks for it
   without them (`own(path)`), and nothing is noted when it comes back as it was. Once a frame the noted
   places, and only those, are compared with what they were, which gives the smallest patch. A field
   added to `Entity` is covered with no change (whole entities are compared); one added to `Scene` does
   not compile until it is compared.
2. **An undo step is a patch**, not a copy. "Unsaved changes" is one difference between the scene and the
   saved one: while it is there no other is looked for, and when it goes the noted places are.
3. **What is resolved is kept** (`kept.rs`) while the scene, the library and the baked assets have the
   same revisions. After an edit, `trino_scene::resolve_part` resolves that entity alone and puts its
   items in place; an edit of the environment takes its settings in and resolves no entity. It gives
   up, and the scene is resolved whole, when anything outside the entity could change: a name, a
   visibility, a prop, what is exported, a shadow caster, the number of items, a warning that comes or
   goes, whether the light is linear; and when more than a quarter of the entities changed, which is
   faster together. The fields of an item are listed, those that something outside it may be made from
   and those that nothing is: **a new field does not compile until it is on one side or the other**. The
   library is `Noted`: its revision goes up with every write, whoever makes it, so no
   caller has to say it changed.
4. **Lookups go by an index** (`index.rs`): what kinds of thing each item is, where, and a ball around
   it. A click is a ray against balls, then against the boxes of the few left, then against the
   triangles of those, nearest box first and no further than the answer needs (`viewport/picking.rs`,
   issue #414). Items are in the order
   of the tree, so an entity's are a range found by bisection. A tree of volumes was not needed: ten
   thousand balls are 0.1 ms, and there is nothing to rebuild while an entity is dragged. The transform
   tools (ADR 0101) take what is selected by those ranges, on an edit too; only what a drag can land on
   is gone through whole, once, as a drag over surfaces or by a vertex begins.
5. **The Hierarchy lays out the rows in sight** (and the one being renamed, dragged or scrolled to),
   above 300 entities. Which rows there are is made again when the tree, the library, what is open or
   the search change (`panels/hierarchy.rs::Outline`), and so is what other panels show of the whole
   scene: the names of its cells, its asset groups, who has a material (`census.rs`). The tree has a
   revision of its own, which an entity that only moves leaves alone, so none of it is made during a
   drag. Other lists as long as a scene (the entities a reference field offers, the draws a platform's
   budget names) lay out the rows in sight too (egui's `show_rows`, `theme::rows`), and what a reference
   offers, entities or blocks, is made again only when one may have changed.
6. **The marks of the Scene view are a picture** (`overlay.rs`), above 200 items: colliders and pins
   are painted once into a texture and shown as one rectangle until the camera moves. What is
   selected, and so may be dragged, is left out of it and drawn over it. The boxes around what is
   selected are a picture of their own when they are that many.
7. **What takes many whole resolves comes from a thread** (`later.rs`), above 200 entities and once the
   scene stops changing: the platform budgets (one per platform) and the problems of the asset groups.
   The ones before stay until then.
8. **The copy for a crash sends what changed** (`autosave.rs`, ADR 0104). Its thread has the scenes of
   the open documents. As an edit ends, the UI gives it the entities that changed since it last did,
   the same places the undo step is made from; the whole scene only when a document opens, when what
   changed is the list of the top entities, or when it is more than a quarter of the scene. That costs
   the memory of one more copy of each open scene. The Problems tab's check after a save reads the files
   on a thread of its own, and nothing it shows walks the scene on a frame.

## Measures

`TRINO_LARGE=500,2000,10000 cargo test --release -p trino-editor large_scene_table -- --ignored
--nocapture --test-threads=1` (`crates/editor/src/large_scene.rs`): the real `App` with no window, on a
generated level of groups of fifty, with a model on one entity in five, a collider on three in ten
and data on one in two. Ryzen 7 7700 (eight cores), Radeon RX 7800 XT, release. The times are the
processor time of the editor's thread, in milliseconds, with the triangles egui makes of the frame.
"Before" is the engine before this work; "after" has the blocks of props, the Problems tab, the kept
edits, the transform tools and the materials of ADRs 0097, 0098, 0101, 0104 and 0106 in it, and an
autosave running. The machine was busy with other work all along, which makes the times longer than on
a quiet one: the load average was 25 to 41 for "before" and 38 to 48 for "after". Each is the median of
three runs, each run's the median of 9 to 31 frames; "before" at 10,000 is one run, which took a
quarter of an hour. The same program measured both.

| ms (before → after) | 500 | 2,000 | 10,000 | budget |
|---|---:|---:|---:|---:|
| open | 202 → 7.7 | 3,055 → 19.6 | 75,456 → 83.8 | 3,000 |
| first frame after it | 19.0 → 5.2 | 74.9 → 8.2 | 425 → 30.4 |  |
| idle, nothing selected | 6.2 → 3.2 | 21.2 → 2.2 | 96.8 → 2.2 | 4 |
| idle, one selected | 6.3 → 2.9 | 21.2 → 1.9 | 101 → 2.0 | 4 |
| idle, all selected | 7.2 → 2.8 | 20.9 → 2.1 | 99.6 → 2.6 |  |
| the list of a reference open | 7.2 → 2.8 | 24.4 → 1.3 | 116 → 2.1 |  |
| drag one | 10.5 → 3.7 | 37.3 → 2.5 | 204 → 4.0 | 16 |
| drag each one, all selected | 12.4 → 5.2 | 53.1 → 9.9 | 735 → 38.3 | 16, **over** |
| edit a field | 9.9 → 3.8 | 35.9 → 2.6 | 203 → 4.1 |  |
| undo it | 10.7 → 5.1 | 40.6 → 10.6 | 175 → 43.1 |  |
| hide one, or show it | 9.6 → 5.1 | 39.9 → 10.4 | 176 → 39.8 |  |
| drag a value of the scene's | 15.6 → 4.3 | 68.4 → 3.4 | 319 → 5.6 |  |
| the camera turns | 7.4 → 4.2 | 19.8 → 9.0 | 76.1 → 11.8 |  |
| save | 580 → 14.9 | 8,999 → 60.6 | 221,104 → 303 | 1,000 |
| 200 undo steps of one moved entity | 132 MB → 37 KB | 527 MB → 37 KB | 2,633 MB → 37 KB | |
| idle, the root of all selected | 2.9 | 1.8 | 2.9 | 4 |
| drag the root of all | 4.6 | 5.8 | 20.0 | 16, **over** |

The last two rows are of the same level under one root, and have no "before"; nor have those of the
Scene view's tools (ADR 0101) and of the lists of ADR 0098:

| ms, with the tools | 500 | 2,000 | 10,000 |
|---|---:|---:|---:|
| the Move tool | 4.1 | 3.2 | 4.3 |
| over surfaces: its first frame | 3.2 | 2.3 | 3.8 |
| over surfaces | 3.9 | 3.1 | 4.4 |
| by a vertex: its first frame | 3.3 | 2.5 | 3.9 |
| by a vertex | 3.7 | 3.1 | 4.5 |
| edit a field, the pivot at the center | 3.9 | 2.9 | 3.7 |
| wireframe: the pointer over it | 3.0 | 2.1 | 2.1 |
| wireframe: the camera turns | 3.6 | 2.9 | 3.6 |
| colliders only: the pointer over it | 3.0 | 1.8 | 1.7 |
| colliders only: the camera turns | 3.2 | 2.6 | 3.6 |
| a material carried over the models | 2.9 | 2.1 | 2.9 |
| the list of the blocks open | 3.1 | 1.7 | 2.5 |

How far each is from its budget, at 10,000 entities: opening, with the first frame, 26 times under; a
frame of a drag of one entity 4 times; the save 3.3 times; an idle frame 1.4 to 2 times. The goal of
three times is not met by the idle frame, and it has nothing left to do with the scene: with 500
entities it takes no less. In a quieter minute, on an earlier commit, it was 1.2 to 1.4 ms.

**Two drags are over the 16 ms at 10,000 entities**: that of a root that holds the whole level (20.0 ms
and 24 MB a frame) and that of every entity selected by itself (38.3 ms). Both move all ten thousand, so
each frame places every one of them again and nothing can be kept from the one before. This is accepted:
a whole level is moved once in a while, to put it in its place, and the drag is slow then, not wrong. To
get under would take a second way to place entities (moving the items there are instead of resolving
them), which would have to agree with the resolver always. In a scene of 2,000 entities, which is more
than an ordinary selection, the same two drags move them all in 5.8 and 9.9 ms.

By the clock on the wall a frame of a drag took 36 to 79 ms at that load, against 9 to 64 with 500
entities; 12 to 71 against 13 to 23 with the load at 23 to 34; and 7.4 ms in the quieter minute. The
rest is waiting for a processor and for the threads the renderer draws the view with.

The frame that ends an edit (the row "edit a field") sends the copy for a crash (8). With the whole
scene in it, 14 MB, it took 13.2 ms at 10,000 entities, not 4.

An edit that reaches the whole scene (hide, rename, add, delete, a prop) resolves it all once: about
40 ms with ten thousand entities. Dragging a prop's number does it on every frame, so that drag is over
the 16 ms as well; it is not done yet.

Half of that, and of a frame while the camera turns, is egui making 69 MB of triangles of the marks:
the same triangles took 5 to 25 ms from one run to the next, so those rows move by as much. (The
median of the three runs before these gave 31 ms for the camera's.)

In a scene of more than 200 entities the items the Game view shows are resolved only while it is seen.

## Consequences

- `crates/editor/src/ui_tests_large.rs` guards the budgets by the work of a frame and not by its
  milliseconds, which a busy machine would fail. It counts that work (items resolved, rows laid out,
  marks made, entities compared, entities a walk went through, bytes asked for) at 2,000 and 10,000
  entities: a drag of the Move tool resolves the one item, no walk goes over the scene, and a frame of
  the larger scene asks for no more bytes than one of the smaller. `trino_scene::tally` has the two
  counters of the scene's own code: every walk over a scene and every `==` of two entities tell it,
  whoever asks, in builds with debug assertions. The same is counted of the transform tools, the views
  without faces, a material carried over the models and the list of blocks.
- What it does not count: a loop over the resolved items, or a walk of somebody's own over the entities
  that does not say `trino_scene::tally::visit()`, when it asks for no memory. For those one more test
  holds a frame of 10,000 entities to twice the thread time of the same frame of 2,000, the least of
  many. A narrower limit failed on a busy machine with nothing wrong (1.3 times). So it does not see what
  adds less than about 2 ms to a frame in a test build: a loop that reads one field of ten thousand items
  is 0.005 ms, and twenty of them pass. Nor does it see the time of other threads or of the graphics card.
- A wrong partial resolve would show a scene that is not the file's, so it is checked in three ways:
  `crates/scene/tests/resolve_part.rs` compares it with a whole one after thousands of random edits;
  in test builds the editor compares the two on **every frame of every UI test** of a scene of up to
  1,000 entities; and `kept.rs` walks random edits, undo, redo, saves, reloads and library changes
  beside a copy of the old document. The random edits cover blocks of props of every type, the
  project's schema of them, exact rotations and overrides of both. The thread's copies of the open
  scenes are compared the same way, in the tests that keep unsaved edits and after random ones
  (`autosave.rs`).
- A view is not drawn again until something that changes its picture does (`viewport.rs::RenderKey`, and
  `App::rev` on every frame of what plays, on the PC or on the console the Game view shows). Before, with
  the animations on, it was drawn on every painted frame, which hid what the key left out: the grid, the
  end of a LOD preview, of a caption and of a selection's glow, the clips paused, and what only the
  console plays. Those have their tests in `ui_tests_kept.rs`.
- In a scene of more than 300 entities a screen reader sees the Hierarchy rows in sight, not all.
- In a scene of more than 200 items the pin of what is selected, and the name of what is under the
  pointer, are drawn over the other pins, not in their turn.
- While the camera turns the marks are drawn every frame (12 to 31 ms with 10,000 entities), which is the
  slowest thing left. It has no budget in the issue.
- One file per level holds: the fallback of #337 (a level in several files) is not needed for the
  editor's sake at this size.
