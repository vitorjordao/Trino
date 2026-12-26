# ADR 0087: typed tuning tables

Status: accepted (December 2026). Issue #184. A game's balance is a RON file that declares its own
types; the engine writes it as `no_std` Rust constants, stops the build when the two differ, and the
PC game follows the file while it runs. Nothing changes for a project without `[tuning.*]`.

## Context

A game keeps its speeds, prices and odds as `const`s in code, or as a blob it parses. The first has no
live tuning and no readable review; the second puts a parser on the consoles and finds a renamed field
at run time. A port brings dozens of data assets with hundreds of numbers, and they change every day.

Game crates depend on `trino-core` alone, so a proc macro or a `build.rs` with a RON parser is out. The
repository already writes Rust from text for curves, scenes, screens and graphs, with the generated
file committed.

## Decision

### 1. The types are in the file

```ron
(
    version: 1,
    types: (
        Walker: (speed: F32, jump: F32),
        Pickup: (reach: F32),
    ),
    tables: (
        hero: Walker(speed: 100, jump: 250),
        coin: Pickup(reach: 5),
        flag: Pickup(reach: 7),
    ),
)
```

One file has the names, the types and the values: `check`, `diff` and the export need nothing else, on
any revision. The other two choices were worse. Types inferred from the values (`100` is an integer?)
change when somebody types `100.5`. Types read from a Rust `struct` need a Rust parser and a second
file at the same revision.

- **Fields:** `Bool`, `I32`, `F32`, `Text`, `Vec2`, `Vec3`, `Color`, a type of the file, and
  `List(<any of these>, <count>)`. A whole number is a valid `F32`. Nothing has a default: a field
  left out is an error, so a new field is a decision on every table.
- **Several tables of one type** are several entries under `tables`: one `struct`, one constant each.
- **Lists have a fixed length** (1 to 1024) and become arrays. No allocation, and a list that got
  shorter is an error at its line and not an index out of range in the game.
- **Nesting** works to any depth; a type that contains itself is refused.
- **`version`** is the author's number, a whole number from 1. It is `Tuning::VERSION` in the
  generated code and travels in the blob; `tuning diff` says when values moved and it did not. The
  engine doesn't act on it.

The parser is the crate's own (`trino_scene::tuning`): it reads the RON subset above and gives every
value its line and column, which `ron` loses after parsing. Each accepted file is also plain RON.

### 2. Constants, and a build that stops at the line

```toml
[tuning.platformer]
file = "tuning/platformer.tuning.ron"          # under assets/shared/
rust = "examples/platformer/src/tuning_gen.rs" # from the project's root
live = true                                    # default false
```

`cargo xtask tuning export` writes the `struct`s and `Tuning::BAKED`, a `&'static` to the values; the
game `include!`s the file and commits it. `cargo xtask build`, `run` and `watch` do it first, and fail
there on a bad table with every problem as `file:line:column`. An export only replaces a file an export
wrote (or an empty one): an entry that names the game's own code is an error, and so are two tables with
the same `rust`.

A plain `cargo build` doesn't pass through xtask. The generated file ends in a `const` that reads the
RON with `include_bytes!` and compares each line that says something with the hash it had at the export
(`trino_core::tuning::fresh`). When they differ, rustc stops:

```text
error[E0080]: evaluation panicked: assets/shared/tuning/platformer.tuning.ron:13: this line is
not the one the constants were generated from. Run `cargo xtask tuning export` (it checks the file first)
```

Comments and spacing are left out, so they never ask for a new export. `test` and `package` don't write
the project's files: there a stale table is this error.

After the export, a renamed field breaks the game's own uses (`no field speed on type Walker`).

### 3. The PC follows the file; everything else is the constants

`Live<T>` is a field of the game's state that dereferences to the table.

- **On the PC** it holds a copy. With `live = true` the PC bake writes the values to the blob
  `tuning/<name>` (`TTUN`), the asset watcher bakes it again on a save, and `Live::refresh(platform)`
  at the top of the update takes it.
- **On the N64, the 3DS and the Web** it is an empty type and *is* the constants: no blob, no reader,
  no bytes of state. A table without `live` has no blob on the PC either.

**A blob that doesn't fit the program is refused whole.** Its header has a hash of every table's name
and fields, in order; the generated code has the same hash. Another hash, a cut, a spare byte or a
value outside its type gives one `TRINO_TUNING:` line in the log, and the game keeps the values it had.
So a field renamed under a running game changes nothing until the game is built again, and no number is
ever read as another field's.

The constants are one for every target, so a table has no per-platform override: a file of its name in
`assets/n64/` is an error, not a surprise. Two sets of numbers are two tables.

The bake record (ADR 0064) has a table as any other asset: an edit bakes `tuning/<name>` and nothing
else.

### 4. The review

`cargo xtask tuning diff <rev> [<rev>]` reads the manifest and the tables of each revision through
`git show` and prints a Markdown table of what moved, or against the files on disk:

```text
### `tuning/platformer` (version 1 → 2)

| Field | Before | After |
|---|---|---|
| `hero.speed` | `100.0` | `120.0` |
```

A table a revision can't read is listed as "not compared", with why, and the others still are.

## Consequences

- **A table's `rust` can't belong to a game that xtask itself links** (castle64, the showcase, Solid
  Eleven): its stale constants would stop xtask from compiling, and xtask is what writes them. The
  example is the platformer. A project outside this repository has no such limit.
- **A replay recorded on a PC with an edited table isn't the consoles'.** Export and build before
  recording; a packaged game bakes its blob from the same file as its constants.
- **Changing the fields changes the game's state.** Under `watch pc`, a rebuilt dylib with another
  `Walker` is a layout change like any other: restart.
- A `watch n64|3ds` builds once more after a table's edit, because the export writes a source file.

## Left out

- Ranges (`speed` between 0 and 200), enums, lists of any length, an asset's handle as a type.
- Live reload in the browser, and an editor panel for tables. The editor's Play compiles through cargo,
  so a stale table shows there as the error above.
- One type shared by two files, and field comments carried into the Rust.

## Evidence

`crates/scene/tests/tuning.rs` (the file, its problems by line, the blob, the diff, the guard),
`crates/core/tests/tuning.rs` (`Live` and what it refuses), `crates/asset-pipeline/tests/tuning.rs` and
`record.rs` (the manifest, the export, the bake), `xtask/tests/tuning_cli.rs` (the commands over a
repository with two revisions; rustc stopped at the line), `xtask/tests/tuning_live.rs` (the platformer
running while its file is saved), and the fuzz target `ttun`.
