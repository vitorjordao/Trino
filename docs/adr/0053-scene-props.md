# ADR 0053: Scene props — typed game data on entities, baked to a TSCN section and to Rust tables

Status: accepted (December 2026). Issue #174. Format changes: scene RON v9, prefab RON v7, TSCN v11
(written only for a scene that has props). Documentation in `docs/ASSETS.md` (the format),
`docs/ENTITIES.md` (Authored data), the `scene-authoring` and `gameplay-state` skills and
`docs/unity/MIGRATING.md` (the Inspector's data).

## Context

ADR 0049 left "authorable game components" as option C and rejected it for lack of demand:
"editor-authored game data goes through tags, `user` and the game's own tables". The demand
came with the Unity migration: a Unity scene is full of values authored per object on a
script (`speed`, `target`, `lockedBy`, a list of waypoints). A tag says *what* an object is,
not *how it is set*. Putting such values in the game's code means every level change is a
recompile, and a reference to another object (a door's lever, a patrol's end) had no home at
all: the only link between two entities was the name string the game looked up at run time.

ADR 0049's argument was against a *dynamic ECS*: run-time component registration, queries
and a scheduler. This ADR does not revisit that. It adds **data only**.

## Decisions

### 1. An optional `props` component: a `kind` and typed fields

```ron
props: Some((
    kind: "warp",
    fields: [
        (key: "to", value: Entity("gameplay/warp-exit")),
        (key: "lift", value: F32(0.25)),
        (key: "keep_speed", value: Bool(false)),
    ],
)),
```

`kind` names what reads the fields; the engine gives it no meaning. A field is a `key` and
one of `I32`, `F32`, `Bool`, `Text`, `Vec2`, `Vec3`, `Color`, `Asset` (a path, hashed as every
asset handle), `Entity` (a reference, see 3), or the list of any of them (`I32s`, `F32s`, ...,
`Entities`). Keys and kinds are at most 255 bytes. Floats must be finite. An asset path is
not empty. Props sit on scene entities and on prefab parts, and a prefab instance's override
can set a value (4).

The authoring types live in `trino-scene` (`PropsComponent`, `PropField`, `PropValue`). The
no_std reader lives in `trino-core` (`PropsSection`, `Props`, `PropList`, `PropKind`).

### 2. A separate section, not a `SceneNode` field

`SceneNode` (384 bytes on a 64-bit host) and `Entity` (344, ADR 0049) do not change:
`scene_node_and_entity_have_the_sizes_the_adrs_list` pins both. A node with no props costs nothing, and
the base N64 pays no RAM for a scene that has none.

The props live in a **props section** inside the TSCN's data table, indexed by node index:

| part | content |
|---|---|
| header (16 bytes) | four `u32`: entries, fields, words, pool bytes |
| entries (20 bytes each) | node, kind offset, kind length, first field, field count; node strictly ascending |
| fields (20 bytes each) | key offset `u32`, key length `u16`, tag `u8`, pad, three `u32` payload words `a`, `b`, `c` |
| words | `u32` elements of the lists (a list field's `a` is the first word, `b` the count) |
| pool | UTF-8 text: kinds, keys, strings, deduplicated |

Tags 0 to 8 are the scalar kinds in the order above; `0x80 | kind` is a list of that kind. An
unset reference is `u32::MAX` (`NO_NODE`). An `f32` is its bits, a `Color` is its four bytes (r, g, b, a) in the first word.

### 3. References are resolved at the bake, by name path

A reference is the **name path** of the entity it points at, written as the game sees the
scene after `resolve` flattened it (the same names `BakedScene::find` takes):

- **Absolute**, from the scene root, exact match: `gameplay/warp-exit`. Inside a prefab
  instance the path continues with the prefab *root's* name: `lamp-1/lamp/bulb`.
- **Relative to the enclosing prefab instance's root**: `./post`, or `.` for the root
  itself. Valid only inside a prefab, where the part cannot know the instance's name. A
  reference like this baked in a prefab means "my own instance's part", per instance.
- `""` is an unset reference (read back as `None`).

The bake replaces each reference by the **node index** of its target. A reference that
resolves to nothing, to two entities (an ambiguous name), to an entity the scene does not
export (a sprite-only one, or a hidden one), or a relative one outside a prefab, is an error.
A reference to an entity a *platform* leaves out (a variant that disables it) is broken on
that platform only: `scene check` prints it as `[n64] ...`, and each platform's bake numbers
the nodes its own way.

**One rule for a bad reference, at every stage.** It is an error (`Resolved::props_errors`,
also in `warnings`), and what is baked in its place is **unset** (`u32::MAX`), element by
element: the field and its type stay, and a list keeps its length and its good elements. The
rule holds whether the stage that finds it is the visit (a relative path outside a prefab) or
the link (nothing, several, a sprite-only entity), so one bad element never drops a list or a
field. `scene check`, the bake and `scene export` all refuse a scene that has such an error on
the platform they run for (the same message): the unset value exists only so a tool that shows
the scene anyway (the editor) has a value to show.

**A prefab names its own parts relative to its root.** A path from the scene root written
inside a prefab (`lamp-1/lamp/post` in the prefab `lamp`) names one entity of the scene, so
every instance would point at the first instance's part. It is an error that names the
prefab, the part and the key and suggests the `./` form; there is no case where it is the
intent (a prefab that must point outside itself takes the target from an override on the
instance).

### 4. Typed, and checked at authoring time

`scene check` (and `scene export`, and the editor's problem list) report each of these as an
error that starts with the entity's name:

- a reference that resolves to nothing, to several, or to a non-node;
- a duplicate key in one entity;
- a **wrong type**: the same key of the same `kind` with another type than the first entity
  that has the kind wrote it (the first one defines the type, `fast` and `slow` in the
  tests), and a prefab instance's override that changes a field's type, sets a key the
  prefab does not have, or targets a part without props (the override is refused and the
  prefab's value stays);
- no kind, an empty key, a non-finite number, an empty asset path, more than 256 fields;
- an **`Asset` that names no asset**: every `Asset` and `Assets` value, on scene entities, prefab
  parts and overrides, as each platform resolves them, must be a path the asset manifest
  declares (or a model impostor). A typo, an asset never added to the manifest and a prefab path
  (prefabs have no handle) fail `scene check` with the entity path, the key and the path. They
  also count as assets the scene uses where their entity sits, so the group rule of `assets
  check` (an asset must be in a group the scene loads there) applies to them like to a drawn
  model; the RAM budgets are per group and follow;
- an absolute path inside a prefab (3).

There is no project-level schema yet (a kind declared once, with each key's type). Until
the Inspector (#175) has one to show, the first writer of a kind defines it. "First" is the
file's depth-first order **within one scene**; a kind's key typed differently in two scenes
of a project is therefore an error of its own, found by `scene check` over the project's
scenes (it names both). The schema moves to the kind with #175, which ends the order
dependence. That keeps the format free of a registry the games would each have to link.

### 5. The format: version bump and migration

- **Scene RON v9, prefab RON v7.** The only change is the optional `props` field
  (`Entity.props`, `Override.props`). Every older version loads with it empty
  (`migrate`'s arms are `2..=8` and the prefab's equivalent), and a scene without props is
  written without the field, so a file is the file it was.
- **TSCN v11, written only for a scene that has props.** The writer picks the **lowest
  version that holds the scene** (the ladder, below), so a feature a scene does not use
  costs it nothing and its bytes do not change. `TSCN_BASE_VERSION` is 9, `TSCN_VERSION` 10
  (ADR 0035 §20, turned boxes) and `TSCN_PROPS_VERSION` 11. The v11 environment is v10's
  (which is v9's) plus 8 bytes: the props section's offset and length, as the physics
  section's pointer is (ADR 0035 §13). Readers accept v8 to v11; v12 and above are refused.

  | the scene has | written as | proof |
  |---|---|---|
  | no turned box, no props | v9, byte for byte as before turned boxes existed | `no_props_golden.rs::a_scene_without_props_bakes_as_it_did_before` (bytes written by `main`, SHA-256 in the test's doc), `tscn_ladder.rs::a_scene_with_no_turned_box_and_no_props_is_v9` |
  | turned boxes, no props | v10, exactly what the physics 2.2 writer wrote | `tscn_ladder.rs::a_scene_with_a_turned_box_is_the_v10_blob_the_physics_writer_wrote` (bytes written by that branch's writer) |
  | props, with or without turned boxes | v11: v10's layout plus the props pointer | `tscn_ladder.rs::props_make_it_v11_with_or_without_turned_boxes_and_the_physics_is_v10s` |

  **The physics section of a v11 file with no turned box** is the v9 one, byte for byte: the
  header's turn count (the old reserved `u16`) is 0 and no turn table follows. It is the
  same bytes a v9 or v10 scene without turned boxes has (the test compares them): v11 is v10's
  layout and says nothing about turns. A v11 file with turned boxes has v10's section.

  **This changes what ADR 0035 §20 first said**: that a scene without a turned box
  bakes "the same bytes as v9 but for the version word", i.e. as v10. With the ladder the
  version word is v9's as well, so the bytes are v9's entirely. A v9 reader reads such a file
  as it always did, and a v10 reader reads it too (a v9 blob is a v10 one with no turned
  boxes, `a_v9_blob_parses_as_a_v10_one_without_turned_boxes`).

  Why not bump every scene to the newest version? The issue asks a scene without props to
  bake unchanged, and a version that rewrites every shipped scene's bytes for a feature the
  scene does not use would also move every golden and hash of the games that ship baked
  scenes. The cost is that the format has three writer versions in the wild; the reader has
  one `tscn_layout` that maps the version to the environment's size and finds the sections,
  so it is one `match`.
- `BakedScene::parse` and `TscnView::parse` do not look at the props section at all. Its
  validation is `BakedScene::validate_props` (the pointer inside the blob, then the section
  itself; `SceneError::BadProps`): see 7, for why.

### 6. The Rust export writes the same bytes

`scene export` appends, for a scene with props, `pub static PROPS_BYTES: [u8; N]` and
`pub static PROPS: PropsSection<'static> = PropsSection::new(&PROPS_BYTES).for_nodes(NODES.len())`,
with a comment per node (`// node 127 "gameplay/warp-pad" kind "warp": to: -> node 128, ...`).
**Every module has `PROPS`**: a scene with none (or one whose propped entities a platform's
variant leaves out) ends with `PROPS = PropsSection::EMPTY` and no byte table, so `pub use
scene_n64::PROPS` compiles whichever platform and scene a game exports, and the TSCN of a scene
without props is still v9, byte for byte (only the exported text gains those lines).
`for_nodes` bounds the table to the exported nodes as `BakedScene::props_section` is bounded to
the blob's: what `PROPS.props(i).node()` and `get_ref` return always indexes `NODES`. The export
is a byte table, not code per field, so no second decoder is linked into the N64 and the code
size does not grow with the number of fields. `PropsSection::new` is a `const fn` that
trusts the bytes (they came from the exporter); the reads stay bounds-checked.
`the_section_the_tscn_carries_is_the_one_codegen_writes` proves both forms carry the same bytes.

### 7. The reader: allocation-free and safe on any bytes

`BakedScene::props(node)` returns `Option<Props>` (a view over the section), whose getters
are `get_i32`, `get_f32`, `get_bool`, `get_str`, `get_vec2`, `get_vec3`, `get_color`,
`get_asset`, `get_ref` and `get_list` (a `PropList` with `i32(i)`, `f32(i)`, ..., `entity(i)`).
A getter is strict: the wrong type, or a missing key, is `None` (a game decides its own
default). The first of two equal keys wins. The node lookup is a binary search.

Every count and offset from the file is checked before it is indexed, in two layers:

- **Every read** is bounds-checked, with checked arithmetic. A damaged section answers `None`
  and cannot panic: counts are clamped to what the bytes hold (a lying header cannot make a
  loop longer than the data). `BakedScene::props_section` builds the reader for the scene's
  node count, so an entry whose node is past the nodes is skipped (`entry`, `iter` and `props`
  never return it) and an entity reference past the nodes reads as unset: what `Props::node` and
  `get_ref` return can always index the scene's nodes, validated or not. A key or kind over 255
  bytes is damage too (skipped), so a lookup costs at most 255 bytes per field. A pointer outside
  the blob gives an empty reader.
- **`PropsSection::parse` / `parse_for(bytes, node_count)`**, and `BakedScene::validate_props`
  over a blob, validate in one pass: the exact length, UTF-8, booleans 0 or 1, entries ascending,
  node and reference indices below the node count. Tools, the PC host, the tests and the fuzz
  target call it.

  **Validation is linear, because it refuses what the writer never writes.** A crafted blob can
  make fields and lists overlap, so a validator that follows them takes time quadratic in the
  length (a few MiB: minutes). The writer (`trino_scene::props::write_section`) appends whole
  strings to the pool and a list's words when it writes its field, so the validator requires
  exactly that: the pool is UTF-8 as a whole (checked once; a string is two bounds and two char
  boundaries), lists follow one another in field order and fill the word area (none overlaps),
  unused payload words are zero, a node has at most 256 fields with distinct, non-empty keys
  of at most 255 bytes (a binary search over its sorted keys), the kind is non-empty, and a float
  is finite. Work is at most the length plus 2 559 steps per field; `PropsSection::validation_steps`
  counts it and `crates/core/tests/props_validation_work.rs` holds crafted blobs to that bound
  (steps, not a clock). The tests also prove the two ends meet: whatever the writer writes
  validates, and the writer refuses what the validator does.

`parse` does **not** look at the section, on purpose. Code is heap on the N64, whose 4 MB
tier has under 7 KB of headroom (issue #210), and `apps/n64` links castle64's self-test (which
calls `BakedScene::parse` and `TscnView::parse`) **and** the showcase (which reads the props).
Measured on a host release build (x86-64, `opt-level = "s"`, fat LTO, `panic = "abort"`, a
program that does what castle64's self-test does with a scene), against the physics 2.2 base:

| `.text` over the base | `parse` validated the section | `parse` ignores it (this ADR) |
|---|---|---|
| castle64's self-test only (parse a `BakedScene` and a `TscnView`) | +2 496 bytes | +52 bytes |
| plus the showcase's reads (`iter`, `kind`, `get_ref`, `get_f32`, `get_bool`) | +4 711 bytes | +2 972 bytes |

So the validator stays out of a ROM that never calls it, and a console pays for the reads it
uses. The reader's functions carry `optimize(size)` on the consoles (as `voices.rs` does). The
MIPS and ARM numbers were not measured (no linked ROM here): the host figures are a proxy.
The bake writes the section (and its tests read it back), and `validate_props` is there for
blobs from anywhere else.

Tests: a truncated section is refused at every length, an out-of-range node or reference index, damaged counts and offsets, a huge
list count that must not overflow or allocate. The TSCN fuzz target walks every entry, field
and list element (`crates/fuzz/src/core_targets.rs`), with a v11 seed (`fuzz/seeds/tscn/props_v11`, a turned box and props).
A `props` fuzz target feeds raw bytes to `PropsSection` (three writer seeds: empty, one of every
type, lists) and holds the promise `parse` makes: when it accepts the bytes, every entry, field
and list element reads back, and no index is past the node count.

### 8. The showcase

The showcase scene gains an invisible **warp pad** (`gameplay/warp-pad`, a trigger with no
model: no golden or perf baseline moves) and its exit marker. The pad's props are `to` (a
reference to the exit), `lift` (`f32`) and `keep_speed` (`bool`). `ShowcaseGame` reads them
once at reset by node index, and the hero stepping on the pad is put at the exit.
`the_warp_pad_reads_its_authored_props` covers the three fields; `check_baked` compares the
baked section with the code's. The `EntityStore`'s capacity went 128 to 130 for the two markers.

**What the showcase's props add to the base N64** (issue #210), counted from the code, not
measured on a ROM. Sizes are the host's (`size_of`), which the console's smaller pointers can
only shrink; the 312-byte `Entity` slot is AGENTS.md's N64 number. The RDRAM headroom of the
base tier was under 7 KB on `main`, and the physics branch this one is stacked on moves it too.

| what | where | bytes |
|---|---|---|
| 2 more `EntityStore` slots (`CAPACITY` 128 to 130): 2 x 312, plus 2 x 2 of generations | heap (`ShowcaseGame` is boxed) | 628 |
| `warp: Option<Warp>` in `ShowcaseGame` | heap | 24 |
| 2 more `SceneNode`s in `NODES_N64` (at most 384 each) | static, in RDRAM | up to 768 |
| `PROPS_BYTES` and `PROPS` | static | 116 + 16 to 24 |
| the baked showcase blob: 2 nodes x 312 (`TSCN_NODE_BYTES`), the props pointer (8), the section (116) and the two new names (about 35) | ROM; heap too if the platform's `blob()` copies it | about 800 |
| the reader's and the warp's code, host proxy | `.text` in RDRAM | 2 972 |
| two more solids' worth of stack in `controller_physics` (2 x (44 + 28)) | stack, per call | 144 |

That is **about 0.65 KB of heap for certain and 5.3 KB of RDRAM in all** if the blob is
copied, against under 7 KB of headroom. Not margin to spend. The decision is left to the N64
CI job when this branch is pushed: if it fails on memory, the warp pad's N64 part goes behind
the project's convention for steps left out on the N64 (`#[cfg(target_os = "none")]` where the
castle64 self-test steps are, a pinned hash, and the `TRINO_STEP:... left out on the N64` log
line), as `TRIG_HASH` did in PR #208; the props reader, the table and the `PROPS` constant
stay (they are what the type-check and the host tests need).

## Consequences

- A game keeps its authored data in the scene, and the editor and the Unity importer (#173)
  have a target for a script's Inspector fields.
- `DrawItem::exported()` is also true for an entity with props, so a marker with no model and
  no collider can carry data.
- `Asset` fields are checked: `scene check` refuses a path the manifest does not declare, and
  `assets check` counts them as used where their entity sits (4). What stays outside: a game
  that loads an asset by a hash it computes itself is not seen. `cargo xtask assets check` and
  the editor's scene settings run the same `groups::scene_problems`, so they report it too.
- Option C of ADR 0049 stays closed as to **behaviour**: no components with logic, no
  scheduler, no run-time registration. This is data a game reads; the game's own systems
  stay functions it calls from `update`.
- `Override` and `Entity` literals in code need `props` (`Entity::new` and `..Default::default()`
  already do).
- ADR 0049 is updated to say this.

## Not done

- **Measuring the N64 ROM's heap with the props** (above): the table counts bytes from the code;
  no ROM was linked or run.
- **The Inspector and gizmos (#175)** and **the Unity importer (#173)**: this is the data
  model and the format only. Neither is started.
- **A project-level schema** (a kind declared once, with keys, types and defaults).
  Today the first entity of a kind defines its types (4).
- **Props on entities a platform's variant swaps**: a variant keeps the entity's props. A
  per-platform value would be a variant field (not asked for).
- **Nested structures and enums**: a field is a scalar or a list of one. A struct is
  several fields, or an entity with its own props (a reference).
- **Emulators.** The N64 and 3DS builds were type-checked, not run: the showcase's props
  were exercised on the host (the baked scene and the exported code), not in ares or Azahar.
