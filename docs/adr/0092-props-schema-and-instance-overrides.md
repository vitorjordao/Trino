# ADR 0092: a schema for `props`, and what an instance can override

Status: accepted (December 2026). Issue #175. Scenes v11, prefabs v9; TSCN unchanged.

## Context

Scene props (ADR 0053) are typed data with no description: the first entity of a kind defined each
key's type, nobody knew a field's range or unit, and the editor had nothing to show. A prefab instance
could change a material, a tint, `visible` and the value of a prop; one that had to move a part, or
drop its collider, was unpacked and stopped following its prefab.

## Decisions

### 1. One optional file, `assets/props.schema.ron`

```ron
(
    version: 1,
    kinds: [
        (kind: "patrol", help: "Walks to and fro.", fields: [
            (key: "speed", default: F32(1.1), min: 0.0, max: 6.0, unit: "m/s"),
            (key: "sight", default: F32(4.0), min: 0.5, max: 8.0, unit: "m", gizmo: Sphere),
            (key: "path", default: Vec3s([]), gizmo: Path, help: "Where it walks"),
        ]),
    ],
)
```

- **A field's type is its default's.** The value notation is the one scenes use, so there is no second
  list of type names to keep equal to the first.
- `min` and `max` bound a number, each part of a vector and each element of a list. An `f32` is compared
  with the limits as `f32`s: 0.1 typed in a scene is the schema's 0.1. An `i32`'s limits are whole.
- `kinds` is a list and not a map: a kind declared twice is an error, where a map would keep one.
- Without the file nothing changes: the first entity of a kind defines its types (ADR 0053 §4), and the
  Inspector shows the values as the file has them, with nothing to edit them (ADR 0097 §6; at first it had
  no Props section).

### 2. What is an error

An unknown kind, an unknown key, another type and a number out of range are `Resolved::props_errors`,
so `scene check`, the bake and `scene export` refuse the same things (ADR 0053's one rule), a schema that
doesn't parse included. Each
message has the entity's name path. `scene check` also reads what a bake never meets: hidden entities,
and every prefab, used or not.

**A key left out is not an error**, and the default is never filled in by the bake: the game reads
`None`, as it did. A default that reached the blob would make editing the schema change scenes nobody
opened, and a ROM pay for fields nobody wrote. `default` is what the editor writes for a new field.

### 3. The Inspector shows, and changes only what is touched

A value the schema refuses is shown as the file has it, with the reason under it. No widget clamps a
value by drawing it (`theme::slider`, `theme::drag`), or by taking the focus and losing it: egui's number
box stores the text it showed once more when it is left, held to the range and rounded, so these widgets
drop that text (each edit was stored as it was typed). Every number of the editor uses them. A key or a
kind the schema lacks is text with a Remove button. The rule comes from the lamps' cone (ADR 0088), whose
first Inspector sorted its two angles by showing them.

### 4. Gizmos are lengths in the world

`Sphere` (an `F32`), `Box` (a `Vec3`, full size), `Point` (a `Vec3`) and `Path` (`Vec3s`) are drawn in
the Scene view for the selected entities. They move and turn with the entity and **ignore its scale**:
a game that reads `sight: 4.0` compares metres, whatever size its model is drawn at.

### 5. Saving changes the lines that changed

The editor wrote a file whole: comments and layout went with the first save. `Scene::to_ron_over` (and
`Prefab::to_ron_over`, for every way the editor writes a prefab) writes in the text on disk only what
differs:

- **A value** is replaced where it stands. **A field the file left out** is inserted after the one it
  follows in the canonical order (so a changed `environment` the file did not have is one block more, with
  all its fields), and one that is no longer written goes.
- **An item of a list goes with its text**: the comments right above it, inside it and on the rest of its
  line. Entities are matched by `name`, props by `key`, overrides by `target`, and other items by what
  they hold, else by place. An item with another name at the same place is a rename only when nothing
  else in it changed; otherwise it is a new one. A comment lost can be written again, and one over the
  wrong entity misleads.
- A comment with an empty line under it is a heading: it stays when the item below it goes.
- **A file of an older version** (scenes from v2, prefabs from v1) changes its number in place: since
  then versions only added fields. Text that is new ends its lines as the file does.
- The result is parsed and compared with the document. If it is not the same content, or the file is a
  v1 scene or doesn't parse, the whole canonical text is written.
- **What could not be kept is said**: a save compares the comments before and after
  (`lost_comments`), lists the missing ones in the Console and shows a toast. That is also what happens
  to the comments of an entity deleted, moved to another parent, or renamed and edited in one save.

### 6. What an instance overrides

```ron
overrides: [
    (target: "barrel",
     transform: (pos: (0.0, 1.4, 0.0)),        // pos, rot and scale each on its own
     props: [(key: "sight", value: F32(7.0))], // by key, since ADR 0053
     shadow: Some((cast: None)),               // whole
     collider: Some(Remove)),                  // or Some(Replace((shape: Sphere(radius: 0.7))))
]
```

- What `transform` leaves out follows the prefab, so moving a part in an instance does not freeze its
  turn.
- **A target that names several parts** (siblings of one name) changes the first. `scene check` warns and
  still passes: the file is valid, and does something.
- `shadow` and a replaced collider are whole components: their fields depend on each other.
- **A stale override is reported** by `scene check` and in the Inspector, where it can be removed: a part
  that is gone, a key it lost, a collider to remove that is not there.
- **Scenes are v11 and prefabs v9** although every new field is optional. An older engine ignores a
  field it doesn't know, and would draw the part where the prefab has it: the version makes it refuse.
- An override is applied while the scene is resolved. The baked formats do not know prefabs, and none
  of them changed.

## Measured

The N64's self-test ROM, which has no `props`, is byte for byte the same file before and after this
change, and so is its ELF. On the 4 MB console the self-test passes; heap 2,114,608 bytes, 45,056 free
at the tightest point (32,768 are needed).

## Not done

- Overriding a part's model, sound or light; adding or removing a part. Unpack the instance.
- `unity import` still unpacks an instance that moves a part or changes a collider (ADR 0056).
- A schema per scene or per prefab, enumerated texts, a field that depends on another.
- Dragging a gizmo in the Scene view: they are drawn, the Inspector edits. (Done since: [ADR 0102](0102-shape-tool.md).)
- A new field written into every scene when a kind gains one.
