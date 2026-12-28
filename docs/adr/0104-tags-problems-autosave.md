# ADR 0104: a tag list, problems that lead to their entity, unsaved edits kept

Status: accepted (December 2026). Issue #335. No scene, prefab or baked format changes.

## Context

A tag was free text on each entity, so a typo was a new tag that no code looked for. What was wrong
with a scene was a count in the status bar with the messages in its tooltip, and the rest of what
`scene check` finds only showed in a terminal. An editor that died took the edits with it.

## Decisions

### 1. `assets/tags.ron`, optional

```ron
(version: 1, tags: [(name: "player", help: "Who the camera follows"), (name: "hazard")])
```

- **The file is the switch.** Without it a tag is any text, as before, in the editor and in `scene
  check`. With it another name is an error of `scene check`, for scenes and prefabs, hidden entities
  included, with the closest name when it is a letter or two away.
- A file of its own and not a key of `trino.toml`: it sits beside `props.schema.ron`, the editor
  reloads it live like the other project files, and a project's own tool can write it.
- **The bake does not ask.** A tag is text in a scene's nodes whatever it says, and an unknown one
  draws and collides like any other: the check is where a project refuses it, as with its CI.

### 2. The check is a library

`trino_asset_pipeline::scene_check` is what `cargo xtask scene check` prints and what the editor
lists: the same rules in the same words, never two versions of them.

- A `Problem` has its file, the entity's **index path**, its name path, the message and whether it is an
  error or a warning.
- `Resolved::warned(i)` says whose warning `i` is. Every message starts with a name path, but siblings
  often share a name, so the text alone leads to the first of them. The owner is noted by the tree walk
  (what is warned about while an entity is visited is that entity's; a prefab part's is its
  instance's), not at each of the forty places that warn: a new warning has an owner without asking.
- Messages from outside the walk (assets, animation) are matched by the longest name path they start with:
  a name of the scene whole first, and only then, for a part of an instance, one level up at a time.

### 3. The Problems tab

- The open document's problems are what `resolve` says each frame: they come and go with the edits.
- **Each save runs `scene check` on what was saved**, over the files on disk, on a thread: what the
  command would say. A button checks every scene. A save during a run is checked after it, and what
  was said of the other scenes stays.
- The button reads what the command reads with no file named (`scene_files`: `scenes/` and its
  subfolders), so what passes in one passes in the other.
- The rule that a kind's key has one type across scenes takes two of them to see. `Problem::across` is
  the other one, and what was said of the two stays until a check reads both, whatever is saved between.
- A click selects and frames; in another file, it opens that scene or prefab first. The entity is
  looked for where it was and, when edits moved it, by its name path.

### 4. Unsaved edits on the side

- **`target/editor/autosave/<session>/`**, one folder per running editor: the build tree is already
  where the editor keeps the last open scene, no project commits it and no one has to add a line to
  `.gitignore`. The cost: `cargo clean` after a crash and before the next start loses them.
- **Never the file itself.** An autosave over the scene would be live reloaded by a running game,
  picked up by the watcher and committed half done.
- **Alive or dead is asked of the system, not guessed.** Each editor holds a file lock on its folder,
  and the system lets go of it however the process ends. No process numbers (used again) and no
  heartbeats (a computer that slept). Two editors on one project do not see each other's folder.
- **As an edit ends**, when the window loses the keyboard, and every 20 seconds while the hand is still
  on it. A timer alone would not do: a hidden window draws no frames, and the editor's code runs in
  frames, so an edit would wait in memory for as long as the game covers the editor. The UI copies
  what changed in the scenes ([ADR 0099](0099-large-scenes-in-the-editor.md), 8); the text is made and
  written on a thread, whole or not at all, and of the looks that wait the thread writes only the last. Each is on the disk (`sync_all`) before the index names it: after a power
  cut there is the new copy or the one before it. (No test cuts the power.)
- **A disk that refuses** costs no copy that was there, leaves no half file (its room is what the user's
  own save needs), and does not keep alive the copy of a document that was saved: that one goes first.
- On the next start the editor asks: recover, discard, or ask again at the next start. Recovered edits are
  **unsaved** and one undo step. It says when the file has changed since. **Recovering writes no file**:
  leaving a prefab saves it, so of two prefabs only the last one edited comes back (of those whose file
  is still there), and the other waits for the next start.
- **A copy goes when somebody answered for it.** Closing the editor removes its folder when nothing was
  unsaved or the question about it was answered. When the window ends in another way (the display server
  goes away, macOS' Quit, which does not ask the window) the copy is written once more and stays. A dead
  editor's copy goes only after this editor has its own on disk.
- A folder that disappears under a living editor (`cargo clean`) is made and held again at the next copy.
- A scripted run (tests, screenshots) keeps nothing. `TRINO_EDITOR_AUTOSAVE=<seconds>|off` sets it.

## Not done

- A place in the editor to edit the tag list: it is a short text file, reloaded live.
- The unsaved state of anything but scenes and prefabs: materials, screens and the mix are written
  as they are edited.
