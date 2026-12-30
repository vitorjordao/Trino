# Editing levels

Building a whole level in the editor, from an empty scene to playing it in your game, with no other tool in
between. The example is a yard of about ten thousand entities, each with one to four blocks of game data.
`crates/editor/src/ui_tests_level.rs` makes, edits, saves, checks and plays a level like it by clicking, on every
change to the engine.

You need a project (`cargo xtask new <name> --standalone <dir>` from the engine's folder, or the editor's launcher)
open in the editor: `cargo xtask editor <dir>` from the engine's folder, or `cargo trino editor` from the
project's. Coming from Unity? Read [unity/README.md](unity/README.md) first: it
names what you already know.

## 1. Say what your game's data is

A level holds more than models: a gate has the door it opens, a guard has a route. Your game defines those
**kinds** once, in `assets/props.schema.ron`:

```ron
(version: 1, kinds: [
    (kind: "gate", fields: [
        (key: "opens", default: Entity("")),
        (key: "seconds", default: F32(1.5), min: 0.1, max: 10.0, unit: "s"),
    ]),
    (kind: "guard", fields: [
        (key: "sight", default: F32(6.0), min: 0.5, max: 20.0, unit: "m", gizmo: Sphere),
        (key: "mood", default: Enum("calm"), options: ["calm", "alert"]),
    ]),
])
```

The Inspector makes its fields from this file: a slider where there are limits, a list where there are
options, a picker where the value is an entity. A `gizmo` draws the field in the Scene view, and the Shape
tool drags it there.

| File | What it is for | Without it |
|---|---|---|
| `assets/props.schema.ron` | the kinds of data and their fields | data is kept and shown, but its values cannot be edited and no block can be added |
| `assets/tags.ron` | the tags there are | any tag is accepted |
| `assets/editor.ron` | the project's snapping steps | each session has its own |

The fields' types are in the [scene-authoring skill](../.agents/skills/scene-authoring/SKILL.md).

## 2. Make one piece

1. **File › New Scene** (Ctrl+N), and a name.
2. **GameObject › Create Empty** (Ctrl+Shift+N), or drag a model from Assets into the Scene view.
3. **Inspector › Add component**: a model, a collider, a light, a sound, a particle effect, a camera, and
   the kinds of your schema. An entity can have several blocks of data; each can be switched off, moved up
   or down, and copied to another entity.
4. **Create Empty Child** (Alt+Shift+N) for its parts. What a part does is relative to its parent.

A piece used more than once is a **prefab**: change it in one place and every instance follows, except in what
the instance says for itself. Click an instance once more, or a part in the Hierarchy, to change that part in
this instance only; **Inspector › Overrides** lists what it changes, to give to the prefab or take back one at
a time. **Create variant…** makes a prefab that says only how it differs from another.
**Replace With Prefab…** (GameObject menu) puts instances in the place of what is selected.

## 3. Place it

| Do this | With |
|---|---|
| Move, turn, scale | W, E, R; the selection as one body |
| Along the world's axes or the entity's | X |
| Around the active entity or the middle | Z |
| In steps, or on an absolute grid | the magnet of the Scene view and its menu; Ctrl held is the other way round |
| Corner to corner | the Move tool: hold V |
| Onto a surface, standing as it leans | the Move tool: hold Ctrl + Shift and drag its middle |
| Change a collider, a light's reach, a field with a gizmo | T, the Shape tool |
| Draw a route | T on a field with `gizmo: Path`: Shift + click adds a point, Ctrl + click takes one away |
| Put a material on what you see | drag it from Assets onto the surface |

**GameObject › Arrange** aligns, distributes, drops to the surface below, and repeats: **Array** makes up to 256 copies
in one undo step. Ten thousand entities are three arrays: parts in a cell, cells in a row, rows in a yard.
Copies refer to one another as the originals do: the lever of the second gate opens the second gate.

Put what belongs together under one entity. A level whose entities are in groups is found again in the
Hierarchy, and moves as one.

Rename and regroup freely: the references to what you rename or drag, and to what is under it, follow in the
same undo step, and the log says how many. In the Inspector's name field they follow when you finish typing.
A name or a place that would change what a reference means is refused. A scene that is not open, or a prefab,
is not changed: a message names the files that still have the old path.

## 4. Change many at once

Select several (Ctrl + click, Shift + click for a range in the Hierarchy, a box in the Scene view), or let the
Hierarchy's search find them: it takes words of the name, `tag:hazard`, `kind:guard`, `has:light` and
`field:sight>6`, and Enter selects everything it found.

The Inspector shows what they have in common. A field with different values shows a dash; what you type goes
to all of them, in one undo step. Dragging a position, an angle or a scale moves each entity's own; any other
number becomes the same in all. What is not at its default is marked, and the menu of its label puts it back.

## 5. Split it into files

One file is fine at ten thousand entities. Split a level when **several people** edit it, or when you work
on one part for days:

1. **File › Add File to Level…** adds a part, a scene file in the level's folder. The Hierarchy has a row for
   each file, over its entities.
2. Drag entities onto a file's row, or use their menu, to put them in it. What you create or paste at
   the root goes in the file picked in its row; a child is in its parent's file.
3. Save writes only the files that changed. When another program changed one of them, it says so before it
   writes over anything.

The eye of a file's row hides it: not drawn, picked or found by the search, still saved and played with the rest. The bake
joins the files: the game sees one level. See [ADR 0105](adr/0105-levels-in-several-files.md).

## 6. Check it

**Window › Problems** lists what is wrong in the open level as you edit it: a reference to an entity that is
gone, a value past its limits, an unknown tag. A click goes to the entity. A save also runs the check of the
scene files that you can run in a terminal, and in your CI:

```sh
cargo trino scene check     # `cargo xtask scene check` in the engine's own repository
```

## 7. Save, and play it

**File › Save** (Ctrl+S) writes the text file and leaves alone what you did not change, comments included:
two people's edits in two places merge as text. Edits not saved yet are kept on the side as
each one ends, and every 20 seconds during a long one; after a crash the next start offers them.

The arrow beside **Play** starts one of these, and the button and Ctrl+P then run the same one. The choice stays
with the project:

- **Play here** (Ctrl+Shift+P) runs the scene in the Game view, unsaved edits included. It is the
  engine's sample game, with room for 130 entities: a larger level loses the rest, and it says how many.
- **Play this scene** saves, then runs the scene in the engine's scene player, in its own window, all of it.
- **Play the game here** saves, then starts your own game on this level, at its start, at what the view looks
  at, or at the selected entity, and tells it when you save.
  [PLAY_FROM_EDITOR.md](PLAY_FROM_EDITOR.md) is what the game does to take part.

## How large a level can be

Measured with 10,000 entities (`TRINO_LARGE=10000 cargo test --release -p trino-editor large_scene_table --
--ignored --nocapture`; the numbers, the machine and what is behind them are in
[ADR 0099](adr/0099-large-scenes-in-the-editor.md)):

| | Budget | Measured |
|---|---|---|
| A frame with nothing happening | 4 ms | 2.2 ms |
| A frame of a drag, one entity | 16 ms | 4.0 ms |
| Open | 3 s | 0.08 s |
| Save | 1 s | 0.3 s |

Three cases are over the budget of a drag: one entity that holds the whole level (20 ms a frame), every entity
selected on its own (38 ms), and a number of an entity's data dragged in the Inspector (about 18 ms,
[ADR 0109](adr/0109-several-entities-at-once.md)). Move the groups instead of all, and type the number.

On a console the limit is the console's, not the editor's: the Game view's budget lines say what the frame
costs on the N64, the 3DS and the Web.
