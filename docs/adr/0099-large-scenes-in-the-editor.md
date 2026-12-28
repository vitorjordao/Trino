# ADR 0099: scenes of ten thousand entities in the editor

Status: accepted (December 2026). Issue #329. No format changes, and the editor does what it did.

## Context

Nobody had measured the editor on a large level. On every frame it compared the scene with a copy of
it, resolved it whole, laid out a Hierarchy row per entity and drew a mark per item; every undo step
was a copy of the scene; and the parser and the save looked for each number from the start of the
file. With ten thousand entities a file took over a minute to open and three and a half to save.

The budgets of the issue, for 10,000 entities: 4 ms for an idle frame, 16 ms for a frame of a drag,
3 s to open, 1 s to save. The machine below is faster than those the editor is used on, so the goal
here was three times less than each.

## Decision

1. **The scene notes where it is written** (`changes.rs`). `Doc::scene` is a `Tracked`: asking for one
   entity to write (`get_mut(path)`) notes its path, asking for the whole scene (`DerefMut`) notes
   everything, so code that says nothing is slow, not wrong. Once a frame the noted places, and only
   those, are compared with what they were, which gives the smallest patch. A field added to `Entity`
   is covered with no change (whole entities are compared); one added to `Scene` does not compile
   until it is compared.
2. **An undo step is a patch**, not a copy. "Unsaved changes" is a comparison of the same places.
3. **What is resolved is kept** (`kept.rs`) while the scene, the library and the baked assets have the
   same revisions. After an edit, `trino_scene::resolve_part` resolves that entity alone and puts its
   items in place; an edit of the environment takes its settings in and resolves no entity. It gives
   up, and the scene is resolved whole, when anything outside the entity could change: a name, a
   visibility, a prop, what is exported, a shadow caster, the number of items, a warning, whether the
   light is linear; and when more than a quarter of the entities changed, which is faster together.
   The fields it may replace are listed; **a field it does not know that differs is a reason to give
   up**. The library is `Noted`: its revision goes up with every write, whoever makes it, so no
   caller has to say it changed.
4. **Lookups go by an index** (`index.rs`): what kinds of thing each item is, where, and a ball around
   it. A click is a ray against balls, then against the boxes of the few left. Items are in the order
   of the tree, so an entity's are a range found by bisection. A tree of volumes was not needed: ten
   thousand balls are 0.1 ms, and there is nothing to rebuild while an entity is dragged.
5. **The Hierarchy lays out the rows in sight** (and the one being renamed, dragged or scrolled to),
   above 300 entities. Other lists as long as a scene (the entities a reference field offers, the
   draws a platform's budget names) do the same (egui's `show_rows`, `theme::rows`), and the names a
   reference offers are made again only when one may have changed.
6. **The marks of the Scene view are a picture** (`overlay.rs`), above 200 items: colliders and pins
   are painted once into a texture and shown as one rectangle until the camera moves. What is
   selected, and so may be dragged, is left out of it and drawn over it.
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
"Before" is the engine before this work; "after" has the blocks of props, the Problems tab and the kept
edits of ADRs 0097 and 0104 in it, and an autosave running. The machine was busy with other work all
along, which makes the times longer than on a quiet one: the load average was 25 to 41 for "before" and
24 to 28 for "after". Each is the median of three runs, each run's the median of 9 to 31 frames;
"before" at 10,000 is one run, which took a quarter of an hour. The same program measured both.

| ms (before → after) | 500 | 2,000 | 10,000 | budget |
|---|---:|---:|---:|---:|
| open | 202 → 6.9 | 3,055 → 18.6 | 75,456 → 81.7 | 3,000 |
| first frame after it | 19.0 → 5.3 | 74.9 → 11.8 | 425 → 44.7 |  |
| idle, nothing selected | 6.2 → 2.9 | 21.2 → 1.8 | 96.8 → 2.4 | 4 |
| idle, one selected | 6.3 → 3.0 | 21.2 → 1.9 | 101 → 1.4 | 4 |
| idle, all selected | 7.2 → 3.2 | 20.9 → 2.8 | 99.6 → 4.9 |  |
| the list of a reference open | 7.2 → 2.9 | 24.4 → 1.8 | 116 → 2.3 |  |
| drag one | 10.5 → 3.6 | 37.3 → 2.7 | 204 → 4.4 | 16 |
| drag each one, all selected | 12.4 → 6.2 | 53.1 → 13.1 | 735 → 52.8 |  |
| edit a field | 9.9 → 4.2 | 35.9 → 2.7 | 203 → 4.5 |  |
| undo it | 10.7 → 5.8 | 40.6 → 10.6 | 175 → 55.0 |  |
| hide one, or show it | 9.6 → 5.7 | 39.9 → 13.2 | 176 → 51.8 |  |
| drag a value of the scene's | 15.6 → 3.9 | 68.4 → 3.4 | 319 → 4.9 |  |
| the camera turns | 7.4 → 4.5 | 19.8 → 9.0 | 76.1 → 12.9 |  |
| save | 580 → 14.3 | 8,999 → 60.3 | 221,104 → 304 | 1,000 |
| 200 undo steps of one moved entity | 132 MB → 37 KB | 527 MB → 37 KB | 2,633 MB → 37 KB | |

How far each is from its budget, at 10,000 entities: opening, with the first frame, 24 times under;
a frame of a drag 3.6 times; the save 3.3 times; an idle frame 1.7 to 2.9 times. The goal of three
times is not met by the idle frame, and it has nothing left to do with the scene: with 500 entities it
takes no less. In a quieter minute it was 1.2 to 1.4 ms, 2.9 to 3.5 times under.

By the clock on the wall a frame of a drag took 18 to 28 ms at that load, against 11 to 30 with 500
entities, and 7.4 ms in the quieter minute: the rest is waiting for a processor and for the threads
the renderer draws the view with.

The frame that ends an edit (the row "edit a field") sends the copy for a crash (8). With the whole
scene in it, 14 MB, it took 13.2 ms at 10,000 entities, not 4.5.

An edit that reaches the whole scene (hide, rename, add, delete, a prop) resolves it all once: about
50 ms with ten thousand entities. Dragging a prop's number does it on every frame.

## Consequences

- `crates/editor/src/ui_tests_large.rs` counts the work of a frame (items resolved, rows laid out,
  marks made, entities compared, bytes asked for) at 2,000 and 10,000 entities, so the budgets hold on
  a busy machine: a drag resolves one item, and a frame of the larger scene asks for no more bytes
  than one of the smaller.
- A wrong partial resolve would show a scene that is not the file's, so it is checked in three ways:
  `crates/scene/tests/resolve_part.rs` compares it with a whole one after thousands of random edits;
  in test builds the editor compares the two on **every frame of every UI test** of a scene of up to
  1,000 entities; and `kept.rs` walks random edits, undo, redo, saves, reloads and library changes
  beside a copy of the old document. The random edits cover blocks of props, exact rotations and
  overrides of both. The thread's copies of the open scenes are compared the same way, in the
  tests that keep unsaved edits and after random ones (`autosave.rs`).
- In a scene of more than 300 entities a screen reader sees the Hierarchy rows in sight, not all.
- In a scene of more than 200 items the pin of what is selected, and the name of what is under the
  pointer, are drawn over the other pins, not in their turn.
- While the camera turns the marks are drawn every frame (13 ms with 10,000 entities), which is the
  slowest thing left. It has no budget in the issue.
- One file per level holds: the fallback of #337 (a level in several files) is not needed for the
  editor's sake at this size.
