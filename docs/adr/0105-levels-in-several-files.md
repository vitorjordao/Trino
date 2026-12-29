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
  game is a list. The refused one is still a level: every tool that goes through a project's scenes goes
  through it too, by itself, instead of leaving it out because somebody listed it.
- **A part is a file, not a spelling.** `a/./b`, a path from the root and a link lead to the same file as
  `a/b`. What asks whether two scene files are one compares the files and not the paths (`level::real_file`):
  the reader of a level, `scene check`, the list of a project's scenes and the manifest's. A level cannot list
  one part twice under two names, and a part reached through a link is still a part.
- **A level is its file and its parts'.** The names in the list are looked for in the folder the level was
  opened from. So a link beside a level is that level, and a link to it in another folder is a level of its own
  when that folder has other parts (`level::real_files`): `scene check` goes through those too, and so do the
  commands that go by the manifest when it names the link.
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

Only a root has the mark: what is under it is in its file. So a root that goes under another entity is in that
one's file from then on, and a child that is taken out to the root stays in the file it was in. A duplicate is
in the file of its own. A copy is text, with no file: pasted at the root it goes to the level's own, unless the
tool gives it another (`Entity::part`, before `Clip::paste`).

### 3. A name path crosses files

`Entity("yard/lever")` leads to the entity of that name in the level, whatever file it is in, like
in one file. `scene check` reads a level whole and says each problem in the file and at the place where it is
written: by the entity's place and not by its name, since two parts may each have a `rock`. Asked for a part,
it checks the levels that list it: alone, a part may name what it has not got, and that is not a mistake. A
part that no level lists is a scene like any other.

- **Where a level is looked for:** under the project's `scenes/`, and in every folder above the part up to
  the project's own. A level lists files of its folder or below it, so those are all the places of the
  project that can list this one, but for a link from somewhere else. A file outside the project is checked
  alone.
- **A part of several levels** is right in one and wrong in another. Its problems name the levels that have
  them (`(in the level scenes/bay.scene.ron)`), in the terminal and in the editor's Problems tab, and one that
  several have is one line that names them all, not a line for each. An entity with the same mistake twice, in
  two of its materials for example, has two lines, as in a scene in one file, and both name the same levels. A
  part of one level says nothing of it.
- **A part that is not a scene file's text** (it does not parse, or is no text at all) is a mistake in that
  file, said there once however many levels list it. A part that is missing, or may not be one, is a mistake in
  the list.
- **A level that does not parse has its parts still.** What it lists is read from its text, so the parts are not
  taken for scenes of their own, with references that lead nowhere. Until the level is mended they are not
  checked in it, and its error says so. The list is the scene's own `parts`: the word in a string, in a comment
  or in another field is none. When the mistake is in the list itself, or a quote, a bracket or a `*/` that is
  missing may hide it, the text no longer says what the list was: then every scene whose name is in the stretch
  of text after the first `parts` counts as a part (`level::parts_of`), wherever that word is. One that is none
  waits for the mend with them, which costs a second run of the check; a mistake that is not there costs a
  search for it. A listed file that is a level is checked by itself here too.

Two roots with one name in two parts are fine until something refers to them, and then the reference is
refused, as in one file: a level has a hundred rocks called `rock`.

### 4. The bake keeps no parts

A console that wants to load a level in pieces declares each piece as a scene of its own
(`[scenes.valley_north] file = "scenes/valley/north.scene.ron"`), with its groups: what `load_group` and two
`BakedScene`s do already. Keeping the parts apart inside one blob would be a second way to say that, and node
indices, cells and the physics grid would cross them. A piece baked alone may not refer to another piece,
since the other may not be loaded, and the bake says so.

So the manifest says how a level is loaded, and `cargo xtask assets check` and `assets report` hold each scene to
a console's RAM by it:

- A level whose parts are not declared is loaded whole: its file, with the groups of all its parts.
- **A level with a declared part, and not declared itself, is loaded in pieces.** Its whole is never in RAM, so it
  is held to no budget as one; each declared piece is, wherever its file is. The check of the groups (does
  something draw what no group loads) still goes through the level whole, and what is wrong in a declared piece
  is said of the piece. A mistake of the level's own is said of the level, also when a piece has the same one.
- **One declared part is enough for that.** Nothing says when the parts that are not declared are in RAM, so
  they are held to no budget, and that may be a line forgotten in the manifest: `assets check` names each of them
  in a note (`no_budget` in its JSON). A note and not an error: a project may load them with code of its own.
- A level declared beside its pieces is loaded whole somewhere, and is held to the budget too.

### 5. The editor opens the level, and saves the files that changed

- **One document.** Opening the level's file opens its parts: one scene, one selection, one undo. The
  Hierarchy has a row for each file over its roots. Two documents side by side would need an undo that
  crosses them, and moving an entity from one to the other is the most common thing to do with two files.
- **A save writes the files whose text is another now**, the parts first and the level's own last, so that it
  never lists a part with no file. `Doc::unsaved` names them, in the question on closing too.
- **What is on the screen goes with the undo; what the disk has does not.** For each part, whether it is in the
  level or why not, and what its file says besides its entities, are in each undo step beside the scene. The text
  each file had when it was last read or written, and what it is known to have now, are facts about the disk, and an
  undo changes no disk. From the two:
  - **The document is saved only when what is on the screen is what is on disk, in every file.** An undo past a
    reload, a file deleted or broken outside, a mended part that an undo hid again: all are unsaved.
  - **A save writes over no text that was never shown here**, nor writes a part whose entities are not in the
    level. It looks at each file it is about to write. One with another text stops it, with the reason, and a
    save that was asked for goes over that text the next time. A warning that came with edits ("Save keeps
    yours") counts as that reason only while there are edits to keep: once they are undone the editor says that
    the file has changes it does not show, and the first save after is refused again. A text that says what is
    shown, in another layout, is refused as that.
  - **Play, and going back from a prefab, never go over such a text.** They save on their way, and neither
    happens then: what they say is that File › Save replaces it. Play asks for every file of the level first,
    so that it runs nothing that is not on the screen (ADR 0110 decision 7).
  - **A broken file is never written over**: somebody is mending it. Mend it or delete it. One with no edit
    here stays out of the save, which writes the others; the document says so and stays unsaved. The exceptions
    are Recover, whose question says that it replaces the file, and a file that a save of this document left
    half written. A write that fails and leaves the file as it was is no such save: what was known of the file
    stays. A prefab's file that is a variant now, or a whole prefab where a variant is open, is not called
    broken: undoing the edits leaves it as it is.
  - **It writes all the files or none** for what can be seen before writing: a text that may not be written
    over, a folder in the place of a file, two names that turn out to be one file. An entity may have gone from
    one file to another. What only the write finds (a disk that fills up, a read-only file, a folder that is a
    file, a link to nowhere) leaves the files before it written: the error names the file, what was saved and
    what was not, and the document knows it too. What was written is told of as after any save: the comments it lost,
    and the project's `after_save` command.
  - **A file with edits in two documents** (a part open by itself beside its level) is written by the first of
    them that can be saved, in Save All and in the question on closing. The other is then refused, and both are
    named: a warning that the same save gave is no answer. A document that wrote nothing holds back no other.
  - What stays out of a save is said after it.
  All of this holds for a scene in one file and for a prefab.
- **A file changed outside is read alone**: the edits of the others stay, unsaved. A part with edits of its own is
  left as it is, like a scene; so is the level's own file when it no longer lists a part that has edits. A part that is
  a link is followed at the file it leads to. A copy kept for after a crash is of one file as well, and only of
  a file with an edit in it, one that is gone, or one that a save left half written: what is on the screen is
  then the only whole copy of the last two, edits or none.
- **The order between roots of two files is in no file**, so changing only that is an undo step and nothing to save.
- **The file picked in its row takes what is created**; a child is in its parent's. Entities change file by
  the row's menu, or by a drop: on a file's row, between the roots of another file, or on an entity of it. A part
  of an instance goes out of its instance by any of these, and one undo brings all of it back.
- **There is no unload: there is "put away", which hides.** The issue asked for parts that load and unload in the
  editor. The eye of a file's row takes a part out of the views, the picking, the selection and the search (which
  says how many it matches there), to work on the rest,
  and **the part stays in memory**: it frees none, its edits are saved with the others, its problems stay in the
  Problems tab, and Play and the export have it. Unloading it for real would save nothing that ADR 0099 did not, and
  would leave edits with no place to be.
- **A part that does not open says why** in its row, and nothing writes its file. A name listed twice is one part, the
  first, and the second row says so. **Removing a part** from the list keeps its file, and is refused while it has edits
  its file lacks.
- **A new scene does not take the name of a part** that an open level lists and has not saved yet. Nor does a
  new part take, while it has no file, a name that differs only in case from another of the list: on some
  systems they would be one file.

## Not done

- **A part opened by itself** has its references to the level's other files as errors in the Problems tab, while
  `scene check` says nothing of them (section 3). The tab's live rows come from resolving the open document, which does
  not know that a level lists it; to know, it would read every level of the project when a scene opens and again when
  one changes, and then tell these errors from real ones by their text. Open the level to work on what crosses files.
- **A part put away is still in memory** (section 5).
- Between a save's look at a file and its write another program can still write it. No editor of text files closes that
  gap without a lock.
- A part placed somewhere else than where it was made, or twice: that is a prefab.
- The budget of collision triangles (`cargo xtask physics check`) by pieces: it still counts the whole level.
- A lock that says who edits a part. The files are text, and the project's version control says it.
