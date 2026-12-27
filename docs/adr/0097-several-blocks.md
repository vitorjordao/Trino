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

`nth` is left out when 0. The older `props` of an override is the part's first block, whatever its kind:
what it always was. A block the part does not have, one named twice, and the errors ADR 0053 has for a
key are errors of `scene check`. An instance cannot add, remove or reorder blocks: an address by kind and
occurrence would then mean one thing in the prefab and another in the instance.

### 4. The checks name the block

Every rule of ADR 0053 and ADR 0092 is held to each block. With several, the message says which:
`post [trigger #2]: props ...`.

### 5. A project's own bake

`trino_scene::authored` (ADR 0096) gives every entity, hidden ones too, with all its blocks.
`Authored::target` says which entity a reference names, by the same rules as the bake, hidden entities
included, and `Authored::problems` has the overrides of blocks and keys a part does not have, which
`resolve` can only say of what is drawn.

## Consequences

- `NodeProps` and `PropsComponent` have `enabled`; code that builds them by field says it.
- `DrawItem::props` is the first block and `DrawItem::blocks` all of them.
- The Unity importer keeps every class that becomes props, in the object's order, and a component that is
  switched off is a disabled block; it used to keep the first class and say so.
- Undo needs nothing new: the document compares the entity.
- In the Inspector, a list of sixteen or more kinds, entities or assets has a search box and lays out only
  the rows in view: a schema of over a hundred kinds and a scene of ten thousand entities stay usable.
- `trino_scene::props::KindTypes` is the check that a key of a kind has one type in the whole project, an
  entity at a time: `scene check` and a project's own tool call the same one.
