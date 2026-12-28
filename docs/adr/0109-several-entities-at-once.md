# ADR 0109: the Inspector on several entities, searchable references, list order, defaults

Status: accepted (December 2026). Issue #330. No scene, prefab, material or baked format changes.

## Context

With several entities selected the Inspector edited the last one clicked. A reference was a list without a
search, a list could not be put in another order except for structures, one place up or down at a time, there was
no way back to a default, and the values of a block could not be taken to another entity.

## Decisions

### 1. One Inspector: it edits the active entity, and what changed goes to the others

The panels draw and edit the active entity, as they did. Before them the Inspector keeps a copy of it (without
its children); after them `multi::Edit` compares the two and gives the others selected what changed. No panel has a
second form for the case of several.

**One rule**: an edit is what changed, not the new value. Only the leaf that changed is written (an axis, an
angle, a slot, an element, a key), what is beside it is as each entity has it, and a component is made, taken off or
replaced in another entity only by the action that says so by name. The rest follows from it:

- **A field, not its component.** `multi/fields.rs` takes every component apart by a macro that destructures it
  whole: a field added to one does not compile until it is listed. Colors, texts and asset paths are one value; a
  position is three. The position and the angles a part of an instance is given are three too.
- **What depends on another value goes only where that one is the same.** A clip, a chain of LODs and a material
  per submesh are of a model: they go to the entities with the same `path`, each slot by itself. A state and the
  parameters are of an animation graph. An entity that is given another mesh, graph or prefab loses the clip, the
  state and the parameters, or the overrides it had, and takes those the edit set with the new one; one that had
  the new one already keeps its own. The numbers of a shape or of a cone go to those of the same shape or kind;
  choosing the shape gives it to all, and those that had it already keep their numbers. Where two entities are of
  different meshes or graphs, what depends on them is not marked as different: it is not the same thing.
- **A component put on** ("Add component", "Give it to all") goes to those that lack it and leaves the others' as
  they are; one taken off goes from all. An outline is only put around a model, a graph only on the model it moves;
  how many were left out is said in a toast.
- **Tags, flags and groups** are there or not. The one put on goes to the end of the list of who lacks it, the one
  taken off goes from all, and the order each entity has them in is not touched.
- **A list is edited by element.** `Done::between` finds what was done to it: a value inside, an element that came
  or went, one that moved. That is done at the same place of the others' lists, where they have it; an element put
  at the end goes to the end of each. An edit of an element another list lacks is not for that one, and the list says
  so in words over its elements ("Fewer in the other one: ..."); a longer list is never cut to the length of the edited.
- **A platform's column** gives the field that changed. Going back to the look a platform follows is an action of its
  own, done to each.
- **An instance** takes what an edit changed in a part through the same entry of `overrides` a single edit makes
  or removes, if it is of the same prefab; one that changes that value already keeps its own when the first ticks it.
  An instance written before its part had several blocks has the first one's fields in another place (ADR 0097): both
  are put in one form to be compared (`multi::Form`), and who got nothing keeps the form it was written in.
- **A block of props** is the same one by its kind and which of that kind it is. What is done to the block itself
  (add, remove, move, another kind, paste) is a value, `BlockEdit`, done to each; how many had no such block is
  said in a toast.
- **What a button does is done to each**, with its own values (`Edit::each`): "Uniform scale" is each one's own X.
- **The name** is the active entity's alone: a reference is by name.

A value that is no number (a NaN in a file somebody broke) is like another: it is no edit.

`selection.rs` holds the active entity and the others as one value, private, set whole: no command can choose a new
active entity and leave the old others beside it.

### 2. Several values show as a dash, and choosing one gives it to all

A row whose field has several values marks its label with ≠ and shows a dash instead of the value; a box is
neither ticked nor not. The widgets read it from `theme::several`, set while the row is drawn, so the same
widget works in every panel.

Comparing before and after has one hole: choosing the value the active entity *already has* changes nothing, and
the others would keep theirs. So the widgets also say that somebody chose (`several::wrote`), and that field is
written whatever it had. A click on a marked label has the same in words: "Give all the value shown".

**Numbers.** Typing makes it the same in all. A drag, and a step of the up and down arrows (or a screen reader's), are
decided by what the number is:

- a position, an angle or a scale, of the entity or of a part of its instance, moves each entity's own: the first
  two by as much, the scale as many times. Twenty crates dragged up a metre stay a pile, and Up on a position that
  shows a dash moves each by a step: the number of the active entity, which the dash hides, is nobody's choice. It is
  worked out from the values before the move, not summed frame by frame, so a scale taken through 0 comes back
  as it was, and rounded as a person reads it; an exact rotation (ADR 0096) whose angles come back has the bits it had;
- any other number becomes one value. Its limits belong to its widget, and adding could leave them.

A number typed and then dragged, with no pause between, is two edits: the document closes the first as an undo step
(`Doc::begin_move`), and the drag starts from what was typed. One edit of twenty entities is one change of the document,
so undo, which coalesces a drag or a text into one step, needs nothing else.

### 3. What a default is

A field of props has the one its schema says, and a new element of a list of structures the ones of a new
group. A component has its type's `Default`, with the choices the entity made: the numbers of a cone are held to
a new cone's, and the kind to a new light's. A mesh, a sound, an effect, a graph, a prefab, the rooms of a
portal, a tag name something: they have no default and no mark, and a reset leaves them alone. A block without a schema has none either.

"Reset" asks for the default, it does not copy the active entity's: each entity goes back to **its own** defaults. So
"Reset sound to its defaults" leaves each its sound, one without the component is given none, and it is offered (and
reaches the others) when the active entity is at the default already and another is not.

A label whose field is not at its default has a bar at its left and "Reset to default" in its menu; a block and a
component with such a field have a button at the end. The marks are in the label, not in a button per row: the
Inspector is 300 px wide in the smallest window, and a row there has no room for one more.

### 4. One picker

`panels/pickers.rs` has the field of every reference: to an entity, to a block, to an asset. It opens a list that
has a search box from sixteen options on, takes what is dragged from the Hierarchy or from Assets (and shows in
red that it does not take it), and has a button that goes to what is named.

A name leads to the first entity that has it, so one dropped that another hides (two of a name, or one called
`a/b` beside the `b` in `a`), and one that is hidden, is refused with the reason.

The names are worked out when a list first opens and kept until the scene has others (`pickers::Names`, which the app
starts anew when it resolves the scene whole, ADR 0099); what is typed filters them once; only the rows in view are laid
out.

The field's own part of the frame it opens in, on the 10,000 entities of issue #329, is 0.7 to 1.0 ms of the
processor in a development build; the whole frame is under Measures. A test holds the field to 16 ms and counts its
work, which a slow machine does not change: one list, one filter, under 200 rows.

### 5. Values on the clipboard are text, and say what they are

`Light((kind: Point, ...))`, `Props((kind: "patrol", ...))`: RON, as an entity copied is, and never read as one. A
paste on another component, or on a block of another kind, is refused with both names. On a block, a field the schema
refuses stays as it was and is named. The paste is on every entity selected that has the component, in one step.

The text comes from the system in a later frame. If the selection is another one by then nothing is pasted, and if
none comes in three frames (the clipboard is empty) the wait ends: both are said, and the next Ctrl+V is its own.

## Measures

A whole frame of the editor on the scene of 10,000 entities of ADR 0099, by how many are selected: milliseconds of the
processor on the editor's thread, egui's triangles included, a release build with no window, Ryzen 7 7700. A field is
dragged by the pointer in the Inspector. The budgets of issue #329 are 4 ms for an idle frame and 16 ms for one of a drag.
`TRINO_LARGE=10000 cargo test --release -p trino-editor selection_table -- --ignored --nocapture --test-threads=1`
makes the table, with the time on the wall and the bytes asked for.

| selected | 1 | 20 | 100 | 9,801 | budget |
|---|---|---|---|---|---|
| idle | 0.9 | 1.0 | 2.2 | 1.8 | 4 |
| a reference opens (its longest frame) | 2.8 | 3.2 | 3.4 | 6.5 | 16 |
| a reference open | 1.0 | 1.1 | 1.1 | 2.5 | 4 |
| a position dragged | 3.3 | 3.7 | 4.0 | **62.9** | 16 |
| a number of the props dragged | **17.9** | **19.3** | **18.9** | **51.7** | 16 |
| undo | 17.3 | 21.6 | 18.8 | 49.0 |  |

- **The size of the selection costs little up to a hundred.** Twenty lamps are as fast as one.
- **A reference opens within the budget** at every size. Its longest frame has the names of the scene in it, gone through
  once after the scene has others.
- **A number of the props dragged is over the 16 ms, with one entity selected as with twenty.** An edit of props
  resolves the whole scene (ADR 0099: another entity may name it, and a warning may come or go), which is nearly all of
  that frame. It is not the selection's, and is not solved here.
- **Every entity selected is over the budget in any drag**: each frame writes, compares and places 9,801 of them.
- On the wall the same frames took longer, by what else the machine did (its load was 25 to 35): up to 6 ms for a
  reference that opens and 9 ms for a position dragged with up to a hundred selected, 26 to 40 ms for a prop.

`ui_tests_large.rs` holds the work of an edit of twenty to that of twenty, and that of an idle frame and of a list that
is open to none, whatever the machine.

## Consequences

- A component added to the format has to be listed in `multi::write` and `multi::differ` (both destructure
  `Entity`), and its rows drawn with `marks.row("component.field")` to have marks. A test reads the paths in the
  panels and fails on one that is no field.
- The undo step still clears the selection down to the active entity (as before).
- With thousands selected, where they differ is worked out when the selection or the document changes, not in
  an idle frame (`multi::Watch`): the key is two numbers, and no path is read to know that nothing changed.
- A field that names something is listed in `multi::NO_DEFAULT`; a test holds the list to what a reset does.

## Not done

- The parts of an instance are not entities of the scene here: editing them from the Hierarchy is issue #334.
- A material edited inside the Inspector is shared, and is not a field of the selection.
- What an instance changes in its parts has no ≠ nor bar: the panel shows the values of the active one, and an edit of a
  part goes to the other instances of the same prefab all the same.
- The settings of the scene and of an asset have no marks of what is not the default.

## Tested

`crates/editor/src/multi/tests.rs` (no window): every entity of the repository's scenes turned into others and back;
for some fifty edits of one leaf, that each changes that leaf in every other entity and nothing beside it, and that two of
them give the same in either order; each rule above, the defaults, the clipboard. `crates/editor/src/ui_tests_multi.rs`: the six items of the issue in
the editor, each action one undo step, the smallest window, and 10,000 entities.
