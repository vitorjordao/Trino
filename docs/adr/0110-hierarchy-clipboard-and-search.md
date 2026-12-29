# ADR 0110: copies, moves and searches in the Hierarchy

Status: accepted (December 2026). Issue #333. No format changes.

## Context

The Hierarchy put a dragged row under another one, always as the last child: the order of siblings,
which is the order entities are drawn, exported and found in, could only be changed in the text. Copy
took one entity, paste put its text in the scene, and a reference inside it still named the original.
The search looked at names.

A reference in a scene is a path of names (ADR 0053): `yard/gate`, or `./gate` in a prefab. A copy has
another path, so what a copy means for references had to be decided, and what its text looks like when
several entities are copied.

## Decision

1. **References follow a copy, inside the copy.** Among entities copied together a reference names the
   copy; one to anything else stays as it was written. It is one rule for paste and duplicate, in one
   function (`trino_scene::clip`), for every type of reference there is: `Entity`, `Entities`, `Block`,
   `Blocks`, those inside structures and lists of them, what an instance changes in its parts, and the
   two cells of a portal. A reference under a copied entity follows the longest path that was copied.
   `./x` in what an instance changes is about that instance, and stays; so a reference there to an entity
   that is copied into a prefab with it has no way to be written, and is left as it was for the check of
   the prefab to name.

   A portal names a cell by the end of its path, down into the instances (`inn/bar` is the `bar` of the
   prefab in `inn`), and means the first of the document that ends so. The copy asks the library which one
   that is, and when it was copied too, names its copy by the whole path. The number a copied entity gets is
   in the path of no other cell, so no portal joins another room by it. When the cell a portal means is not
   copied, but one that is ends the same, the text of the copy has the whole path after a `/` (`/room`), and
   pasting takes the `/` off.

   What an instance adds to its prefab is copied with it, and its references, cells and portals are the
   copy's as any others, those of an instance that an instance adds too. What is a prefab inside itself is
   one rule, `prefab::Around`, for the resolver, `authored`, copies and the search (ADR 0103).
2. **The text of a copy says where it is from.** The clipboard holds RON, as before: one entity alone
   (any reader of an entity still reads it), several as a list. Its first line is a comment with the path
   each had, `// trino copy from ["yard/gate", "yard/lever"]`, since a path cannot be told from the
   entities. Text without that line, written by hand or by another program, is read as if it was at the
   root. So a copy goes from a scene to a prefab and back: `yard/gate` becomes `./gate` where the
   document names from its root.

   What an entity does not have is an error and nothing is pasted: the text of a whole scene or prefab, or
   a component of a newer version. (Inside a component what is not known is left out, as in a file.)
3. **A place is a parent and a number.** `Scene::move_to(paths, parent, at)` takes several entities to a
   place among the children of one, in the order of the tree, as one edit; `None` when the place is
   inside one of them. The panel only says which place a pointer means. The upper and the lower quarter of
   a row are the edge between two rows, the half in the middle is the row. Where groups end several levels
   meet at one edge, and how far to the right the pointer is picks one; the line starts at that level.
4. **A row that is dragged takes the selection it is in with it**, and only itself when it is not in it.
   Shift + click selects from the active entity to the row, over the rows there are; Ctrl + click adds one
   or takes it away. (Shift did the same as Ctrl.)
5. **One small grammar for the search**, in `trino_scene::search` with no editor in it: words are of the
   name, `tag:`, `kind:`, `has:` and `field:` are of the rest, all of them have to hold. It reads what a
   person types and says what is wrong with it. An instance has what the parts of its prefab have, as this
   instance changes them, beside what it has itself: `tag:hazard kind:patrol` finds one with the tag in the
   scene and the block in the prefab. A prefab that contains itself is looked into once. Nothing in it asks where an entity is, so what was found stands while
   entities move, and is looked for again only when the text, the tree or the library changes.
   What is done to all the rows of a search, or to a range of them, is done to what it found, not to a row
   that is shown for what is under it: that one hides the rest of its own.
6. **Duplicate in place is a command of its own** (Ctrl + Shift + D), beside the one that moves the copy a
   meter along X.
7. **No save replaces another program's text in silence.** A text that comes over unsaved edits is not
   loaded, and the document knows it. While the person was told of it over the edits that are there, a save they
   ask for replaces it. Otherwise the first one is refused with what to do, and the next one replaces it. A save
   on the way to something else, which is Play or going back from a prefab, never does, and what it was on the
   way to does not happen. Play is refused with nothing to save too: the game reads the file, so it would run
   what is not on the screen. Going back from a prefab with nothing of its own to write saves nothing, and
   goes: the other program's text stays. A text that cannot be read is not replaced by a save: somebody is mending it.
   Two things do replace one: Recover, whose question says so, and a save over a file that the editor's own save left
   half written. A write that fails and leaves the file as it was changes nothing of this.
   A prefab whose file cannot be read is not opened, since the library still has the one before it, and nothing
   writes over it from the scene. ADR 0105 section 5 holds the same for each file of a level.

## Consequences

- No format changes. A copy made by an older editor pastes, and one of this editor with a single entity
  pastes in an older one (a comment is skipped).
- A move to another parent changes the paths of what moved, and references to it from the rest of the
  scene are not rewritten: as before, `scene check` and the Problems tab name them.
- The first line of a copy is read by count. In a text with an entity more or fewer than it says, added or
  taken out by hand, it means nothing: the entities are read as if they were at the root, and references
  that were by a longer path stay on the originals.
- **A copied portal can join another room than the one it meant, when it is pasted before it.** A portal
  means the first cell whose path ends with the name it has, and the whole path of a cell at the root is its
  name alone: nothing longer tells it from the others. Take `group`, `room` and `house(room, door)`, in this
  order, where the door says `/room` in the copy because it means the room at the root. Pasted under `group`,
  the door says `room`, and the first path that ends so is now `group/house-2/room`: it joins the copy's own
  room. So does every portal of the scene that says `room`, those that were there included, as with any new
  cell before this. Nothing warns. Pasted after the room it means, the copy is right. Only a way to write
  "from the root" in the format would end this, and there is none.
- A copy with a portal goes over the scene's entities to know which cells there are, and so does each paste
  of one with a cell. Only instances with a cell in what they add, in their prefab or in a prefab in either, are opened, once
  each time. Among 10,000 instances of a prefab of 20 parts with none, a duplicate takes 4 ms and an Array
  of 20 takes 22 ms (2 and 17 ms with no portal in the copy; 43 and 452 ms when every instance was opened).
  Among 1,000 instances of one that has a cell they take 5 and 49 ms. Best of 8 to 12 runs, on a busy
  machine.
- A search over ten thousand plain entities takes about 3 ms. An instance that changes something in its
  prefab is looked into by itself, so ten thousand of those, each with twenty parts, take about 0.3 s at
  every key typed. Those that change nothing are asked about once for each prefab.
- The order of rows is changed with the pointer only: no key and no item of a menu moves one up or down. A
  screen reader hears the same name for a row the search found and for one shown for what is under it.
- Groups closed in the Hierarchy stay closed when their place changes: they are followed by name through
  an edit, an undo or a change of the file from outside. So is the row of a level's file, by the file's name.
