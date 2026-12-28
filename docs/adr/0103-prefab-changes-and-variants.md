# ADR 0103: an instance's changes one at a time, and prefab variants

Status: accepted (December 2026). Issue #334. Scenes v16, prefabs v14; TSCN unchanged.

## Context

An instance could change a part's material, tint, visibility, place, shadow, collider and props (ADR 0092).
One that needed another model or light in a part, a part more or a part less was unpacked, and stopped
following its prefab. Giving the changes to the prefab was all or nothing. And a prefab that is another
one with a red flag was a copy of its file, which the next change of the original did not reach.

## Decisions

### 1. Four more things an override says

```ron
overrides: [
    (target: "arm", model: Some(Replace((path: "models/long-arm")))),  // or Some(Remove)
    (target: "arm/lamp", light: Some(Replace((radius: 9.0)))),         // or Some(Remove)
    (target: "base", removed: true),
    (target: "arm", added: [(name: "blade", model: Some((path: "models/blade")))]),
]
```

- `model` and `light` are whole components, as `collider` was: their fields depend on each other. An
  override's `material` and `tint` go over its `model`.
- `removed` takes the part and what is under it out of the instance. On the root it does nothing, and a
  check says so: that is an instance to delete or hide.
- `added` are entities like any other, a prefab's instance among them, under the part and after the
  prefab's own children. What they refer to with `./x` is from the prefab's root, as in its parts.
  **They are of the file that has the instance**, so a second instance of the prefab under a part of the
  first is no circle; one in the prefab's own file, by whatever way, is, and is not drawn.
- **Every target is a part of the prefab as it is.** The order of the overrides does not matter, and an
  entity that one adds is not another's target: it is edited where it is written.
- Nothing past `resolve` knows of any of it. A scene whose instance has a change bakes, and exports, the
  bytes of one whose prefab was written that way: that is the test of each kind, on every platform.

### 2. A variant is a file with a `base` in the place of a `root`

```ron
(version: 14, base: (path: "prefabs/post", overrides: [
    (target: "arm", tint: Some((200, 0, 0, 255))),
]))
```

- It is what an instance is, so there is one set of rules for both, and one Inspector.
- Its tree is worked out in the library (`Library::derive_variants`), bases first, whenever a prefab is
  loaded, reloaded, edited or deleted. `Prefab::root` has it: whoever expands, draws or lists a prefab
  does not have to know. It is not in the file, so it can not go stale there.
- The root's name is the base's: a reference through an instance (`gate/post/arm`) holds when the instance
  changes from the one to the other.
- A base that is missing or comes from the variant itself leaves it without a tree: `expand` refuses it
  and says why. What a variant changes that its base lost is said once per scene, with the variant's name,
  not for every instance; `scene check` says it in the variant's file and nowhere else (§5).
- Its file is never written as the tree it works out to: it would stop following. The editor opens it as the
  instance of its base that it is (§6).

### 3. One change at a time

`PrefabInstance::changes()` lists them (`Change`: the part, and `Changed::{Model, Position, Prop("reach"),
Removed, …}`), `take` takes one out: dropped, it is reverted. `Library::apply_change_to_prefab` gives it
to the prefab, and the others stay.

- **The grain is what a person changed**: position, rotation and scale apart, a prop by its key, a block's
  switch, an added entity by itself; a model whole, with the material over it.
- **The instance looks the same after it**, the others have the change and nothing else. Both are tested
  as bakes, for each kind.
- **References are written again from the prefab's root**: `gate/post/base` becomes `./base`. One to
  something outside the instance is refused, for one change and for all: in the prefab it would point every
  instance at an entity of this scene. So is one, in a change given alone, to an entity that the instance adds
  and keeps: the other instances have none. (Given with it, both go.) So is an added instance of the prefab
  itself: that is a circle.
- **Given to a variant, a change is the variant's own** and the base stays. It is merged in what the
  variant already changes there: the newer value of a thing replaces the older, one to a part the variant
  added goes in that entity, and one that removes such a part takes it out of `added`. A model, a collider or
  a light that the variant itself gave, taken out, is out of the variant: it does not say `Remove` of what its
  base never had.
- **What means nothing to the prefab is said**: a part that is gone, a prop it does not have or has with
  another type, a part of a variant that no override of its base can name (the second of two with one name).
  Alone, such a change is refused and stays on the instance; among all of them it is left out, in no file, and
  named (`Given::{stale, unfit}`). `make_variant` answers the same way.
- **What was said of a part that is not there stays unsaid.** An entity given to the prefab may have the name
  of a part the instance still speaks of from before: that old change is dropped and named, or it would come
  to life on something it was never about.
- **A thing said twice counts once**: of two overrides of a part (nothing here writes them, a hand may) the
  newer goes to the prefab and the older goes too, or it would show again.

**The way in is the same.** `Library::edit_instance` takes the instance's tree after somebody worked on it
as if it were unpacked, and writes what differs as overrides, so a tool edits a part of an instance with the
code that edits any entity. What the instance already says is not written again, a value put back to the
prefab's (a part taken out and put back too) follows it again, and what no override can say (tags, a sprite)
is refused with its name. A part of the prefab is never taken out and put in again as the instance's own to
say it: it would stop following.

- **Each value is compared with the prefab's own**, part by part, in one walk of the tree: what is equal is
  not said, however it came to be. The cost is the prefab's size, not that times the changes.
- **A part that is moved, or renamed with something else changed, is one out and one in**, and nothing can
  tell it from a part deleted and another entity added. The edit is done, and its answer
  (`Edited::notes`) says which parts left and which entities are the instance's own now, whenever an edit
  has both: they do not follow the prefab. Only renamed, it is refused: that is an edit of the prefab. (An
  empty part has nothing to know it by: one out and an empty entity in is just that, and is noted.) A guess at
  which became which was left out: wrong, it would tie an entity to a part it never was.

`open_instance` and `close_instance` do that inside a scene: between the two the parts are entities of the
scene with the names the scene gives them, so selection, the gizmo and every command work on them as they
are. What saves, draws or keeps a scene sees it closed. A close that is refused leaves the entity as it was
when it was opened, and what was done in between is gone: a tool keeps a copy to give back beside the
reason. One at a path where the opened entity is not (something before it came or went) touches nothing and
can be done again with the right path. **What is compared is the prefab as it was when the instance was
opened** (`Opened` holds it): one that changes on disk in the meantime changes nothing of the edit, and is
followed in all the rest. A change it has no place for any more is written all the same and noted, with that
reason. `unpack` is the first half alone, and now keeps the references between the parts (they were left
relative to an instance that is gone).

### 4. An instance in the place of an entity

`Library::replace_with(scene, entities, prefab, keep)` is for a level full of copies made before there was
a prefab, or of instances of another one.

- The place, the name and the visibility stay. Children the prefab has nothing of stay the entity's own.
- With `keep`, every difference from the prefab becomes an override, so nothing in the picture moves: the
  root's own place and visibility too, where the old root and the new prefab's are not the same. The answer
  lists them, and what no override says (`lost`: tags, sounds, an animation graph… of the root, and every
  change an instance made that did nothing in its old prefab). In a part below the root such a difference
  replaces the part: `removed` and `added`.
- Without, the prefab is taken as it is, and the list is what that costs. Run on a copy of the scene, it
  is the report shown before anything changes.
- References follow, once each, from the rest of the scene and between what is replaced: `post-3/arm`
  becomes `post-3/post/arm`, into the instances inside it too. Entities are told apart by their place in the
  scene, not by their names; a name that led to several, or nowhere, is left as it is.
- **A portal goes on joining the cells it did.** It takes the first cell drawn whose name ends in what it
  says, so what it joins depends on the order of all of them, and an instance's parts are drawn before the
  children that stay. That order is not guessed at: the scene is resolved before and after, a portal that
  would join another cell is given the longer name of its own, and this again until none changes. One that can
  not have it (its names are in a prefab's file, the cell is gone, two cells have one name path) is told in
  `lost`: the portal, the cell it joined and the one it joins now.

### 5. `scene check` reads each thing once, in the file that says it

What an instance adds is in no other file, so the scene answers for its props, its tags and its rotations,
with the instance as the entity. A variant is checked as it is written, an instance of its base: its base's
own mistakes are the base's, and are not said a second time. What a variant changes in nothing is said in its
file, and not of the scenes and prefabs that use it; the bake, which reads no other file, still says it, and
stops at a wrong prop. A name from the scene's root in a base's file is said of whoever uses a variant of it.

**A file that baked goes on baking, to the same bytes.** A warning of `resolve` stops a bake, so a new one
is only about what no older version could write: a model or a light removed that is not there, the root
removed. (A collider that is not there was a warning from the start.) A material or a tint given to a part
without a model could always be written and always did nothing (a prefab whose part lost its model leaves
them behind in every scene): it is a warning of `scene check`, in the file that says it, and nothing of the
bake (`Override::look_problems`). Given to a prefab, it is left out and named like anything else that means
nothing there.

### 6. In the editor

**A part has a path.** It is the instance's, a mark (`parts::PARTS`), and the place in the tree the instance
shows. No entity of a scene is there, so what knows nothing of parts finds nothing and leaves them alone. The
Hierarchy's rows, the selection and the commands' paths are such paths. After an edit a part that is selected
is found again by its names, since its place among the others may be another one.

**What edits entities runs with the instance open** (§3): the Inspector, the Scene view with its tools, and
each command, once. They have no case for a part. Closed at the end of each, so what saves, draws or compares
the scene never sees it open, and the edit is an undo step like any other. Three things follow:

- The unpacked parts are kept from one frame to the next, and nothing is worked out while nothing changes: a
  selected part costs two moves a frame, whatever the size of the prefab.
- An edit an instance can not have is taken back whole, the scene is what it was before that frame or that
  command, and the reason is said once, however long the drag goes on. The Inspector shows it too, until
  something changes.
- A part of the prefab shows what an instance can say nothing of (its name, its tags, a sound, a camera…)
  greyed, with why. What the instance added is the instance's, and is edited whole.

**A click takes the instance, the next one the part.** Most clicks are for moving the whole thing. With a part
selected, a click on another part of the same instance takes that. Ctrl and Shift add and take away instances,
and a box takes entities, never parts. In a variant's own document a click takes a part at once: there is
nothing else in it. (Always the part, and a lamp post is taken apart by whoever drags it; a key to hold is
one more thing to know, and the Hierarchy is there for what is hidden behind another part.)

**An undo of an apply undoes both files.** An apply changes the instance, which is in the open document, and the
prefab, which is in a file that every scene reads, and is written at once, as it always was. The step holds the
file's text before and after: an undo takes the overrides back to the instance and writes the old text, and a
redo the new one. When the file's text is not what the apply left (somebody edited the prefab since, here or in
another program), the prefab stays as it is, only the scene goes back, and that is said: the edit made since
is worth more than a clean history. What was thought of and left out: two histories, one a document (an undo in
the scene would leave the change in the prefab, twice in the picture), and applying only on save (the other
instances would not follow on screen).

**A variant is a document whose one entity is the instance of its base** (`DocKind::Prefab { variant: true }`).
Its parts are edited as those of an instance in a scene, by the same code, and it is saved as the list of what
it changes. The entity itself has nothing to edit: its place, its name and its own children have no place in the
file, so what is asked of it is asked of the root of its parts, and a command that would leave anything else on
it is refused. A file that became a variant, or stopped being one, while it was open is not written over.

**Creating a variant writes a file, and an undo leaves it**, as an undo of Create Prefab always did: the scene
goes back to the instance with its overrides. Nothing refers to the new prefab then, and it can be deleted.

**A circle is refused before anything is put in the document**, with the name of what has this one
inside, whether it comes from a drop, a paste, a replacement or an apply.

**A replacement is seen before it is done.** The dialog runs `replace_with` on a copy whenever a choice in it
changes, and lists for each entity what it would keep as overrides and what it would lose.

## Not done

- An override that changes one field of a model or of a light and lets the rest follow the prefab.
- Another root for a variant: its root is the base's, changed.
- An override of a part inside a prefab nested in the prefab: that instance's own overrides, in the
  prefab's file, say it.
- `unity import` still unpacks what it unpacked (ADR 0056).

- The parts of an instance that is itself a part: such a part is selected, moved and removed whole. What an
  instance says of another one's inside is that one's to say (above), and a path has one mark.
- The Hierarchy's search finds entities, and an instance by what its parts have (ADR 0110), not the parts.

Limits, each with its reason:

- The parts of an instance have the prefab's order, and what it adds comes after them: put in another order
  alone, they go back to it.
- Of several things added under a part, one given to the prefab comes before those that stay, whichever it
  was: the prefab's children come first. What goes by the first of a name (a portal's cell, another entity of
  the same name) may find another one then: give them all, or give the names apart first.
- The second of two parts with one name can not be changed in an instance (no name finds it).
- While an instance is open, its parts' root replaced by another entity of that name and place is taken for
  the parts: the result looks right, and says more changes than it had to.
- Two instances of one name side by side, both open, one of them renamed: closing that one is refused, with the
  reason, until the other is closed. There is nothing else to tell them by.
- A portal inside a prefab names its cells in the prefab's file: `replace_with` can not change it there, and
  says when it joins another cell. One given to a prefab keeps the names it has.
- `replace_with` compares the portals as the PC draws the scene: a cell that only another platform has, or
  leaves out, is not looked at.
