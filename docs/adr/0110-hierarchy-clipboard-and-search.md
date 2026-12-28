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
   `./x` in what an instance changes is about that instance, and stays.
2. **The text of a copy says where it is from.** The clipboard holds RON, as before: one entity alone
   (any reader of an entity still reads it), several as a list. Its first line is a comment with the path
   each had, `// trino copy from ["yard/gate", "yard/lever"]`, since a path cannot be told from the
   entities. Text without that line, written by hand or by another program, is read as if it was at the
   root. So a copy goes from a scene to a prefab and back: `yard/gate` becomes `./gate` where the
   document names from its root.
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
   person types and says what is wrong with it. An instance is found by what the parts of its prefab have,
   as this instance changes them. Nothing in it asks where an entity is, so what was found stands while
   entities move, and is looked for again only when the text, the tree or the library changes.
6. **Duplicate in place is a command of its own** (Ctrl + Shift + D), beside the one that moves the copy a
   meter along X.

## Consequences

- No format changes. A copy made by an older editor pastes, and one of this editor with a single entity
  pastes in an older one (a comment is skipped).
- A move to another parent changes the paths of what moved, and references to it from the rest of the
  scene are not rewritten: as before, `scene check` and the Problems tab name them.
- Groups closed in the Hierarchy stay closed when their place changes: they are followed by name through
  an edit, an undo or a change of the file from outside.
