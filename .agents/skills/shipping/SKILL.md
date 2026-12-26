---
name: shipping
description: Ship a Trino game to players — achievements, stats, rich presence and cloud saves through `Platform` on every target (`assets/achievements.ron`, `cargo xtask services check|lock|list|export steam`), PC packages per OS (`cargo xtask package pc`: AppImage, zip with the .exe's icon and version, .app/.dmg, SteamPipe and butler layouts, signing; `package web`: a zip for itch.io; `--profile`: a demo with some asset groups), the Steam backend (`steam` feature), crash reports with consent, the version stamp (`build_info!`), `deck check`, and the 3DS `.cia`. Use for "achievements", "Steam", "itch.io", "package/release/distribute the game", "installer", "AppImage", "sign/notarize", "crash report", "version number", "Steam Deck", "Steam Cloud", ".cia".
---

# shipping: from a project to players

Guide: `docs/SHIPPING.md`. Decisions: `docs/adr/0029-shipping-services-packaging.md`.

## Achievements in a game

1. Write `assets/achievements.ron` (or use the editor's **Project › Achievements**):
   ids are Steam API names, `name`/`description` are string keys, `stat` + `threshold`
   unlock in the core. Add the keys to every `assets/i18n/<lang>.ron`.
2. `cargo xtask services check` — 0 errors before going on. `services list` shows the
   save cost.
3. Game code: `platform.unlock(AchievementId::new("X"))`, `platform.set_stat(..)`,
   `platform.set_presence(StrKey::new("presence.x"), &[..])`, `cloud_sync_hint()` after
   a save; `AchievementToast::update(platform, dt)` + `draw` after the HUD;
   `AchievementList` for the menu. Call the platform only when something changed
   (castle64's `report_services` compares one tuple a frame).
4. **Consoles:** store `platform.achievements().pack_for(&table, &mut buf)` in the
   game's save and `platform.restore_achievements(&state)` after loading it. The starter
   template (`templates/new-game/src/lib.rs`) does it; restoring shows no popups.
5. Before the first release: `cargo xtask services lock`. After it, only append.

## Packaging

```
cargo xtask package pc --project <dir> --smoke [--steam] [--itch] [--json]
cargo xtask package config --project <dir>                 # the keys and what package uses
cargo xtask package config set pc.identifier=com.x.y steam.app_id=480 --project <dir>
cargo xtask deck check --project <dir>
cargo xtask package 3ds --cia [--selftest] --project <dir>
```

- `--smoke` is the proof a package works: it runs the artifact from outside the
  repository (so the packaged mode, not the source tree, serves the assets), saves the
  frame to `dist/<stem>-smoke.png`, and crashes it once on purpose (`TRINO_CRASH_AFTER=3`)
  expecting one report and its input tail. Read `[package] smoke:` lines.
- Building takes minutes (fat LTO). Give a scratch project its own `CARGO_TARGET_DIR`
  only if you accept a full rebuild; `target/test-projects/<name>` with the engine's
  `target/` is fastest.
- Linux needs `mksquashfs` (`squashfs-tools`); the AppImage runtime downloads once into
  `target/tools` (SHA-256 pinned). Without FUSE: `APPIMAGE_EXTRACT_AND_RUN=1`.
- Windows and macOS packages build on their own OS (CI's `package` job). Local proof
  on Linux stops at the format writers' unit tests (`xtask/src/package/*.rs`).
- `--json` prints one JSON document on stdout and nothing else: the command runs itself
  again with its whole stdout on stderr and prints the report it left in a file
  (`package::report_alone`), so a `println!` in a build step can't break it. It did twice
  (mksquashfs's progress bar; "adding the wasm32 target", only on a machine without it).
- Test what `package` does around the compiler in `xtask/tests/package_fake.rs`: a real
  project with shell scripts as `cargo`, `rustup`, `wasm-bindgen` and `wasm-opt`, in seconds.
- **Path remapping and platform-only assets (issue #283):** `package pc` and `build web
  --release` pass `--remap-path-prefix` (home, cargo, rustup, sysroot, `CARGO_TARGET_DIR`,
  engine, project) via Cargo `--config` (`target."cfg(not(any()))".rustflags=[...]`, or
  `build.rustflags=[...]` when only array `[build]` is active, or `CARGO_ENCODED_RUSTFLAGS`
  when `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS` or string `[build] rustflags = "..."` is
  active), then audit the compiled binary with `remap::audit_binary_paths` (path-boundary
  matched, and disk-verified for single-component roots like `/src` or `/trino`). `package pc` bakes with
  `BakeOptions::for_pc_package` (no `.3ds.sprite`, `.graded.model`, `n64_format`, or
  duplicate loose copies of grouped assets for the default `native` profile) and audits
  both PC and Web packages. Proven by `xtask/src/package/remap.rs` (34-case Cargo
  parity), `xtask/tests/package_contents.rs` and `package_fake.rs`.

## Steam

- The PC crate needs `steam = ["trino-runner-pc/steam"]` (the templates have it) and
  `[steam] app_id`. The runner connects with `Client::init_app(app_id)`; without a client
  it prints `[trino] Steam is off (...)` and keeps the local file — so CI can smoke a
  `--steam` package with no Steam.
- `libsteam_api` is linked dynamically: `package` copies it beside the executable
  (Linux also gets `-rpath $ORIGIN`). `cargo run`/`cargo test` find it through cargo's
  `LD_LIBRARY_PATH`; a binary moved elsewhere without it won't start.
- `steamworks::sys` is private unless the crate's `raw-bindings` feature is on (Steam
  Input's handle types need it).
- Logic is tested with `store::MockStore`: change `StoreSync`, not the glue.
- Manual checklist with a client (app 480, Spacewar): unlock → Steam popup; stats
  survive a restart; reset clears; Cloud: save on machine A, load on B; rich presence in
  the friends list; Shift+Tab sets `services_info().overlay_open`.

## Crash reports

- The runner's hook writes `<save folder>/crashes/crash-*.txt` and, beside it, the last
  3 600 frames of input as `crash-*.trec` (#67; read it with `cargo xtask replay dump`).
  A check that counts the folder's files counts two per crash: count the `.txt`s.
  `Platform::log` lines are kept (`trino_platform_pc::system::remember_log`), `println!`
  is not.
- Test a panic hook in a **child process** (`crates/runner-pc/tests/crash_hook.rs`
  re-runs its own test binary with an env var): a hook is process-wide.
- Upload only with `CrashConsent::Allow` and an endpoint; `http://` to localhost works
  without features (tests use a `TcpListener`), `https://` needs `crash-upload`.

## The 3DS `.cia`

- `package 3ds --cia` fetches makerom 0.19.0, bannertool 1.2.0 and ctrtool 1.3.0
  (pinned; needs `curl`, `unzip`, `sha256sum`), writes `.cia` + `.cxi`.
- Prove it boots: `TRINO_3DS_APP=$PWD/dist/<name>.cxi cargo xtask test 3ds --no-build`
  after `package 3ds --cia --selftest` (the whole self-test and the 3DS goldens).
- `--selftest` is parsed globally by xtask (`main.rs`) and handed back to `package`;
  a new subcommand that wants it must do the same (it once built a non-test CIA and
  the harness waited forever at `test_mode=false`).

## Pitfalls

- A packaged game must not read or embed `CARGO_MANIFEST_DIR` paths: that's the build
  machine. Use `trino_runner_pc::project_root!()` in `pc/src/main.rs` (`TRINO_PACKAGED=1`
  omits it) and `RunConfig::save_dir()` for everything per player.
- Never pass `--remap-path-prefix` via `RUSTFLAGS` (it wipes out `.cargo/config.toml`
  `rustflags` and splits paths on spaces) and never reimplement Cargo's config/target
  merging by hand. Use `xtask/src/package/remap.rs`: Cargo's own `--config` merges files,
  `include`s and `cfg(...)` tables in Cargo's exact order, falling back to
  `CARGO_ENCODED_RUSTFLAGS` only when `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS` is set.
- The issue's `[pc.package]` collides with `[pc] package` (the crate); the packaging keys
  live directly in `[pc]`.
- `pkill -f <pattern>` from a shell whose own command line contains the pattern kills
  that shell (exit 144). Kill an emulator by its PID (`pgrep -f squashfs-root/AppRun`).
- Adding strings to `assets/i18n/*.ron` grows `fonts/i18n@<lang>` atlases
  (`chars = "auto"`): castle64's achievement texts took pt-BR and es-ES from 2 KB to
  4 KB of I4 (the whole TMEM). Check `cargo xtask i18n fonts --platform n64`.
- Cargo 1.100+ stores build-script outputs under `build/<pkg>/<hash>/out/` instead of
  `build/<pkg>-<hash>/out/`; `find_steam_lib` checks both layouts when copying
  `libsteam_api` / `steam_api64.dll`.
- A package has one form of each texture (#309, ADR 0092): `BakeOptions::for_pc_package` →
  `Blocks::{Alone, Out}`; `audit_pc_dir` and `audit_web_dir` refuse both forms together. The
  sizes by kind are `xtask/src/package/weights.rs`: a new entry kind or blob joins `parts`.
- Asset sizes before and after, in seconds and with no compiler: `package --json` with stand-in
  `cargo`, `wasm-bindgen` and `wasm-opt` scripts, as `xtask/tests/package_fake.rs` does (the bake
  and the zip are the real ones).

## A demo: content profiles (issue #201)

`[package.demo] groups = ["level1"]` in `trino.toml`, then `cargo xtask package pc|web|3ds --cia
--profile demo`. `boot` is always in, so move a level's assets to a group first (`cargo xtask
assets group`). Read the report's left-out list, then play the package with `TRINO_STRICT=1`
(`?strict` on the Web): a load of a group that isn't there panics with its name instead of
reading `Failed`. `docs/SHIPPING.md` › Content profiles.

- A cut group is `Failed` for good: a loading screen that only waits for `Ready` hangs.
- A new kind of file that names an asset (or a new manifest key that does) goes in
  `Profile::check_needs` (`crates/asset-pipeline/src/profile.rs`), and a new blob derived
  from an asset in `LeftOut::derived`, or a demo ships without what it draws and says nothing.
- `xtask/tests/package_fake.rs` proves the refusals through `package pc` and `package web`.
