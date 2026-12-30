# ADR 0112: references follow a rename and a move

Status: accepted (December 2026). Issue #357. No format changes.

## Context

A reference in a scene is a path of names (ADR 0053), and a portal names a cell by the end of one. A
copy, a paste and a duplicate already give the references among the copies their new names (ADR 0110).
A rename or a move did not: renaming one object of a level broke every reference to it and to what is
below it, and the scene check reported them one by one.

## Decision

1. **The rewrite is `trino_scene::follow`,** pure and asked before the edit: `plan(scene, edit, refs,
   lib)` with `Reshape::Rename` or `Reshape::Move` returns what each entity's references change to, or
   why the edit would break one. The editor writes that and does the edit, in one undo step, and logs
   how many references changed. It walks what a copy walks: every type that names an entity (`Entity`,
   `Entities`, `Block`, `Blocks`, inside structures and lists of them), what an instance changes in its
   parts or adds to them, and the two cells of a portal.
2. **A reference follows what it named.** It named an entity when, on some platform, only one shown
   entity has its path (what the resolver takes there), or when only one entity has the path at all,
   hidden or not. One that names nothing, or two, stays as it is written; when the edit gives it
   something to name, the log says so. Parts of instances count. `./x` stays relative while what it
   names is under the same instance, and is written as a whole path when it no longer is.
3. **The edit is judged by the scene as it will be, on every platform.** What a reference resolved to
   before it resolves to after, what named nothing on a platform may there name only what the
   reference means, and that entity stays the only one of its path or one that is shown somewhere.
   Otherwise the edit is not done, and the message says which name and who refers. The same when the
   reference is one entity on some platforms and another on others and only one of the two would go:
   the way out is to move both together, or to clear the reference first. A name or a place that
   another entity already has is allowed, as before, when no reference minds. Nothing is renumbered
   behind the user's back. One exception: an entity that the edit hides (dragged under a hidden one)
   is named still when nothing else of its path is shown there, as when it is hidden in place.
4. **A portal goes on meaning the same cell.** Its text stays while it still finds that cell first;
   else it becomes an end of the new path, no shorter than what was written.
5. **In a prefab's own document only `./` references follow:** a whole path there is one of the scene
   the prefab is put in.
6. **Other files are not written.** A scene that is not open and a prefab are not this document's to
   change, and rewriting them would not be in the undo step. After the edit the editor says which of
   them still name the old path: the prefabs the document uses, the levels that list a file of the
   document and their other parts, a part that did not open, and, for a part renamed in a prefab, the
   scenes and prefabs that name it. The files of one level that is open are one document (ADR 0105):
   they are rewritten together.
7. **The Inspector's name field follows once, when the typing ends** (Enter, another row, a save), not
   at each letter: `gat` on the way to `gate` would otherwise take or lose references. A refused name
   goes back to the old one. What is being named, in this field or in a row of the Hierarchy, ends before
   a file is read again that may put another entity at its place: a file of the document, or, for a
   part of an instance, a prefab's. The field then lets go of the keyboard, typed in or not: what is
   typed next would be another's. Dropping the typing with a warning was the other choice; ending it
   loses nothing typed, and the file that is read then meets an edit like any other (one that the
   rename wrote is kept, and said). A second guard: the field keeps the name last typed, and when
   what is at its place has another, nothing is followed and a warning says so. The question asked on
   leaving or closing a tab takes the keyboard from the field, which ends the typing before its Save.

## Limits

- What puts an entity at another path without renaming or dragging it (Make Prefab, Unpack, Replace
  With Prefab) does not rewrite references.
- An edit of what thousands of entities refer to costs much more than a frame (see below).

## Consequences

- Moving, grouping by dragging onto an empty entity and moving to another file of a level keep the
  references. A reorder among siblings changes no path and writes nothing.
- A scene where nothing refers to what changed is saved with the same bytes as before this decision.
- A rename or a move reads every entity of the document once. A scene that is not open is found by
  reading the project's scene files when the edit is done.
- Measured on a scene of 10,000 entities (release, `large_scene_table`). Reading the references and
  deciding takes 4 to 9 ms. A rename or a move of an entity that nothing refers to cost 7 to 24 ms
  more than the same edit without the rewrite, on a loaded machine. One that 5,000 entities refer to
  costs much more than a frame, some 80 to 220 ms in that run: it is an edit of 5,000 entities, each
  one resolved again and kept in the undo step.
