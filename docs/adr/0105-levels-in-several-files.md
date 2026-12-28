# ADR 0105: a level in several files

Status: accepted (December 2026). Issue #337. Scenes v17; prefabs and TSCN unchanged.

## Context

A scene is one file, so a large level is one file that one person edits at a time. ADR 0099 measured the
editor on a scene of 10,000 entities and it holds its budgets, so this is not about speed: it is about two
people working on two ends of a level, and about opening one end of it.

## Decisions

### 1. A scene lists its parts

```ron
// scenes/valley.scene.ron
(version: 17, name: "valley", parts: ["valley/north", "valley/river"], entities: [ .. ])
```

- **A part is an ordinary scene file**, `<the level's folder>/<name>.scene.ron`, that also opens alone.
  Nothing in it says that it is a part: the same rocks can be in two levels.
- **The name is a path from the level's folder**, with `/` on every system, never up (`..`) and never from
  the root: a level and its parts move together, and a reader needs no project folder to find them.
- **One level deep.** A part with parts of its own is refused, with the two files in the message. A tree of
  files would need an answer to whose environment and whose order counts at each step, and a level of a
  game is a list.
- The level's file is written v17 only when it lists parts. The parts keep the version they need.

### 2. Joined in one place, as if they were one file

`Scene::load` gives the level's own roots, then each part's in the order of the list. The environment (its
camera, light, fog) is the level's; a part's is for when it is opened alone. `requires` is the level's
groups, then the ones only a part asks for.

Every program that reads a scene file reads it there: the bake, the export, the scene player, the shots, the
budget, the physics check. So a level in four files gives **the same blob, byte for byte,** as the level in one,
on every platform, with no code of its own in any of them, and no reader of a blob learns anything new.

`Scene::from_ron` still reads one file. `level::Level` is the level by its files, for an editor: each
root has `Entity::part`, which is in no file and says whose it is. A mark on the entity and not a table
beside the scene, because entities are moved, copied, sorted and undone in many places, and a mark goes with
them. `Scene::to_ron` writes the level's own file from it, `Level::part` gives each of the others, and a file
whose entities did not change comes out with the text it had.

### 3. A name path crosses files

`Entity("yard/lever")` leads to the entity of that name in the level, whatever file it is in, like
in one file. `scene check` reads a level whole and says each problem in the file and at the place where it is
written. Asked for a part, it checks the levels that list it: alone, a part may name what it has not got,
and that is not a mistake. A part that no level lists is a scene like any other.

Two roots with one name in two parts are fine until something refers to them, and then the reference is
refused, as in one file: a level has a hundred rocks called `rock`.

### 4. The bake keeps no parts

A console that wants to load a level in pieces declares each piece as a scene of its own
(`[scenes.valley_north] file = "scenes/valley/north.scene.ron"`), with its groups: what `load_group` and two
`BakedScene`s do already. Keeping the parts apart inside one blob would be a second way to say that, and node
indices, cells and the physics grid would cross them. A piece baked alone may not refer to another piece,
since the other may not be loaded, and the bake says so.

### 5. The editor opens the level, and saves the files that changed

- **One document.** Opening the level's file opens its parts: one scene, one selection, one undo. The
  Hierarchy has a row for each file over its roots. Two documents side by side would need an undo that
  crosses them, and moving an entity from one to the other is the most common thing to do with two files.
- **A save writes the files whose text is another now**, the parts first and the level's own last, so that it
  never lists a part with no file. `Doc::unsaved` names them, in the question on closing too.
- **A file changed outside is read alone**: the edits of the others stay, unsaved. A part with edits of its own is
  left as it is, like a scene. A copy kept for after a crash is of one file as well.
- **The file picked in its row takes what is created**; a child is in its parent's. Entities change file by
  the row's menu or by a drop on the file's row, and one undo brings them back.
- **Put away** (the eye of a file's row) takes a part out of the views, the picking and the selection, to work
  on the rest. It stays in memory: its edits are saved with the others, and Play and the export have
  it. Unloading it for real would save nothing that ADR 0099 did not, and would leave edits with no place to be.
- **A part that does not open says why** in its row, and nothing writes its file. **Removing a part** from
  the list keeps its file, and is refused while it has edits its file lacks.

## Not done

- A part placed somewhere else than where it was made, or twice: that is a prefab.
- A lock that says who edits a part. The files are text, and the project's version control says it.
