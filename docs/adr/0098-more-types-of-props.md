# ADR 0098: enumerations, flags, structures, block references and curves in props

Status: accepted (December 2026). Issue #326. Scenes v14, prefabs v12, TSCN v18. Extends ADR 0053,
ADR 0092 and ADR 0097.

## Context

A field of props was a scalar or a list of one. Authored behaviour also has choices from a fixed set, sets
of flags, a record used in several places, a list of steps, a reference to one piece of data of another
object, and a curve. Written as scalars they become parallel lists that go out of step, magic numbers and
invented key names; the editor cannot offer the values, and `scene check` cannot tell a wrong one.

## Decisions

### 1. In the scene: names

```ron
(key: "mode", value: Enum("walk")),
(key: "hurt_by", value: Flags(["fire", "wind"])),
(key: "eye", value: Struct([(key: "range", value: F32(2.5)), (key: "sees", value: Enum("all"))])),
(key: "stops", value: Structs([
    [(key: "at", value: Vec3((1.0, 0.0, 0.0))), (key: "wait", value: F32(0.5))],
    [(key: "at", value: Vec3((4.0, 0.0, 0.0)))],
])),
(key: "opens", value: Block((entity: "gate", nth: 1))),
(key: "fade", value: Curve((post: Loop, keys: [(time: 0.0, value: 1.0), (time: 2.0, value: 0.0)]))),
```

- An enumeration and a flag are **their names** in the file, never a number: a diff can be read, and
  reordering the schema does not change what a scene says. `Enums` and `Blocks` are lists of them.
- A structure is a list of fields, as a block has, so its values are the same types, one inside another up to
  four deep (`PROPS_MAX_DEPTH`). The limit is the validator's too: a game that walks a validated section
  needs no guard of its own.
- A block is named by its entity and which of its kind it is, from 0, as an override names one (ADR 0097).
  **The kind is the schema's**: a field that opens doors points at doors, and the editor offers only those.
  Like an override's, the name is a place: moving or removing a block of that kind on `gate` moves what `nth`
  is. `scene check` says when there is none there any more, and cannot say when it is another one.
- A curve is a `.curve.ron` (ADR 0052) without its `version`: the same keys, tangents and wrap modes.
- An element of a list has a place and no name: a structure, a key of a curve, a block reference, and the
  points and numbers that lists already had. A save that cannot tell which one changed (two changed
  places and both changed) writes them as new ones and says which comments went, as for blocks (ADR 0097 §5).
  The case ADR 0097 leaves open is the same here: one removed and another put in its place in one save
  read as that one, edited.

### 2. The schema says what a value can be

`options` (of an enumeration or flags, 32 flags at most), `fields` (of a structure, each a field like any
other, with its range, unit and help) and `block` (the kind a reference points at). A type that needs one and
has none, or has one it does not use, is a problem of the schema.

**With no schema there is nothing to bake a name as**, so an enumeration, flags or a block reference in a
project without `assets/props.schema.ron` is an error. Structures and curves need none; a key inside a
structure then has one type in the whole project, as one outside has.

`scene check` names the place to the end: ``yard/guard: props `stops[1].wait` is bool, but the schema
has it as f32``. It says the same of an entity that is hidden, of a prefab no scene uses and of what an
instance changes (`trino_scene::props::entity_problems`), but for where a reference goes, which only what
is drawn can tell. A schema whose new structure would have something wrong is refused itself, also when the
list that holds it starts empty.

### 3. The baked section: tags 9 to 13

| type | record |
|---|---|
| `Enum` | the option's index |
| `Flags` | a bit for each option |
| `Struct` | (first field, how many): records of the same table |
| `Block` | the index of the block's entry in the section, `NO_NODE` when unset |
| `Curve` | (first word, keys) and the two wrap modes; a key is four `f32` |

- **A structure's fields are records of the same table**, after those of what holds it. One reader serves a
  block and a structure (`PropFields`, which `Props` derefs to), and a scene that uses none has the table it
  had.
- The records of a block come level by level, and the last one of each structure is marked. So the validator
  knows where each ends with neither a stack nor an allocation, reads each record once, and refuses two
  structures that share fields, one that holds itself and one too deep.
- A block reference is an entry's index and not (node, kind, which): one word, and the read is a bounds check.
- The option's **index** is what a game reads: a `match` on a small integer, no string in the ROM. The price
  is that the order of `options` is part of the format (section 4).
- Curves keep their keys with the tangents worked out, so `PropCurve::evaluate` is the core's `Curve` over
  the words of the blob, to the bit.

One of these types makes the scene **TSCN v18** (`TSCN_TYPES_VERSION`), v16's layout. A scene that uses none
bakes to the bytes and the version it had.

### 4. A schema written by a tool

A project whose behaviours are already described in code can generate `assets/props.schema.ron` and not keep
two lists. What a generator can rely on is in `trino_scene::schema`'s documentation:

- `version` stays 1 while a file written today reads the same: a release only adds fields that may be left out;
- the order of `kinds` and `fields` is only what the editor shows, and the order of `options` is what is
  baked: **new ones go at the end**, or the scenes are baked again;
- an unknown field is an error, so a file for a newer engine is refused and not misread;
- `PropsSchema` can be built in Rust, checked with `problems` and written with `to_ron`, whose output reads
  back the same.

The Inspector searches a list of sixteen or more kinds (ADR 0097), so a generated file may have hundreds.

### 5. A project's own bake

`trino_scene::authored` has the types as the file does, hidden entities too: names for enumerations and
flags, the fields of structures, the keys of curves. `Authored::target_block` finds the entity and the block a
reference points at by the bake's rules.

### 6. The Inspector

An enumeration is a list of its options, flags a check box each (one the file has and the schema lacks
stays until somebody removes it), a structure its fields one step in. A list
of structures adds one with the schema's defaults, moves one up or down, removes one and clears; each is one
step of undo. A block reference offers the blocks of its kind, `gate #2` being the second. A curve is its
shape and a table of its keys: the graph of the timeline panel edits a clip's tracks and is not reused here.

## Code size

Measured as ADR 0053 did, on a program that does what castle64's self-test and the showcase do with a scene,
and nothing else: `opt-level = "s"`, fat LTO, `panic = "abort"`. This time the N64's own target
(`mips-nintendo64-none`, `core` built with it) as well as the host (x86-64). Bytes of `.text`:

| the program | before ADR 0097 | with ADR 0097 | with this ADR |
|---|---|---|---|
| parses a `BakedScene` and a `TscnView`: N64 | 4 744 | 4 744 | 4 736 |
| host | 3 438 | 3 438 | 3 438 |
| and reads as the showcase (`iter`, `kind`, `get_ref`, `get_f32`, `get_bool`): N64 | 8 184 | 8 224 | 8 220 |
| host | 5 535 | 5 561 | 5 578 |
| and validates (a test or a tool; no ROM does): N64 | 11 924 | 11 972 | 13 844 |
| host | 8 404 | 8 421 | 9 642 |

**A game that uses none of this pays 36 bytes on the N64.** What each read adds to the showcase's, there:

| read | N64 | host |
|---|---|---|
| `get_enum` and `get_flags` | 176 | 119 |
| `get_block` | 184 | 359 |
| `blocks(node)` (ADR 0097) | 720 | 818 |
| `get_struct` and a list of structures | 1 436 | 1 279 |
| `get_curve` and `evaluate` | 2 344 | 2 070 |
| the four of this ADR together | 4 328 | 3 694 |

Most of the curve is `trino_core::Curve`'s evaluation. No console ran it, and no whole ROM was linked for this
table: the N64 job of CI links one and checks its heap. The 3DS was not measured.

## Not done

- **A list of curves, and a list of lists.** A structure with a curve in it, in a list, says the same.
- **A structure changed in part by an instance.** An override gives the whole value of a field, as it does for
  a list.
- **Generated constants for the options.** The generated scene code could carry `const WALK: u32 = 1` per
  option; a project that generates its schema already has the enumeration in its code.
