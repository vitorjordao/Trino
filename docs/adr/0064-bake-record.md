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
- **Hashes decide.** Size, modification time and (Unix) change time only save reading a file
  again, and only for a file that had been still for two seconds when it was hashed: a file
  rewritten inside one tick of a coarse clock is read again.
- **The pipeline's version** is a hash of the sources of the pipeline, the core and the scene
  formats (`build.rs`), plus the type ids of the crates that decode and encode, which change with
  their version, features, profile and compiler. The program's own identity (what the stamp
  uses) would drop the record on every rebuild of the game, the case this is for. It is the
  fallback where the sources are not beside the crate.
- **Files no entry has any more are removed** after a recorded bake (names a bake gives:
  `<hash>.<kind>`), so the folder equals a clean bake's after an asset leaves the manifest or a
  texture stops needing its `.bc`.
- **A failed bake still records what it did**, so fixing one asset does not bake the others again.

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
  once.
