# ADR 0050: Headless test mode — a game without a window, on the run's own clock

Status: accepted (December 2026). Implemented in `trino-platform-pc` (`PcPlatform::
set_manual_clock`, `advance_clock`, `is_manual_clock`), `trino-runner-pc` (the `headless`
module: `Headless`, `HeadlessConfig`, `Recorder`, `run_from_env`, `mux_ffmpeg`;
`TRINO_HEADLESS=1` in `run`), `apps/pc` (its own headless branch) and xtask (`headless run`;
`replay run --platform pc --shot` without `--window`).

## Context

A test, a CI job or an agent that wants to see and hear a game had two choices. The PC
hosts open a window (an X server under `xvfb-run` in CI) and run on the wall clock: a slow
machine plays a different game, and nothing captures the audio. The tests that skip the
window (`replay_gate`, `engine_checks`) each build their own renderer, platform and loop,
and none of them plays sound. Unity calls the mode we wanted batch mode: the game with no
display, the same frames on any machine, its output on disk.

![castle64's green-run recording played headless, N64 look, one frame in eight](../media/headless/castle64_green.gif)

castle64's green-run recording played headless with the N64 look, one frame in eight
(`docs/media/headless/`, also frames 100, 300 and 600 as PNGs). It has the same state hash
as a windowed replay (`0x03b2b02ef43cc1b3`).

## Decisions

### 1. A host module, not a crate or a trait

The core's `Renderer`, `Audio` and `Platform` are already the seam. Headless mode picks the
PC backends that need no display: `PcRenderer::new_headless` (offscreen), `PcAudio::
new_offline` (no device, no threads: `render` pulls the mix and fills streams inline) and
`PcPlatform`. `trino_runner_pc::headless::Headless<G: Game>` owns them and drives the game
in the same order as `trino_runner_pc::run`: the players' input, the asset groups, the
update, the render, then the host's requests (dropped here). `trino-core` is unchanged, and
there is no `GAME_API_VERSION` bump. A game picked at run time goes through `DynGame`, a
forwarding wrapper, so the harness stays generic and monomorphic.

### 2. The run's clock

`PcPlatform` keeps `Clock::{Wall(Instant), Manual(u64)}`. `set_manual_clock(start_us)` stops
reading the wall; `advance_clock(us)` moves it. `now_micros`, rumble timers and a pinned
`unix_seconds` (`pin_clock`) all read it. A headless run starts the clock at 0 and pins the
wall clock to `HeadlessConfig::unix_time` (2026-01-01 by default). Step `i` advances it by
`floor((i+1)·10⁶/fps) − floor(i·10⁶/fps)` µs, so after `N` steps it reads exactly
`floor(N·10⁶/fps)`, with no drift from rounding `1/60 s`. Every update gets `dt = 1/fps`, or
a recording's own `dt` in `run_replay` (the clock and the audio still advance one step). In
the env mode, `TRINO_FIXED_DT` is the update's `dt` as given; only the clock and the mix
step at the nearest whole fps (`0.018`: `dt` 0.018, 56 steps a second). A replay keeps its
recorded `dt` either way.

### 3. The A/V sync rule

Step `i` renders `floor((i+1)·rate/fps) − floor(i·rate/fps)` stereo frames of the mix,
after the step's update, so a sound the update started begins at sample
`floor(i·rate/fps)`. After `N` steps exactly `floor(N·rate/fps)` frames exist
(castle64's 761-frame recording at 48 kHz: 608 800). The frames are pulled in chunks of at
most 1024: a streamed track refills its half-second ring once per `render` call, so one
big pull would play silence past the ring (a pitfall).

### 4. Nothing from the machine

There is no save unless `save_dir` is set. Accessibility is the default and the system
language is `None` unless given (`TRINO_ACCESS`, `TRINO_LANG` in the env mode). The native
profile's quality is the preset table's High with dynamic resolution off (no calibration,
nothing written), and nothing compiles in the background (precompile off: passes build when
first drawn, as before). The players are what a windowed smoke run publishes: the env mode
gives player 1 an idle keyboard (`PlayersInput::single(IDLE)`), seated on seat 0 by the
harness's own `Seats`, with the game's seat requests applied and the baked `[players] max`
setup (`net/config`), as `run` does. Players the keyboard can't give (a recording's other
seats) are published as given, as a window host does for a replay. No pad can rumble:
`rumble_support` is `Unsupported` for every seat in every build (a window build with the
`gamepad` feature says `Disconnected`). Asset groups use `GroupPolicy::Immediate` by default: a requested
group is loaded whole at the next step's pump, whatever the disk takes. Bundles decode in
entry order (`BundleLoad::step_many` plans by index), so uploads are ordered too. Two runs
of castle64's recording write byte-identical PNGs, GIF and WAV on one machine. Across
machines the frames are GPU output, so goldens compare with a tolerance.

### 5. Output streams to disk

`Recorder` writes PNG frames (the `TRINO_CAPTURE` layout, on the existing writer thread), an
animated GIF (quantized on its own thread with a bounded queue; delays in centiseconds,
rounded cumulatively so the total keeps to the run's time) and a 16-bit stereo WAV whose
header sizes are written at the end. Memory stays bounded however long the run.
Finishing a recording finishes every output, then returns the first error:
- a PNG frame the writer couldn't write (fewer written than captured);
- a GIF with no frame (no file is left);
- a WAV past the format's 4 GB, which stops at the limit and stays a valid file of what came
  before.
`Headless::audio` keeps the whole mix only with `keep_audio` (on by default for tests, off in
the env mode). Writer paths are made absolute first (the background-thread cwd pitfall). An
mp4 is `mux_ffmpeg` over the PNGs and the WAV. For a library caller, no `ffmpeg` on the
`PATH` is `Ok(false)`. A run that asked for an mp4 by name fails without one. No test needs
it.

### 6. Three faces

- **Library:** `Headless::new(cfg, make)`, `step`/`step_with`/`step_no_render`,
  `run_replay(trec, until)` (`Err` on a divergence or a recording of another game), `frame`,
  `second_screen`, `audio`, `state_hash`, `parts`, `record`/`stop_recording`.
- **Env:** `TRINO_HEADLESS=1` in `trino_runner_pc::run` (before the event loop is created) and
  in `apps/pc` (castle64, the showcase; Solid Eleven goes through `run`). It honours
  `TRINO_SMOKE_FRAMES` (default: a replay's end, else 60), `TRINO_FIXED_DT` (fps = 1/dt),
  `TRINO_REPLAY*`/`TRINO_RECORD*`, `TRINO_CAPTURE*`, `TRINO_SCREENSHOT`, and the new
  `TRINO_CAPTURE_VIDEO=<x.gif|dir|x.mp4>` and `TRINO_CAPTURE_AUDIO=<x.wav>`. It prints a
  `TRINO_HEADLESS:` line (frames, audio frames, RMS, state and frame hashes, wall time) and
  `TRINO_RUN_OK`. An output asked for and not written (a capture, the mp4, the screenshot), a
  diverged replay or a setup error prints `TRINO_HEADLESS_ERROR: <why>` (after the
  `TRINO_HEADLESS:` line when the run got that far) and exits 1. The windowed paths are
  unchanged.
- **CLI:** `cargo xtask headless run` runs the PC app in a child process with those
  variables. Every `TRINO_*` variable in the caller's shell is removed first
  (`headless::child_env`), so one left over from a window run (`TRINO_GAME`,
  `TRINO_REPLAY_UNTIL`, `TRINO_CAPTURE_EVERY`, a look override …) can't change the run the
  flags describe. Only hardware and diagnostic choices stay: `TRINO_POWER`, `TRINO_THREADS`,
  `TRINO_PC_TNL_THREADS`, `TRINO_TRACE` and `TRINO_REQUIRE_GPU`. Its JSON has `ok: false` and
  the app's `error` when the run failed. xtask's own build stays free of the PC's audio and window crates, which the
  console jobs build without ALSA. That is why it doesn't run in-process.

### 7. One frame body for every PC host

`trino_runner_pc::frame` holds what a frame does with the game, once:
- `game_frame` pumps the asset groups (zone `groups`), runs the host's update hook (zone
  `update`), then applies the player's access settings and renders (zone `render`), and
  returns the update and render µs;
- `record_frame` feeds the `TRINO_FRAME:` meter;
- `screenshot_from_env` writes `TRINO_SCREENSHOT`.

`run`'s window loop, `apps/pc`'s own loop and `Headless` all call it. Before this, the body
was in two loops, and the harness would have made a third copy. What differs stays with each
host: the input (devices, a recording, the bot, netplay), what happens to the game's requests,
and the clock. The update hook is a generic closure, which also covers netplay's session and
the hot-reloaded dylib (`apps/pc`'s `HotGame` is a `Game` over the dylib's exports). So no
dynamic dispatch or allocation is added to a frame.

Two visible changes in `apps/pc`:
- the castle64 and showcase frames now use `run`'s zones (`update`, `render`) instead of one
  `game` zone; the scene player, which is not a `Game`, keeps it;
- the access settings are applied after the update (as `run` does), so a change made in an
  options menu shows in the same frame instead of the next.

Measured on one machine under other load, windowed (`TRINO_SIM=native
TRINO_FRAME_LIMIT=unlimited TRINO_SMOKE_FRAMES=1200`, release). There were six interleaved
pairs per game, three in each order. Medians, before → after:
- castle64: avg 2640 → 2552 µs, low 1 % 9265 → 9066 µs;
- Solid Eleven: avg 7092 → 7064, p50 6904 → 6890, p95 9329 → 10068, p99 11146 → 11048 µs.

The paired differences change sign: after was faster in 5/6 (castle64 avg) and 3/6 (Solid
Eleven avg, p50, p99) of the pairs. One binary's own spread across rounds is larger than the
gap between the two: noise, no regression.

## Consequences

- CI's desktop job runs a smoke with no X server at all.
- Tests get sound: `xtask/tests/headless.rs` asserts the mix's length to the frame, its
  level, and two runs' bytes.
- Not covered: the scene player (`TRINO_SCENE`) and castle64's bot (`TRINO_BOT`) stay
  windowed (the app says so and exits 2). Netplay (`TRINO_NET`) is not driven headless.
- `replay_gate.rs` keeps its own host: it tests the console self-test step itself
  (`castle64::selftest::replay` through `GroupHost`), which the harness would bypass.
