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
- Until the editor can open one, it refuses to, and says to edit the file as text: a variant opened as the
  tree it works out to would be saved as that, and stop following. The changes of an instance of it can be
  applied, and go in its file as its own.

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
  instance at an entity of this scene. So is an added instance of the prefab itself: that is a circle.
- **Given to a variant, a change is the variant's own** and the base stays. It is merged in what the
  variant already changes there: the newer value of a thing replaces the older, one to a part the variant
  added goes in that entity, and one that removes such a part takes it out of `added`.
- **What means nothing to the prefab is said**: a part that is gone, a prop it does not have or has with
  another type, a part of a variant that no override of its base can name (the second of two with one name).
  Alone, such a change is refused and stays on the instance; among all of them it is left out and named
  (`Given::{stale, unfit}`).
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
  has both: they do not follow the prefab. Only renamed, it is refused: that is an edit of the prefab. A
  guess at which became which was left out: wrong, it would tie an entity to a part it never was.

`open_instance` and `close_instance` do that inside a scene: between the two the parts are entities of the
scene with the names the scene gives them, so selection, the gizmo and every command work on them as they are.
What saves, draws or keeps a scene sees it closed. A close that is refused leaves the entity as it was when it
was opened; one at a path where the opened entity is not (something before it came or went) touches nothing
and can be done again with the right path. `unpack` is the first half alone, and now keeps the references
between the parts (they were left relative to an instance that is gone).

### 4. An instance in the place of an entity

`Library::replace_with(scene, entities, prefab, keep)` is for a level full of copies made before there was
a prefab, or of instances of another one.

- The place, the name and the visibility stay. Children the prefab has nothing of stay the entity's own.
- With `keep`, every difference from the prefab becomes an override, so nothing in the picture moves: the
  root's own place and visibility too, where the old root and the new prefab's are not the same. The answer
  lists them, and what no override says (`lost`: tags, sounds, an animation graph… of the root, and what an
  instance changed in parts its old prefab had not). In a part below the root such a difference replaces the
  part: `removed` and `added`.
- Without, the prefab is taken as it is, and the list is what that costs. Run on a copy of the scene, it
  is the report shown before anything changes.
- References follow, once each, from the rest of the scene and between what is replaced: `post-3/arm`
  becomes `post-3/post/arm`. A portal goes on naming the cells it did. Entities are told apart by their
  place in the scene, not by their names; a name that led to several, or nowhere, is left as it is.

### 5. `scene check` reads each thing once, in the file that says it

What an instance adds is in no other file, so the scene answers for its props, its tags and its rotations,
with the instance as the entity. A variant is checked as it is written, an instance of its base: its base's
own mistakes are the base's, and are not said a second time. What a variant changes in nothing is said in its
file, and not of the scenes and prefabs that use it; the bake, which reads no other file, still says it, and
stops at a wrong prop. A name from the scene's root in a base's file is said of whoever uses a variant of it.

## Not done

- An override that changes one field of a model or of a light and lets the rest follow the prefab.
- Another root for a variant: its root is the base's, changed.
- An override of a part inside a prefab nested in the prefab: that instance's own overrides, in the
  prefab's file, say it.
- `unity import` still unpacks what it unpacked (ADR 0056).

Limits, each with its reason:

- The parts of an instance have the prefab's order, and what it adds comes after them: put in another order
  alone, they go back to it.
- Of several things added under a part, one given to the prefab comes before those that stay, whichever it
  was: the prefab's children come first.
- The second of two parts with one name can not be changed in an instance (no name finds it).
- While an instance is open, its parts' root replaced by another entity of that name and place is taken for
  the parts: the result looks right, and says more changes than it had to.
- A portal inside a prefab names its cells in the prefab's file: `replace_with` can not change it there.
