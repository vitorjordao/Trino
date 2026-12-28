# ADR 0097: several blocks of props on an entity

Status: accepted (December 2026). Issue #325. Scenes v13, prefabs v11, TSCN v17. Extends ADR 0053 and
ADR 0092.

## Context

An entity had one `props`: a kind and its fields. Content whose objects carry several independent
pieces of data (a mover, a trigger, a sound cue) had to be split over child entities, which loses the
order the game runs them in, adds a node per piece, and makes every reference to the object ambiguous.

## Decisions

### 1. One block is `props`, several are `blocks`

```ron
(name: "post", blocks: [
    (kind: "mover", fields: [(key: "speed", value: F32(1.5))]),
    (kind: "trigger", enabled: false),
    (kind: "trigger", fields: [(key: "opens", value: Entity("gate"))]),
]),
```

- The order is the file's, and a kind may come more than once. A block is addressed by **its kind and
  which of that kind it is**, from 0: tools say `trigger #2` for the second.
- `props` stays what it was, so a scene with a block per entity keeps its text. Turning `props` itself
  into a list would rewrite every file. `Entity::blocks` reads both; `Entity::set_blocks` writes one as
  `props` and several as `blocks`. A file that has both has `props` first, and a save leaves it so.
- `enabled` is left out when true. **The engine does nothing with it**: a disabled block is checked,
  resolved and baked like the others, and the game reads that it is off. Leaving it out of the bake would
  take from the game the block it wants to switch on later, and shift `nth`.

### 2. The baked section: an entry per block

The props section keeps its layout. A node with several blocks has several entries, one after another;
the top bit of the length of an entry's kind (a length is at most 255) says it is disabled. So:

- `PropsSection::props(node)` is the first block, as it was for the only one; `blocks(node)` is all of
  them and `block(node, kind, nth)` one. No allocation, a binary search for the first.
- An index of the blocks per node would have been another table to validate for nothing: the entries of a
  node are next to each other.
- Validation stays linear, with the same bound: the keys of a block are what may not repeat.

An older reader would find the entries out of order, so a scene that uses this is **TSCN v17**
(`TSCN_BLOCKS_VERSION`), v16's layout. One with at most a block per node, all enabled, bakes to the
bytes and the version it had.

### 3. An instance changes a block

```ron
overrides: [(target: "bell", blocks: [
    (kind: "trigger", nth: 1, fields: [(key: "n", value: I32(30))]),
    (kind: "sound", enabled: false),
])],
```

`nth` is left out when 0. A block the part does not have, one named twice, and the errors ADR 0053 has for a
key are errors of `scene check`, hidden instances included; "Apply overrides to prefab" says which it left
out. An instance cannot add, remove or reorder blocks: an address by kind and occurrence would then mean
one thing in the prefab and another in the instance.

**An address is a place, not an identity.** What somebody does to the prefab's blocks moves it:

- The older `props` of an override is the part's first block, whatever its kind: what it always was, and
  what keeps every file's meaning. In a part that got a second block, reordering them gives those values to
  another one. So nothing writes it for such a part any more (the Inspector, which also names the block when
  somebody changes a `props` that is there, and the Unity importer), and `scene check` warns about the ones
  that files have.
- Swapping two blocks **of one kind** in the prefab swaps what `nth` 0 and 1 are in every instance. Nothing
  can see that from the files. A name per block would be an identity, and one more thing to write and to
  keep unique in every block for the sake of the few that repeat a kind and are overridden; it can be added
  later as an optional field without changing what is here.

### 4. The checks name the block

Every rule of ADR 0053 and ADR 0092 is held to each block. With several, the message says which:
`post [trigger #2]: props ...`.

### 5. A save keeps what is written around a block

- From one block to two the field changes its name, `props: Some(X)` to `blocks: [X, Y]`, and back. The
  text of `X`, its comments and the one beside it go along (`splice::turned`).
- An entity's blocks have no name to tell them apart by, only a kind that may repeat. When what a save sees
  can be read in two ways (the first of three went and the second changed; two changed places and both
  changed), the block is written as a new one and the Console says which comments went. A comment is not
  put beside another block, but for one case the text can not tell: a block removed and another of its kind
  added in one save read as that block, edited, and its comments stay.
- An override's `props` that becomes an entry of `blocks` is written as new text.

### 6. Without a schema

The Inspector shows the blocks of a project that has no `assets/props.schema.ron`: their kind and values as
the file has them, and what needs no schema (on or off, the order, removing one). Adding one and editing
values need the schema, which says what there is to add.

### 7. A project's own bake

`trino_scene::authored` (ADR 0096) gives every entity, hidden ones too, with all its blocks.
`Authored::target` says which entity a reference names, by the same rules as the bake, hidden entities
included, and `Authored::problems` has the overrides of blocks and keys a part does not have, which
`resolve` can only say of what is drawn. `scene check` reads it for what is hidden.

## Consequences

- `NodeProps` and `PropsComponent` have `enabled`; code that builds them by field says it.
- A v17 blob has the lights pointer (v16's layout) whether or not it has a light: a pointer with no length
  is no section, and `validate_lights` takes it when no node names a light.
- `DrawItem::props` is the first block and `DrawItem::blocks` all of them.
- The Unity importer keeps every class that becomes props, in the object's order, and a component that is
  switched off is a disabled block; it used to keep the first class and say so.
- Undo needs nothing new: the document compares the entity.
- In the Inspector, a list of sixteen or more kinds, entities or assets has a search box and lays out only
  the rows in view: a schema of over a hundred kinds and a scene of ten thousand entities stay usable.
- `trino_scene::props::KindTypes` is the check that a key of a kind has one type in the whole project, an
  entity at a time: `scene check` and a project's own tool call the same one.
