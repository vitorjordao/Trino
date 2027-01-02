---
name: build-web
description: Build, run and test Trino in a web browser (wasm32-unknown-unknown, WebGPU with a WebGL2 fallback) — `cargo xtask build|run|test web`, the Playwright harness, KTX2 textures, the browser self-test and goldens, and the WebGL2 traps. Use for any "web / wasm / browser / WebGPU / WebGL / itch.io" request.
---

# build-web

```
cargo xtask build web [--release]              # target/web/{index.html, trino.js, trino.wasm, snippets/, basis/, assets/*.pak}
cargo xtask build web --release --out dist/web # a folder to upload (the editor's Export Web Package)
cargo xtask run web [--port 8080] [--query "?game=solid-eleven&backend=webgl2"]
cargo xtask test web [--browsers chromium,firefox,webkit] [--headed] [--no-build] [--bless]
cargo xtask assets web                         # the Web bake alone (KTX2 beside the masters); only what changed, --full: everything
```

ADR 0019 is the design; `docs/PLATFORMS.md` › Web the user guide.

## What runs where

- `crates/render-wgpu`: the PC's renderer, shared. Anything you change there changes the
  Web too — run `xtask/tests/web_parity.rs` (PC vs `tests/golden/web/`) and a browser.
- `crates/platform-web`: browser-free modules (`keys.rs`, `pack.rs`, `b64.rs`,
  `sound.rs` — TSN2 decode whole or in stream blocks, the bus-settings text: host tests)
  and wasm-only ones (`platform.rs`, `input.rs`, `audio.rs`, `assets.rs`, `runtime.rs`,
  `js.rs` + `glue.js`). Off wasm32 only the first build.
- Web audio (#53, ADR 0021): pack TPAK v2 (sounds are TSN2, kind 7 the `TMIX` mix; v1
  packs load, `TS16` migrates to PCM16 TSN2). Effects decode into `AudioBuffer`s at
  load; streams are 8192-sample chunks scheduled ≤ 1 s ahead (`audio.rs`), so a hidden
  tab runs dry after 1 s and counts an underrun. Each bus is a gain node fed by
  `BusMixer` in `poll()`. The player's volumes: `localStorage` `trino-audio:<save>`.
- Asset groups (#56, ADR 0022): pack TPAK v3 names each non-boot group (`Kind::Group`);
  its bundle is `<pack>.<group>.tbnd` beside the pack (`pack::bundle_url`), fetched the
  first time the game loads the group and kept (`src/groups.rs`; which request to send and
  what a failed or damaged one leaves is `src/bundles.rs`, tested off the browser, #236:
  a failure is forgotten, so unload + load asks again). The self-test's `asset groups` step
  first loads a group from an address that isn't there, then for real (`run.mjs` keeps every
  `fetch` in `__fetches` and checks the second one's `cache: "reload"`), and later
  soaks load/unload over animation frames: WebGL2 frees GPU objects
  only once the event loop turns.
- The page's warm-up is `WebConfig::precompile` (`CURRENT` unless told), asked for before
  the first game frame and paced (ADR 0113): after a frame it hands the browser one
  pipeline, or one pass that is no family, and the next once `onSubmittedWorkDone` says the
  last is through. That is only heard between tasks: a loop on `precompile_status` inside one
  animation frame never ends (the engine checks' `shader precompile` step asks `blocking()`
  there), and a big paced request takes a frame or more per pipeline. A game drawn
  with `ScenePrecision::Bits32` gives `Some(PrecompileRequest::CURRENT.with_precision(..))`
  there.
- Input, clock, rumble, images (ADR 0045): the keyboard's bindings are
  `keys::WebBindings` (the PC's key table and labels), rebound by `KeyRequest`s the
  runtime applies before each poll and stored in `localStorage` `trino-input:<save>`
  (not in a self-test or a smoke run). `Keyboard::state` latches keys tapped since the
  last read, so call it once a frame. `?unix=<seconds>` pins `unix_seconds`. Rumble goes
  to `Gamepad.vibrationActuator` (`dual-rumble`, reached by `js_sys::Reflect`: Firefox
  has none, so its pads read `Disconnected`). `save_image` is a PNG download (`image.rs`;
  the object URL lives until the next download).
- `apps/web`: `lib.rs` (game by `?game=`), `selftest.rs` (`?selftest`), `index.html`
  (templated by xtask: `{{TITLE}}`, `{{CANVAS_ID}}`), `vendor/basis/` (Binomial's
  transcoder, the KTX2 decoder in the browser).
- `xtask/src/web.rs`: toolchain checks, the packs, wasm-bindgen, the HTTP server, the
  harness and the golden comparison.
- `tools/web-test/run.mjs`: Playwright, one process, every browser; writes
  `target/web-test/<run>/{console.log, *.png}` and `results.json`.

## Toolchain

- `wasm32-unknown-unknown` (xtask runs `rustup target add` when missing).
- The wasm-bindgen CLI at the **exact** version of the `wasm-bindgen` crate in
  `Cargo.lock` (the workspace pins `=0.2.x`): `$TRINO_WASM_BINDGEN`, PATH, or installed
  into `target/tools` by xtask the first time (about a minute). Bump the crate and the CLI
  follows.
- `test web`: Node.js. xtask runs `npm ci` in `tools/web-test` and `npx playwright
  install <browsers>` (skip with `TRINO_SKIP_BROWSER_INSTALL=1`). The full Chromium is
  needed for WebGPU (`npx playwright install chromium` installs it with the headless shell).

## The browser self-test

`?selftest` (spread over animation frames): `castle64::selftest::engine_checks`, audio,
idle input, `ktx2 transcode` (both Basis modes decode exactly as the bake's native
transcoder: fixtures `web/ktx2_*` packed by xtask), the showcase demo + baked scene,
castle64 settle/walk/jump + the bot's Green Hills run, `quality bench` (#55: the
calibration one rAF per frame, each preset's median of frame intervals, ≤ 3 s, the
renderer restored; `TRINO_STEP:quality bench low=… pick=… elapsed_ms=…`), Solid Eleven's scripted match
(`TRINO_SE_HASH` must equal `solid_eleven::selftest::EXPECTED_HASH`), then the golden
frames `showcase`, `castle64_hub`, `texture_formats`, `draw_2d` at 640×480, single-sampled.

**The WebGPU run takes two browsers at once.** SwiftShader compiles the linear light's
pipelines for minutes, one at a time (in CI: 540 s of an 876 s run), so `run.mjs` opens
`?selftest&part=linear` (`BlendWarm`, then the linear blend's and the lamps' frames, which
must build nothing: `built_ahead`) beside `?selftest&part=main` (every other step). Both
must pass; together they run 485 s in CI. The main page's log is `console.log`, the other's
`console-linear.log`, and the run prints both times. A new step goes in the main page unless
it only probes what the warm-up builds; a new pipeline family the warm-up asks for grows
the linear page (300 s in CI, so about 200 s of room under the main one). Without `part`,
`?selftest` runs everything in one page (the other browsers, WebGL2, a browser by hand).
The harness also times its own checks after the self-test as `harness ...` steps.

The harness then reloads (`localStorage` save still there), clicks (audio `running`) and
presses keys (`__trino.info.input` shows them). Runs: `chromium-webgl2`,
`chromium-webgl2-noblocks` (every compressed texture extension hidden, #309: the self-test and
the goldens from textures decoded to RGBA8, `target=RGBA8` checked in the load's log),
`chromium-webgpu` (skipped, not failed, when the browser gives no adapter),
`firefox-webgl2`, `webkit-webgl2`. Goldens: mean ≤ 3/255, ≤ 2% far pixels; `--bless`
rewrites them from the first passing run — review the PNGs, and run `web_parity`.

Locally, Chromium's WebGL2 is SwiftShader (as in CI) and its WebGPU, Firefox and WebKit
use the real GPU; all four stayed within 0.12/255 of each other on the goldens.

Debug a run: `target/web-test/<run>/console.log` has every `TRINO_STEP:` and the
browser's own warnings; `--headed --browsers chromium` shows the page; `?log` adds a log
panel; `globalThis.__trino` in devtools holds the state (`steps`, `info`, `frames`).

Quality (#55, ADR 0023 §10): `?quality=low|medium|high|ultra|auto` forces a preset for
the page; the self-test and `?frames=` pin High (deterministic goldens); otherwise the
start is the saved `localStorage` `trino-quality:<save>`, then a phone or tablet → Low
(`platform-web/src/device.rs`), then the project default (`auto` benches over the first
animation frames). The console's `TRINO_QUALITY: preset=… source=… gpu=… mobile=…` line
says what was picked; WebGPU reports `gpu=unknown` (browsers hide the adapter's name).

## The page (issue #201, ADR 0071)

- `apps/web/index.html` is the engine's developer page. A project's `[web] template`
  replaces it (`xtask/src/web_page.rs`: markers, escaping, `[web] files`); the starter is
  `templates/standalone/web/index.html`, the guide `docs/COOKBOOK.md` › Give the Web build
  its own page. Without the key `index.html` must stay the same bytes.
- `trino_loading` (`glue.js`) sends `trino-loading` events; the byte count is
  `progress.rs`, tested off the browser.
- `run.mjs --own-page` (xtask adds it for a template) proves the page. Give it a real
  server when headers matter: Playwright's `route.fulfill` adds a `Content-Length` of
  its own, so a "no size" test through it passes without testing anything.
- What a page tells the engine by an event (`blur` under a "turn your device" message) is
  lost before `ready`: nothing listens yet. And `canvas.focus()`, a tapped button or a
  return to the tab gives the focus back. Send it again after each (`covered()`).
- `[web] files` is published whole: `copy_files` follows links, refuses what leads out of
  the project and leaves dot names behind. Keep a new copy of project files under the same
  rules.
- `Content-Length` with `Content-Encoding` counts compressed bytes; `fetch` reads decoded
  ones. itch.io and most hosts compress: never divide one by the other.

- No Playwright browsers and none to install: `TRINO_SKIP_BROWSER_INSTALL=1
  TRINO_WEB_FIREFOX=/usr/bin/firefox cargo xtask test web --browsers firefox` drives the
  system's Firefox (WebDriver BiDi, a throwaway profile). Playwright's
  `touchscreen.tap` sends nothing there, on any page: the finger in a frame is skipped
  and the log says so; CI's own Firefox checks it.

## Memory (issue #287, ADR 0091)

- `renderer/memory.rs` holds the policy (`KEEP` on the PC, `SAVE` on the Web) and the count
  (`video_memory`); `platform-web/src/memory.rs` the browser-free half of what a refusal or a lost
  context leads to (`Ladder`, `Guard`), which host tests run; `runtime.rs` asks and acts.
- See it: `__trino.info.vram`, the console's `TRINO_VRAM` line. `tools/web-test/memory.mjs <url>
  [webgl2|webgpu] [chromium|firefox]` runs the check alone against a served build: it wraps the
  browser's calls, counts every texture and buffer, and refuses past a limit.
- A new pass with targets of its own joins `pass_bytes` and `free_targets` (memory.rs), or the count
  is short and a shrink leaves it whole. The check compares the engine's count with the outside one.
- A new reader of a mesh's vertices on the CPU calls `kept.read(id)` first: with `release_meshes`
  the vertices may be gone, and a slice of nothing draws nothing without a word.
- A new field of `PcRenderer` or `Memory` is decided in `renderer/take_over.rs` (it does not compile
  before): carried to the renderer made after a lost context, or a reason why not. Something a game
  sets once and never again is carried; give it a line in `platform-pc/tests/take_over.rs`.
- `?pack=bytes` loads the pack as a page with bytes of its own does (`load_pack_bytes`), `?pack=two` one more after
  it by its address, `?pack=again` tries an address without a pack first: for the check.
- Something new that a frame makes calls `note_growth()` after it, or the peak misses it.
- Local WebGPU loses its device by itself without the SwiftShader arguments of `run.mjs`.
- `run.mjs`' ceiling (`GPU_CEILING`) is castle64's peak at 1280x720, High: raise it on purpose.

## Textures (issue #309, ADR 0093)

- The pack and the bundles have a texture once: KTX2, or RGBA8 where the bake made no KTX2 of it.
  `TRINO_ASSETS: … target= ktx2_gpu= ktx2_rgba8=` says what the browser samples.
- On WebGL2 `target=BC` needs `s3tc`, `s3tc_srgb`, `rgtc` and `bptc` all four (wgpu's rule).
- A KTX2 entry alone begins an asset. Loaders ask `Entry::begins_asset`; one that lists "variants" by
  kind drops the second of two textures in a row, with no error.

## Traces (issue #62)

Every browser run's `trace` self-test step prints `TRINO_TRACE:selftest …` on the console;
`test web` reads `target/web-test/<run>/console.log` into
`target/traces/web-<run>.json`. `build|run|test web --trace` builds the zones in: the page
prints the lines every 120 frames (session `web`) and each zone becomes a
`performance.measure` entry (DevTools › Performance shows them under Timings).
`TraceHost` is the same struct the PC uses (`trino_render_wgpu::trace_host`). GPU pass
zones need `TIMESTAMP_QUERY`: none on WebGL2.

## Recordings and online play (issue #67)

- **Recordings:**
  - `?replay=<url>` (+ `replay_until`) plays a `TREC` back. The page finishes with the
    verdict (`TRINO_REPLAY: … on web`) and keeps drawing the last frame for a
    screenshot.
  - `?record` keeps the recording in `__trino.info.recording` (base64, refreshed every
    60 frames and at the end).
  - Both live in `trino_platform_web::replay::WebSession` (`run_game`) and in
    `apps/web`.
- **The self-test's `replay` step** downloads the recording's bundle with the other
  groups (`groups_frame`) and logs the re-recording as `TRINO_REC:` lines. `test web`
  compares them per browser run (`target/web-test/<run>/replay.trec`).
- **Online:** `?net=<room>&lobby=ws://<ip>:7401` (`apps/web/src/net.rs`,
  `trino_net::rtc`).
  - **Setup:** a WebSocket to `cargo xtask net lobby`; then the lower seat creates an
    unordered, `maxRetransmits: 0` data channel and offers. SDP and ICE travel
    URI-encoded in `SIGNAL` lines.
  - **Host candidates suffice** on one machine or a LAN. Chromium needs
    `--disable-features=WebRtcHideLocalIpsWithMdns` there, and Firefox
    `media.peerconnection.ice.obfuscate_host_addresses=false` (`tools/web-test/net.mjs`
    sets both).
- **`cargo xtask net web`** builds, serves and runs a lobby, then opens two
  Solid Eleven pages in separate browser contexts. Each plays its seat of
  `two_players.trec` (`net_script`) and logs `TRINO_NET_HASH:760:<hash>`; the run fails
  when they differ (`target/web-net/results.json`, screenshots).
- **`trino-net` is std, and ggrs needs its `wasm-bindgen` feature** on wasm32 (`instant`,
  `getrandom/js`). The feature is set in `crates/net/Cargo.toml`'s wasm target section.

## Traps (all hit while building it)

- **A uniform block's size must be a multiple of 16 bytes on WebGL2** (wgpu's
  `DownlevelFlags::BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED` is missing there): a struct that
  grows by one `f32` passes every native test and WebGPU, then every WebGL2 browser
  panics creating the pipeline (`fs_post` at 104 bytes, Bongo-Kart #181). Pad it, and
  let the shader's layout test check `size % 16 == 0` (`post.rs::the_uniforms_match_
  the_shader_layout`). Run `cargo xtask test web` for any shader struct change.
- **Chrome refuses WGSL that naga accepts.** `a | b << c`, `a & b != 0u` and `a && b || c` need
  parentheses in the grammar; naga reads them anyway, so every native test, WebGL2 and Firefox pass while
  WebGPU in Chrome drops the whole module and draws black. The self-test still says `PASS`
  (probes are skipped there): only the goldens fail, and the reason is in
  `target/web-test/chromium-webgpu/console.log` (`Error while parsing WGSL`).
  `crates/render-wgpu/tests/wgsl_grammar.rs` finds the mix natively, in the
  `.wgsl` files and in the shaders written inside `.rs`.
- **WebGL2 depth:** naga's GLSL can't `textureLoad` a `texture_depth_2d`, and wgpu's GL
  backend leaves a depth texture's filter incomplete (a fetch reads 0). Shaders that read
  depth go through `depth_as_float` (unfilterable float binding + a nearest sampler at
  `NEAREST_DEPTH_BINDING`); check them with
  `cargo test -p trino-render-wgpu webgl2_shaders_translate_to_glsl_es_300`.
- **WebGL2 can't copy depth** (`copy_texture_to_texture` → `GL_INVALID_FRAMEBUFFER_
  OPERATION`): `renderer/depth_blit.rs` draws it.
- **WebGL2 texture arrays:** wgpu's GL backend makes a square texture with a multiple of six layers a
  cube and one with a single layer a plain texture; an array view of either reads 0, silently
  (`lamp_map::array_layers` asks for one more). Only the browsers show it: the renderer takes its
  WebGL2 path on wasm alone, so a native renderer forced to GL stops at its first pipeline.
- **No MSAA on WebGL2** (no `sampler2DMS` to read the multisampled depth): `set_msaa` keeps
  one sample there; the goldens are single-sampled anyway.
- **No synchronous read-back in a browser:** `read_pixel` is `None` (probes `skipped`);
  use `start_read_offscreen` + `poll_read` across frames.
- **`std::time::Instant` panics on wasm**: shared code uses `web_time::Instant`.
- **wgpu 29 needs a display handle for canvas surfaces** (`new_canvas` passes a
  `RawDisplayHandle::Web`).
- **A browser without Web Audio** (Playwright's WebKit on Windows) runs `WebAudio`
  silent, voices ending by the page clock.
- **WebGPU needs a secure context** (`127.0.0.1` yes, `about:blank` no) and an adapter;
  the headless shell has none.
- **Closures handed to JS must outlive their use:** a fire-and-forget sound clears its
  `onended` before its `Closure` drops (`audio.rs`).
- **wgpu objects aren't freed on drop in a browser** (the page's GC frees them): never
  allocate per frame or per probe on WebGPU. `try_read_texture` returns `None` there
  before allocating; mesh uploads go through `queue.write_buffer`, not
  `mapped_at_creation` (Chromium on SwiftShader refused one partway through Solid
  Eleven's 197 meshes).

- **The shadow map's raw depth (#86's blocker search) is read through a second binding
  on WebGL2** (the map again as unfilterable float, binding 5, and the nearest sampler,
  binding 6: `shadow_map::map_read_as_float`). A `textureLoad` of the map itself fails
  naga's GLSL translation. To check a renderer feature no web golden turns on, opt
  castle64 in locally, run `cargo xtask test web --browsers chromium` (both Chromium runs
  pass the golden within its tolerance even with a small change), and compare
  `target/web-test/chromium-webgl2/castle64_hub.png` with the WebGPU one: they should match.

- **A nearly full tmpfs `/tmp` crashed the WebGL2 run** (GitHub #107): `chromium-webgl2
  … FAIL in 2.6 s · page.waitForFunction: Target crashed` at the `asset groups` step, on
  `main` too, while CI and the WebGPU run passed. Playwright launches Chromium with
  `--disable-dev-shm-usage`, so its shared memory (and the profile) live in `TMPDIR`; the
  kernel log showed the same `int3` in the headless shell's `Compositor` thread each time
  (`grep traps: /var/log/kern.log`), no OOM kill. Reproduced by filling `/tmp` (7.3 GB
  tmpfs): 78 % full (1.7 GB free) crashes, 65 % (2.6 GB free) passes; the same 5.6 GB in
  `/dev/shm` (same RAM pressure) passes. The driver was never involved: the headless
  shell's WebGL2 runs on SwiftShader (`TRINO_WEB: adapter="ANGLE (… SwiftShader …)"`).
  The xtask now starts every harness with `TMPDIR=<root>/target/web-tmp`
  (`web::harness_command`: `test web`, `replay run --platform web`, `net`). A new
  script that launches Playwright goes through it. To see the browser's own stderr,
  run with `DEBUG=pw:browser`.

- **The `slowest steps` line charges everything after the last `TRINO_STEP` to it** (the
  harness's checks after the verdict included): the last probe read 221 s with the palette
  there and 218 s with `surface maps` there. Compare whole-run times and `max_us` of
  `TRINO_FRAME:selftest` for what a step costs. A long `golden frames` can be the next
  step's pipelines: a pipeline compiled in blocking mode stalls the read-backs queued
  before it.
- **A golden frame that draws a grouped asset loads the group a stage early.** A step
  that loads inside one call has its group in `castle64::selftest::STEP_GROUPS`, but
  after the soak (`keep_bundles(false)`) every load is a request again: load it before
  `Stage::Golden` and wait over frames, as `StoryWarm` does (#373).

## Browser-only rules a self-test must prove with the browser (issue #200)

- **`open_url` is `window.open`, valid only inside a fresh user gesture.** The rule is
  `trino_platform_web::gesture::GestureWindow` (host-tested: one second, spent by a tab,
  forgotten). The self-test (`apps/web/src/selftest.rs`) proves a good address with no gesture is
  refused, then waits for the harness's click; `run.mjs` counts the tabs through
  `context.on("page")` (none before the click, exactly one after, at the page's own
  `/trino-open-url-test`, which the harness answers with `context.route`). Never prove it from
  `open_url`'s return value alone.
- **`window.open(url, "_blank", "noopener")` returns `null` on success**, so the backend opens
  without the feature and sets `tab.opener = null` itself.
- `display_density` is `devicePixelRatio`, read every frame (a zoom changes it without a canvas
  resize).

## Touch and focus in the harness (issue #199)

- Chromium takes real fingers over CDP (`Input.dispatchTouchEvent`): `touchStart` and
  `touchMove` list every finger held, `touchEnd` lists the ones that **lift**.
- Desktop WebKit has no such channel and `new Touch(...)` is an "Illegal constructor", so
  the harness dispatches plain events carrying `touches` / `changedTouches` objects. Its
  `maxTouchPoints` stays 0 even with `hasTouch`, so `has_touch_screen` turns on with the
  first finger there.
- `__trino.info.buttons` tells every change of the pointer's buttons as `<bits> <x>,<y>`. To put a
  whole click inside one frame, dispatch its events in one `page.evaluate`: `page.mouse.click`
  takes several tasks, and a frame may run between them.
- A blur or a focus dispatched on `window` is what the backend listens for; a hidden page
  is `visibilitychange`. Both events in one `evaluate` make a loss that is over before the
  next frame, which the game must still read.
- In another site's frame, a touch gives the game the focus only because `touchstart` calls
  `canvas.focus()` (the prevented tap wouldn't), and Firefox gives it back with a `focus`
  on the document alone. `frameCheck` proves both with `page.touchscreen.tap`, a real
  touch in all three engines.
- WebKit doesn't launch on Fedora (it wants Ubuntu's `libicu74`, `libmanette`): run
  `run.mjs` in the Playwright image with `--network host` against a server on the host
  that sends the COOP/COEP headers.

## GPU-less Linux (CI)

What the `web` job needs, all found the hard way (reproduce with Docker:
`mcr.microsoft.com/playwright:v1.63.0-noble`, `docker run --init --ipc=host`):
- Chromium WebGPU: `--use-angle=swiftshader --use-vulkan=swiftshader
  --use-webgpu-adapter=swiftshader` (the harness adds them on Linux). With
  `--disable-vulkan-surface` the canvas swap chain had no shared-image backing and
  Chromium destroyed the device (`device.lost` reason `destroyed`) mid-run.
- Firefox: headless has no WebGL there ("Exhausted GL driver options"); headed under
  `xvfb-run` it gets llvmpipe. `TRINO_WEB_FIREFOX_HEADED=1` runs it headed.
- Audio: Firefox's `AudioContext` stays `suspended` without an output device; CI starts
  PulseAudio with a null sink. Playwright's Chromium runs an `AudioContext` with no
  gesture whatever the autoplay flag, and WebKit starts `running`: only Firefox proves
  the suspended → running unlock.
- Firefox and WebKit on WSL: run them in the Playwright Docker image
  (`mcr.microsoft.com/playwright:v1.63.0-noble`) with `--init` (xvfb-run as PID 1 hangs)
  and a PulseAudio null sink, and serve the build from inside the container (Docker
  Desktop's host network is not WSL's localhost).
- Self-test checks that count frames need steady frames: the first frames after the
  GPU-heavy steps are slow (the `audio codecs` step waits for 10 steady frames).
- **The audio clock can stand still under a context that says `running`** (#302): Chromium parks
  its output after 30 s of silence, and the next sound waits for the output to come back: 10 ms
  on a desktop, 2 s on CI's PulseAudio null sink. `ended` then comes late but on time by
  `currentTime`. On CI it takes about 35 s of silence (up to 32 s the output woke at once), so
  only the slowest runs failed at `audio codecs`.
  A deadline for a sound counts `Audio::audio_clock()`, not frames (`SoundWait` in castle64's
  self-test). To see it, log `currentTime` beside `performance.now()`.
- Never `pkill -f` a pattern that also appears in your own shell command: it kills that
  shell.

## Sizes and speed (2026-10-18)

castle64 + showcase pack 456 KB (33 KTX2 textures, Vorbis sounds; 944 KB before #53), Solid
Eleven's 2.18 MB (3.07 MB with 16-bit PCM). The release wasm is ~5.4 MB before compression
(lewton added 72 KB gzipped). The self-test takes
8–15 s per browser locally.
