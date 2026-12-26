# ADR 0064: The bake record — a development run bakes only what changed

Status: accepted (December 2026). GitHub #224.

A development run bakes the project's assets before the first frame. The bake wrote a file only
when its bytes changed, but it decoded and converted every master to find that out, on every
start. The editor's stamp (`stamp.rs`) skips a whole bake when nothing changed at all; one saved
sprite brought all of it back.

## Decisions

- **A record per baked folder**, `target/assets/pc.trino-record`, beside the folder like the
  editor's stamp and not in it: the folder holds what a clean bake writes and nothing else.
- **A unit per asset that costs something**: sprites, sounds, music, models, fonts, raw blobs,
  animation graphs, collision meshes, group bundles. A unit keeps:
  - a hash of its settings: its whole manifest entry and those it reads (a LUT's entry, the
    models of a graph and the names of the sounds its events may use);
  - each file it read, by content hash. The places `resolve_source` looked at first are listed
    as missing, so an override that appears is a change. A glTF's buffers and images count, the
    N64's own master counts for a PC sprite (its N64 format is chosen there), and so does a LUT;
  - each file it wrote, by content hash, and its lines of `index.toml`.
- **What costs next to nothing has no unit** and bakes every time: the mix, the presets, `[net]`,
  UI screens, string tables, particles, LUTs, scenes. Their inputs need no list to keep right.
- **Skip only when sure.** A record that is missing, damaged (it carries its own checksum) or
  another pipeline's means a full bake. So do, for one unit, a file that can't be read, one that
  changes while the bake runs, and a glTF `uri` only the importer can resolve (escapes, schemes).
- **Hashes decide.** On Unix, size, modification time and change time save reading a file again,
  and only for a file that had been still for two seconds when it was hashed: a file rewritten
  inside one tick of a coarse clock is read again. Elsewhere every listed file is read on every
  bake: without a change time, a file swapped for one of the same size and date (an archive with
  fixed dates, a copy that keeps them) looks like the old one. Windows has a change time, but the
  standard library does not give it on stable Rust.
- **The pipeline's version** has four parts:
  - a hash of the sources of the pipeline, the core and the scene formats (`build.rs`);
  - the libraries the bake uses, and those below them, by name, version, source and checksum in
    `Cargo.lock` (`record/lock.rs`);
  - the compiler, the target and the optimization level;
  - what the libraries make of a few small samples (`record/probe.rs`). A lock file does not say
    with which options a library was compiled, and two programs of one workspace differ in them:
    xtask's `image` reads TGA, the game's does not. Listing options would drop the record for
    the ones that change nothing; the samples' bytes tell only the ones that count.

  Two programs that bake the same bytes keep each other's record. The program's own identity (what
  the stamp uses) would drop it on every rebuild of the game, the case this is for. It is the
  fallback wherever something the bytes come from can't be named: the sources are not beside the
  crate, a library is a folder (a `[patch]`, or `paths` in a cargo configuration), or the lock
  file is not known (next). A program known only by itself bakes everything once after each
  rebuild, and never keeps an old asset.
- **The lock file is the built workspace's**, found from the build's output folder
  (`<workspace>/target`). With the engine as a submodule the game's build goes by the game's
  `Cargo.lock`, not by `engine/Cargo.lock`, which lies nearer to the crate; the editor and
  `cargo trino` are built in the engine's workspace and go by the engine's. **When the target folder is
  moved** (#234), the lock file is not known and the program's own identity stands in: each rebuilt
  program bakes everything once, and xtask and the game don't keep each other's record. Two checks
  find it out:
  - `build.rs` sees `CARGO_TARGET_DIR` and its kin, the key `build.target-dir` or `build.build-dir`
    in a cargo configuration above the target folder (not the words: an alias with `--target-dir`
    moves only its own command's), and a target folder with no lock file beside it;
  - a project's own configuration, or `--target-dir`, can name the target folder of *another*
    project, whose lock file is then the one beside it, and cargo doesn't tell a build script
    whose build it runs in. So the program looks when it bakes (`record/program.rs`): cargo writes
    beside a program the files it was built from (`<program>.d`): those of the packages in folders
    that it reaches through other packages in folders, and no further.
    A package that lies elsewhere must be in that lock file as one in a folder: a path dependency
    in another repository, with its own lock file or with none, is the project's, and rebuilding
    the game keeps its bake. A file with that lock file as the nearest one above it must be in the
    list, and no other lock file above one may name all these packages too (two copies of a project that
    share a target folder). The engine's own files are left out. A program without that list (a
    test, a program copied elsewhere) goes by itself too, and so does one that includes a file of a
    package that isn't its dependency.
- **A library replaced without a trace in the lock file.** Checked with cargo 1.100:
  - `paths = [..]` builds a folder while the lock file keeps the published checksum. Two checks,
    when the program bakes. The first is that no library of the bake that the lock file has only as
    a published one is in `<program>.d`. **It catches** a library that a package in a folder depends
    on directly: with the engine in a folder (a path dependency, a submodule), the pipeline's own
    dependencies, such as `hound`. It is the same wherever `paths` is set: the project's
    configuration, one it takes in with `include`, `CARGO_HOME`'s, or `--config`. A library the bake
    doesn't use changes nothing. **It misses** a library below a published one (`ttf-parser`, which
    comes in through `ab_glyph`) and any library when the engine is a git dependency (`cargo xtask
    new --standalone --git`): their folders are not in `<program>.d`.
  - So the second check (#250, `record/config.rs`) reads the key itself, where cargo reads it: the
    configurations above the workspace and above the folder the program was started in,
    `CARGO_HOME`'s, and the files they `include`. An entry whose folder holds a library of the bake,
    or that can't be read, leaves the program to its own identity: each rebuild bakes everything
    once. An entry with other libraries changes nothing, and a project without the key pays for a
    look at those few files, once per program (0.2 ms, debug build).

    Not `build.rs`: cargo doesn't run it again when `paths` starts to replace a library below a
    published one, and watching files that may not exist would run it on every build. Two other ways
    were measured and left out: the library's folder in the program's own bytes (the places its
    panics name) is not there for every library, nor in a stripped program, and is a search through
    500 MB in a debug xtask; cargo's files per library in `target/` have no documented layout and
    keep entries of earlier builds.

    **Not seen:** in those same two cases, the key given on the command line
    (`--config 'paths=[..]'`) or in a configuration removed since the program was built and run
    without cargo. There, bake everything after each edit (`cargo xtask assets pc --full`, or
    `TRINO_BAKE=full` for a run of the game), or use `[patch]`.
  - A `[patch]` in a configuration or in `--config` takes the source out of the lock file, like one
    in `Cargo.toml`.
  - A `[source]` replaced by a registry or a mirror must give the lock file's checksum. One
    replaced by a folder (`cargo vendor`) is not in `<program>.d`, but cargo refuses to compile a
    vendored file that was edited. **Not seen:** an edit made with the package's list of checksums
    (`.cargo-checksum.json`) changed to allow it, or inside cargo's own unpacked copies
    (`CARGO_HOME/registry/src`). Cargo itself doesn't notice those in a built project. After one,
    bake with `--full`; for an edited library, use `[patch]`.

  Before, the type ids of the libraries stood in for the lock file. They missed an edit inside a
  patched folder, and the other project's lock file was believed.
- **Files no entry has any more are removed** after a recorded bake (names a bake gives:
  `<hash>.<kind>`), so the folder equals a clean bake's after an asset leaves the manifest or a
  texture stops needing its `.bc`.
- **A failed bake still records what it did**, so fixing one asset does not bake the others again.
  A long one saves the record every five seconds, in the same way, so one that is killed is taken
  up where it was. Nothing in a record is believed without its inputs and baked files being
  checked, so an early one is as safe as the last.

## Who uses it

| | Bakes |
|---|---|
| `trino-runner-pc`, `apps/pc`, the headless harness (`bake_for_run`) | what changed; `TRINO_BAKE=full`: everything |
| `cargo xtask assets pc\|web` | what changed; `--full` or `TRINO_BAKE=full`: everything |
| The watcher (hot reload), the editor's start | what changed |
| Assets › Reimport All, the Console's Re-bake | everything |
| `package`, `build web`, tests (`bake_all`) | everything, with no record read or written |
| CI | everything (`TRINO_BAKE: full` in `ci.yml`; its cargo cache may restore `target/`) |

The consoles' own bakers in xtask (`n64.rs`, `n3ds.rs`) are not part of this.

## Consequences

- A new input that a unit reads must be in the list given to `Session::unit`, or its edit is not
  seen. `crates/asset-pipeline/tests/record.rs` compares the folder with a clean bake after every
  kind of edit, on the four platforms: add the edit there.
- A debug and a release build have different versions, so switching between them bakes everything
  once. So do a game and the editor of its engine submodule when their two lock files name
  different versions of a library the bake uses. `cargo xtask new` starts the game's lock file
  from a copy of the engine's, which keeps them equal until one is updated.
- Off Unix a start reads every listed master and baked file. Measured on Linux with the shortcut
  off, files in the system's cache: 0.13 to 0.16 s became 0.15 to 0.19 s for 1,942 small entries
  (39 MB), and 0.02 s became 0.23 s for 300 files of 2 MB (1.2 GB with their baked copies). Not
  measured on Windows.
- A library the bake starts using must be tried in `record/probe.rs` if its options can change what
  it gives.
