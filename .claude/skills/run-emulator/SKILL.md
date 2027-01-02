---
name: run-emulator
description: Run or test Trino builds in emulators — ares (N64) and Azahar (3DS) — launch the game, run the automated test harness (self-tests, the emulator golden frames, the N64 perf gates), provision headless emulators, or iterate with the watch loop. Use for "run on N64/3DS / test in the emulator / emulator loop / emulator CI" requests.
---

# run-emulator

```
cargo xtask run n64            # build + open the game in ares
cargo xtask test n64           # build test ROM, self-test + golden frame + perf gates (300s timeout)
cargo xtask test n64 --bless   # same, rewriting tests/golden/n64/showcase.png + tests/perf/castle64_n64.toml
cargo xtask watch n64          # rebuild ROM + relaunch ares on every save

cargo xtask run 3ds            # build + open the game in Azahar
cargo xtask test 3ds           # build test app + assert TRINO_TEST_PASS + golden frame (300s timeout)
cargo xtask test 3ds --bless   # same, rewriting tests/golden/3ds/castle64_hub.png + castle64_hub_bottom.png + showcase_bottom.png
cargo xtask build 3ds --selftest && cargo xtask test 3ds --no-build   # build, boot later
cargo xtask watch 3ds          # rebuild .3dsx + relaunch Azahar on every save
cargo xtask run|test|watch 3ds --accurate-timing   # Azahar's "Simulate 3DS GPU timings" on for this session
TRINO_AZAHAR_GPU_TIMING=1 cargo xtask test 3ds     # the same, from the environment
```

Real consoles instead of emulators (`run n64 --device sc64|everdrive`,
`run 3ds --device network --ip <IP>`): the `hardware` skill and `docs/HARDWARE.md`.

## Emulator locations

- **ares**, in order of preference:
  - `$TRINO_ARES`: a path to the binary, or `docker` for the headless image;
  - else `ares-v148/` in the repo root (gitignored).
- `cargo xtask emulators setup ares` builds the `trino-ares` image from
  `docker/ares/Dockerfile` (ares v148 n64 core, Xvfb, Mesa lavapipe). Then:
  ```
  TRINO_ARES=docker cargo xtask test n64
  ```
  This is what CI runs. The golden frame matches on lavapipe too, because
  parallel-RDP is bit-exact.
- **Azahar**, in order of preference:
  - `$TRINO_AZAHAR`;
  - `target/emulators/azahar/` (from `cargo xtask emulators setup azahar`, Linux
    x86_64: the pinned 2126.2 AppImage, SHA-256 checked and extracted);
  - the default install dir;
  - PATH.
- Headless Azahar: run the test under
  `xvfb-run -a -s "-screen 0 1280x720x24"`. Its runtime libraries are listed in
  `.github/workflows/ci.yml` (job `n3ds-emulator`).
- Azahar exiting **127** with `libOpenGL.so.0: cannot open shared object file` is a
  missing `libopengl0` on the host. Without sudo: `apt-get download libopengl0`,
  `dpkg-deb -x libopengl0_*.deb <dir>` and run the test with
  `LD_LIBRARY_PATH=<dir>/usr/lib/x86_64-linux-gnu` (verified 2026-10-17, `test 3ds`
  passed that way).
- A `docker build` of `trino-ares` failing on `security.ubuntu.com:80 … Connection
  refused` while the host reaches it is transient: rerun `emulators setup ares`.

## Test protocol (same on both consoles)

`test <console>` bakes a `test_mode` marker into the filesystem (DFS/RomFS). The app
detects it and runs `run_self_test` (`apps/<console>/src/…`):

1. `castle64::selftest::engine_checks`, one `TRINO_STEP:<name>` per engine service:
   text, blob, save, textured_3d, billboards, **occlusion**, smooth skin, portals.
   `occlusion` (boxes standing on a big floor, pixels read back) is the check that
   caught the 3DS drawing floors over characters — it fails on any backend that
   resolves depth per triangle instead of per pixel.
2. Audio checks.
3. The showcase demo and the baked scene.
4. On N64, the golden frame (showcase). The `water` step runs with the engine
   steps; the N64 then measures the `showcase-river` perf scene and dumps its frame
   as the third golden, `tests/golden/n64/showcase_river.png`. The 3DS dumps the
   same scene after the showcase panel as its fourth, `tests/golden/3ds/showcase_river.png`.
5. castle64 physics and a bot that plays a full stage.
6. N64: the perf scenes (`TRINO_PERF_SCENE:` / `TRINO_PERF_MODEL:` lines, gated —
   the `n64-performance` skill). 3DS: the golden frames (castle64 hub perf scene:
   the top screen, then the same frame's touch screen, `castle64_hub_bottom.png`).
7. 3DS: the `showcase panel` step (`showcase::panel::check_panel`, the same code
   `xtask/tests/showcase_panel.rs` runs on the PC's 3DS profile): the showcase's touch
   panel read back (button fills by state 2 px inside every corner, background 2 px
   outside every edge, no panel on the top screen), a top-screen click ignored, two
   FOG taps through `update`. Its last frame is the third golden,
   `showcase_bottom.png`. It runs last so its toggles cannot leak renderer state
   (the texture filter persists) into castle64's goldens.
8. N64 and 3DS, each its own golden: `decals_corner` (the `decals` step's corner) and
   `palette_mean` (`castle64::surface_palette::console_picture`: a palette model in the mean
   colors the console's bake folded into it, each square probed). The PC has no such
   model: `asset-pipeline/tests/console_palette_wall.rs` holds the colors there. A new
   3DS golden is only written to `target/3ds/` until it is committed.

The `dual screen` step probes both 3DS screens through `read_screen_pixel(Screen, ..)`
(`trino_debug_pixel(x, y, bottom)` in the shim), drawing the probed frame three
times because both LCDs are double-buffered. ares logs `dual screen single screen
(collapsed)`: `on_screen(Bottom)` must say no there.

It prints `TRINO_TEST_PASS` or `TRINO_TEST_FAIL:<reason>` on the debug channel. The
harness matches the strings, kills the emulator and sets the exit code. New console
tests follow the same pattern: add a step to `castle64::selftest` so the PC suite
(`xtask/tests/engine_checks.rs`) runs it too.

- **N64 channel: ISViewer.** ares echoes it to stdout and the harness reads the pipes.
  - **Golden frame:** the ROM renders the showcase's first frame and dumps the
    framebuffer as `TRINO_FBR:` hex rows plus `TRINO_FB_END:<w>x<h>:<fnv>`. xtask
    rebuilds the PNG and compares it pixel-exactly with
    `tests/golden/n64/showcase.png`. A mismatch is written to
    `tests/golden/n64/actual/`. Review the diff before re-blessing.
  - **Perf gates:** per-scene, per-stage, per-model cost in **emulated N64 time**
    (ares emulates the count register). The harness requires the T&L work
    counters to equal the PC baseline (`tests/perf/castle64_work.toml`) and the
    times to stay under `tests/perf/castle64_n64.toml`, then prints a table with
    the cost-model estimate. Workflow, layout caveats, history: the
    `n64-performance` skill. `bench_tnl` is host CPU only.
- **3DS channel: `svcOutputDebugString`.** Azahar logs it to `azahar_log.txt`: under
  `%APPDATA%/Azahar` on Windows, `~/.local/share/azahar-emu` on Linux.
  - The harness seeds a fresh `qt-config.ini`, or patches an existing one, with
    `log_filter=*:Info Debug.Emulated:Trace` and `instant_debug_log=true`.
  - Without the second setting, the file log only flushes on Error entries, and
    the magic strings can sit in the buffer.
  - The harness re-reads the log every 500 ms and only consumes **whole lines**
    (Azahar may be mid-write).
  - **Golden frame:** the app renders the castle64 hub perf scene (fresh game) and
    `N3dsRenderer::dump_framebuffer` prints the top screen in the N64's
    `TRINO_FBR` format (RGBA5551, so `fbgolden::FbCapture` rebuilds it). Compared
    with `tests/golden/3ds/castle64_hub.png` **within a tolerance**
    (`fbgolden::check_close`: mean ≤ 3, ≤ 2% far pixels) because Azahar's GPU output
    depends on the host OpenGL (desktop GPU vs CI's llvmpipe — unverified in CI so
    far). Locally it reproduces exactly (mean 0.00). `xtask/tests/n3ds_parity.rs`
    holds the PC's N3ds look to the same image (mean 0.60, 1.0% far when written).
  - Visual debugging without a window: `renderer.read_pixel` in a TEMP step and
    `runtime::log` the values (that is how the light leak below was found).

## Traces (issue #62, ADR 0030)

- Every boot prints the `trace` step's `TRINO_TRACE:selftest …` lines; `test n64|3ds`
  collect them (not echoed, like `TRINO_FBR` rows) into `target/traces/<n64|3ds>.json`
  and the raw `.log`, and fail the engine's run when the session is missing or lacks the
  step's names.
- `--trace` builds the engine's zones in (`trino-core/trace`) and traces each perf scene
  (N64: `n64-<scene>`, `n64-cpu-<scene>`, the micro scenes; 3DS: the 30 timed frames of
  `3ds-<scene>`) into `target/traces/<console>-trace.json`. Perf gates and goldens are
  skipped on that ROM (another binary); `--bless` must never come with it.
- `run n64|3ds --trace`: the play loop flushes `n64-castle64` / `3ds-castle64` (a
  project's `N64Host`/`N3dsHost::run`: `n64-game` / `3ds-game`) every 60 frames. Docker
  ares without the harness, for a quick look:
  `timeout 60 docker run --rm --init -v $PWD/target/n64:/rom:ro trino-ares --no-file-prompt
  --setting Video/Quality=SD --setting Audio/Driver=None --setting Paths/Saves=/tmp/
  /rom/trino.z64 > play.log; cargo xtask trace report play.log` (verified 2026-10-24).
- A 3DS `--trace` boot prints ~2 500 lines (20 000 events); Azahar's log keeps up.

## Players and replays (issue #67, ADR 0036)

- **The `players` step.** `test n64` expects `TRINO_STEP:players connected=1111`,
  because ares v148 plugs a pad into all four ports, unconditionally (desktop-ui's
  `nintendo-64.cpp`; only one game id gets three). `test 3ds` expects `0001`.
- **The `replay` step** plays castle64's PC recording and prints `TRINO_STEP:replay ok
  frames=731 checked=731 hash=…`, then the float control word (`fcr31=0x01800e04` on
  the N64, `fpscr=0x83000013` on the 3DS).
- **The re-recording.** The ROM also streams its re-recording as `TRINO_REC:<hex>` lines
  ending in `TRINO_REC_END`. The harness doesn't echo them: it compares them byte for
  byte with `assets/shared/replays/castle64_green.trec` and writes its copy to
  `target/n64/replay-n64.trec` (`replay-3ds.trec`). A mismatch names the first byte
  that differs.
- **Replay any recording in an emulator:** `cargo xtask replay run <file> --platform
  n64|3ds [--until-frame N] [--shot x.png]`. It builds a non-test image with
  `replay.trec` in the DFS/RomFS, then waits for `TRINO_REPLAY_DONE`. The engine's
  image runs castle64; replay Solid Eleven from its project (`--project`).
- **Record in an emulator:** `cargo xtask replay record <out.trec> --platform n64|3ds`.
  A `/record` file in the image (its text is the game's name) makes
  `N64Host`/`N3dsHost::run` stream the live input as `TRINO_REC:` lines. The file is
  written when the emulator closes or times out. Play in a local ares or Azahar
  window: `TRINO_ARES=docker` has no window to play in.

- **The `lockstep` step (issue #117):** `test 3ds` and `test web` expect `TRINO_STEP:
  lockstep … hash=0x031055f051d3adfe` (`castle64::selftest::LOCKSTEP_HASH`). Azahar also
  prints `TRINO_UDS: probe init=ok`, its local-wireless service answering. The N64 skips
  the step: it has no network, and the step would add code to its thin base heap.

## Two Azahar instances over local wireless (issue #117)

`cargo xtask net 3ds [--docker <image>] [--no-build]` builds a host and a join castle64
(`TRINO_UDS` / `TRINO_UDS_SCRIPT` staged into the RomFS). It then runs
`tools/uds-test/two-azahar.sh` (Linux: Xvfb, openbox, xdotool, ImageMagick; or inside
`--docker`, which installs them).
- **Separate settings.** Each instance has its own `HOME`/`XDG_*`, so the per-user log
  and config never mix (the same trap as two `test 3ds` runs).
- **The room.** A runs Multiplayer › Create Room as Unlisted. The fresh B is renamed
  (Configure › System › Username, Regenerate MAC) before it boots the join build:
  rooms refuse a second "AZAHAR". B then runs Direct Connect to 127.0.0.1.
- **Clicks, not shortcuts.** Without a window manager Qt never gets keyboard focus, so
  start openbox. The clicks are for 1600×900 and Azahar 2126.2. If Azahar's dialogs
  move, take an `import -window root` shot and find the new positions.
- **Verdict:** both logs print `TRINO_NET_HASH:600:0x94fa2260aa5f5154`, the hash
  `replay_gate.rs` gets from the PC's lockstep. Shots and logs land in
  `target/net-3ds/run/`.
- **Status (2026-11-03):** it passed under `trino-ci3ds-boot`, a local image only:
  the CI's 3DS environment plus apt. CI doesn't run it yet.
- **Killing Azahar:** it ignores SIGTERM in a container; use `kill -9`. Never `pkill
  -f <app>.3dsx` from a `docker exec sh -c`: the shell's own command line matches, and
  it kills itself.

## Hardware tiers (issue #54, ADR 0020)

Both consoles have a base and an expanded variant, and one ROM / app runs on both. The
first line after boot names the one found: `TRINO_HW n64 ram=8M tier=expanded`,
`TRINO_HW 3ds new=1 speedup=1 app_ram=96M tier=expanded`. The 3DS then logs its system
language, `TRINO_LANG en` (a bare tag; `none` when CFGU fails), which the `i18n` step's
`Localizer::pick` matches by primary subtag (issue #59).

```
cargo xtask test n64 --expansion-pak both     # with the Pak, then without (CI)
cargo xtask test 3ds --new3ds both            # as a New 3DS, then an old one (CI)
cargo xtask test 3ds --speedup off            # the build without the 804 MHz mode
cargo xtask run n64 --expansion-pak off       # run/watch: on|off, else ares's own setting
```

- Unset, `test` boots on (the emulators' defaults, what every golden and perf ceiling
  was measured with); `run`/`watch` leave the emulator's own setting.
- ares takes `--setting Nintendo64/ExpansionPak=true|false`. Azahar's is `[System]
  is_new_3ds` in `qt-config.ini`, forced for one session like `--accurate-timing`
  (both lines, the `\default=false` one too; a `.trino-new-3ds` copy restores it, and
  the boot echoes `System_IsNew3ds:`).
- Each boot checks three lines: `TRINO_HW` against the switch; the engine self-test's
  `TRINO_STEP:hw tier <tier> … data=<tier>` (the probe scene, the tier sparks and the
  tier-only model were the hardware's tier); on the 3DS `TRINO_STEP:worker core=2` on a
  New 3DS, `core=1` on an old one.
- `--no-build` (CI's split): the app's own speedup setting is taken from its
  `TRINO_HW` line; the rest is still checked.
- **Stereo in Azahar (issue #63):**
  - **The right eye reads back:** Azahar renders it into its own framebuffer even with
    its 3D factor (`[Renderer] factor_3d`) at 0, the default. The `stereo` step reads
    `GFX_RIGHT` through `trino_debug_pixel(…, 2)` with the slider fixed by the game
    (`StereoSettings::with_slider`).
  - **No config needed:** the harness doesn't touch `factor_3d`. The slider the
    emulated app reads stays 0, so games run mono and every 3DS golden stays the mono
    frame.
  - **Clock speed isn't timed:** Azahar times the CPU the same as a New 3DS and an old
    one (`cpu_us` identical on both, 2026-10-24). Only `--accurate-timing`'s GPU is
    modelled.
- **One Azahar at a time on a machine.** Its log and config are the user's, not the
  worktree's: two runs at once read each other's lines (a failure in a step your branch
  doesn't have) and flip each other's `is_new_3ds`.

## Notes

- **Azahar GPU timing (`--accurate-timing`, `docs/HARDWARE.md` › Before the 3DS):**
  - **What it is.** Off by default since Azahar #2774. With it off (per issue #43)
    the emulated GPU runs at host speed, decoupled from the PICA200's limits, so a
    GPU-bound frame can look cheap. The flag forces `[Renderer]`
    `simulate_3ds_gpu_timings=true` *and* `simulate_3ds_gpu_timings\default=false` in
    `qt-config.ini`. With `\default=true` Azahar ignores the value.
  - **The key name.** Issue #43's `simulate_gpu_timing` is not a key Azahar reads. Get a
    name from the binary (`strings usr/bin/azahar | grep -i simulate`) and from the
    boot log's `Renderer_<Name>:` lines.
  - **No flag, no change.** The user's setting stands, and CI runs at the default
    (off).
  - **Restore after the emulator exits.** Azahar writes qt-config.ini while it runs
    (`Paths\recentFiles` changes on every boot), and maybe again on a normal close
    (not checked). So xtask restores after it exits, and only our two lines (`with_gpu_timing`, line-based, keeps CRLF).
    `test` kills and waits, `run` blocks until Azahar closes, `watch` restores when
    the loop ends.
  - **Interrupted sessions.** `qt-config.ini.trino-gpu-timing` holds the user's lines
    until then. The next 3DS emulator command restores from it, which covers Ctrl+C.
  - **Proof it applied.** `test` echoes the boot log's
    `Renderer_Simulate3DSGPUTimings:` and fails if it says false while the flag is set.
  - **Cost.** On 2026-10-16 the self-test took 7.7–8.2 s from boot to pass with it
    on or off (three runs, noise-level), and the goldens were unchanged.
  - **Scripting it.** SIGTERM doesn't close Azahar (use SIGKILL, or close the window).
    Never `pkill -f AppRun.wrapped`: the pattern matches the shell running it. Use
    `pgrep -x AppRun.wrapped`.
  - **Mixing commands.** `run 3ds` rebuilds `target/3ds/trino.3dsx` as the game, so a
    following `test 3ds --no-build` boots castle64 and "stalls before the first step".
- **Timeout length:** 300 s by default; `TRINO_EMU_TIMEOUT=<secs>` overrides it (CI uses
  900). On 4 CPUs, ares/lavapipe takes ~95 s and Azahar ~15 s.
- **A timeout** usually means one of these:
  - the app crashed before the test: look for `TRINO_PANIC:` in the harness output;
  - a modal dialog blocked the emulator. A read-only ares save path pops one; the
    Docker mode passes `Paths/Saves=/tmp/`.
  - In a container, screenshot the Xvfb display with ImageMagick's
    `import -window root`.
- **Renderer state carries over between games in one boot.** The self-test runs
  the showcase before castle64 on the same renderer; castle64 never set a light and
  rendered with the showcase's colored, fogged one (found by the 3DS parity test:
  24.5 mean diff → 0.6 after castle64 declared `set_light` every frame). A game
  must set camera and light itself.
- **N64 stack (64 KB, libdragon's main stack, nothing stops an overflow):**
  `TRINO_STACK:<bytes>` lines report the high-water mark (a painted pattern,
  `trino_stack_used`), and `check_stack` in `apps/n64` **fails the self-test above
  60 KB**. Until 2026-10-13 the baked-scene step overflowed it (main +
  `run_self_test` + `check_baked` + `ShowcaseGame::from_baked`, ~22 KB values built
  by value) and the ROM hung at random points, timing-dependent because
  interrupts push onto the same stack. Fixed by running each showcase step in its own
  `#[inline(never)]` function (peak 47.6 KB then; 57 224 bytes on 2026-10-16 main and
  58 040 with the showcase's touch panel, against the 61 440 gate: ~3.4 KB left). **`Box::new(big())` does not help**:
  LLVM still builds the temporary in the caller's frame. Find big frames with
  `mips64-elf-objdump -d -C target/n64/trino.elf` and grep `addiu sp,sp,-<N>`
  (`run_self_test` was 21 KB, `tessellate` is 10 KB).
- **The ares output is buffered:** after a hang, the last line printed is not where
  the ROM stopped. Bracket with `TRINO_STACK`/`TRINO_STEP` lines and compare runs.
- **No in-place hot reload on consoles:** `watch` kills and relaunches, watching
  `examples/`, `assets/` and the console's own crates.
- **CI** (details, local replicas and red-run debugging: the `ci` skill):
  - the `n64` job boots the test ROM in the cached `trino-ares` image;
  - `n3ds` builds `--selftest` and uploads it;
  - `n3ds-emulator` (ubuntu-24.04) boots it, because the devkitARM image's glibc is
    too old for the AppImage.

## A project's self-test: the football template (2026-10-16)

```sh
cargo xtask new se-demo --standalone target/test-projects/se-demo --template football
TRINO_ARES=docker cargo xtask test n64 --project target/test-projects/se-demo
cargo xtask build 3ds --project target/test-projects/se-demo --selftest
cargo xtask test 3ds --project target/test-projects/se-demo --no-build
```

- **Output:** the hosts print `TRINO_FRAME:match …`, `TRINO_SE_HASH:<hex>` (the
  sim's state after the script, which `check()` holds to the PC's) and
  `TRINO_SE_RENDER_CPU`, then dump the `match` golden (and `match_bottom` on the
  3DS).
- **Measured results:** ares 30.9 ms avg over four code layouts (first iteration:
  26.6 ms, with lighter bodies) against a 33.3 ms gate; Azahar 16.8 ms.
- **No local devkitPro?** Build the project's `.3dsx` in a devkitPro image with Rust
  nightly (the `n3ds` CI job's container plus rustup), then boot it on the host with
  `test 3ds --project … --no-build`.
- **The script must press a kick at each kick-off.** A side the human controls waits
  up to 8 s for one, and the first script idled three seconds of its 300 frames that
  way.
- **Keep the build cache between re-scaffolds:** move the project's `target/` aside,
  scaffold again, and move it back. A cold N64 build of the project takes minutes.
