# ADR 0060: host services: display density, asking the host to quit, opening an address

Status: accepted (December 2026). Issue #200. No format changes: three defaulted `Platform`
methods (four, with the two `can_*` questions) and two small core modules, so the game-api
version stays (a new method with a default does not change the dylib's ABI). The number of this
ADR may change if another PR takes it first.

## Context

A game that ships on the PC and in a browser asks the machine three small things the engine
did not answer:

1. **How big is a finger?** The Web backend read `devicePixelRatio` for its canvas and kept it
   to itself; the PC's window knew its scale factor and kept it too. A touch target sized in
   picture pixels is 44 px on a 1080p desktop and a speck on a phone at ratio 3.
2. **Quit.** A "Quit" entry in a menu. The window's close button was the only way out.
3. **Open a page.** A feedback form, a store page. A game cannot do it itself: the PC needs a
   launcher, the Web needs a user gesture.

## Decisions

### 1. Density is physical pixels per logical pixel

`Platform::display_density() -> f32`, default `1.0`. A *logical* pixel is the CSS reference
pixel (1/96 inch). The PC reports the window's scale factor (1.25 at "125 %", 2 on a Retina
display), the Web `devicePixelRatio` (a zoom changes it, so the Web reads it every frame), the
consoles `1`: their one fixed screen has no such setting and the picture is the screen.

The picture is a third number: the PC and the Web draw at the output size over an integer pixel
scale (`DisplayInfo::pixel_scale`). `trino_core::density::picture_px(logical, density,
pixel_scale)` is `logical * density / pixel_scale`, so a 44-logical-pixel target is the same
physical size on every screen. `density::dpi`/`from_dpi` convert to dots per inch on the CSS
reference (96 per logical inch) for a game that thinks in dpi.

`density::sanitize` makes any host value safe to divide by: NaN, zero, negative and
`-infinity` read as 1, the rest clamps to 0.25..=8. Both hosts call it, so a game never checks.
A simulated console profile on the PC keeps the window's real density: the services belong to
the machine, the look to the profile.

### 2. Quitting is a request with a capability question

`can_quit() -> bool` (default `false`) and `request_quit()` (default no-op). The PC says `true`:
the host takes the request after the frame (`PcPlatform::take_quit_request`), after the settings
and saves the frame wrote, and exits as the close button does. A headless run records it
(`Headless::quit_requested`) and `run_from_env` stops at once. The Web, the N64 and the 3DS say
`false` and ignore the call:

- **Web:** a page cannot close its own tab (`window.close` works only on a window the script
  opened), so the honest answer is "no" and the game hides its entry.
- **N64:** there is no operating system to return to.
- **3DS:** a homebrew title can return to its launcher, but the engine's loop has no exit path
  yet and a `.cia` returns to HOME by another route; it is a documented no-op here and a
  follow-up if a game wants it.

A game may call `request_quit` everywhere; `can_quit` is only for hiding the menu entry.

### 3. Opening an address: one check, two ways to open

`open_url(&str) -> Result<(), OpenUrlError>` (default `Unsupported`) and `can_open_url()`.
`OpenUrlError` is `Unsupported`, `Invalid`, `NeedsGesture`, `Failed`.

**One check for both hosts** (`trino_core::url::check`): 1..=2048 bytes of printable ASCII, no
space, none of `" < > \ ^ ` { | }`, an `http://` or `https://` scheme in any case, a host, no
`user:password@`. It is stricter than RFC 3986 on purpose: the address is data for a launcher
and a browser, and "percent-encode it" is a rule a game can follow. `javascript:`, `file:`,
`data:`, `steam:` and other schemes are refused: what an address *can do* is the game's
business, but opening arbitrary protocol handlers from a game is not the engine's.

**The PC** hands the address to the system's launcher as one argument of a program, never to a
shell: `xdg-open <url>`, `open <url>`, and on Windows `rundll32 url.dll,FileProtocolHandler
<url>` (`cmd /c start` would read `&` as a second command). The launcher sits behind a
`UrlOpener` trait: `CommandOpener` (the default), `NullOpener` (headless runs accept and open
nothing, and `PcPlatform::opened_urls` keeps the last 16) and any fake a test brings. A
missing launcher is `Failed`, with the child reaped on a thread. There is no gesture rule on the
PC.

**The Web** calls `window.open(url, "_blank")` and then cuts the tab loose (`opener = null`);
the `noopener` feature is not used because it makes the call return nothing even on success, so
a refusal could not be told apart. A browser opens a tab only while the player's click, key
press or tap is fresh ("transient user activation": one second in Safari, five in Chrome and
Firefox, spent by the first window). `trino_platform_web::gesture::GestureWindow` is that rule
on the page clock, in pure Rust: the input listeners stamp each gesture (`pointerdown`,
`keydown`, the canvas's mouse and touch events), the runtime hands the stamp to the platform
once a frame, and `open_url` answers `NeedsGesture` without calling the browser when the stamp
is older than a second (Safari's, the strictest, so a request it lets through is one every
browser accepts) or already spent. If the browser still refuses (`window.open` returns
nothing) the answer is `NeedsGesture` too. So a game calls it in the update that sees the
press; a "really open it?" dialog's own button press is a new gesture.

**The consoles** answer `Unsupported` and open nothing.

### 4. What was left out

- **Dpi from the monitor's physical size.** The PC reports the OS's scale factor, not the
  panel's true dots per inch (a 27-inch 4K and a 13-inch 1080p at "100 %" differ). Logical
  pixels are what every platform's own UI guidelines use, and winit and the browser expose
  nothing better portably.
- **Safe-area insets** are the renderer's (`window_safe_area`), not this service's.
- **A `quit` for the 3DS** (see 2) and **a confirm-before-quit** flow (the game's menu).
- **Per-gesture timestamps from gamepads.** Browsers do not count a pad button as a gesture, so
  neither does the rule.

### 5. The longest frame is the game's to choose (issue #245, December 2026)

Every host cuts a frame's `dt` to 0.1 s, so a dragged window doesn't teleport anything. Below
10 frames a second that is slow motion, and a fixed-step game with its own cap on catch-up
never reaches it. So the PC and the Web read the limit from their configuration
(`RunConfig::max_dt`, `WebConfig::max_dt`; 0.1 by default, a limit that is none, like 0 or
NaN, is the default too), through one function, `trino_core::frame_time::frame_dt`. The
consoles keep 0.1: their frames don't pause.

`Platform::frame_seconds(dt)` is the time before the cut, for menus and timers outside the
simulation. It takes the update's `dt` and gives it back where nothing else is known, so the
consoles need no code. **It is not recorded**: a `TREC` holds the `dt` the game got, whatever
the limit was, so old recordings play the same and a replay's `frame_seconds` is that `dt`. Online it is
the session's `dt` too: the game plays on `Neutral`.

**Time away is one frame.** A browser stops the frames of a hidden tab, and some systems those
of a minimized window. The first frame back lasts all the time away: the game gets `max_dt`,
and `frame_seconds` says the rest. With a limit of 1/3 s that is 1/3 s of simulation, with an
infinite one it is the whole absence. The hosts don't drop it, because a lost focus alone
doesn't stop the frames, and the two would then differ.

## Tests

The step `host services` is in `castle64::selftest`, the same code on the PC
(`xtask/tests/engine_checks.rs`, with a fake console and a console that lies), in ares, in
Azahar and in the browsers: density in range and exactly 1 on a console, the address check on
this CPU's `f32` and bytes, `open_url` answering `Invalid` where it can open and `Unsupported`
where it can't, a console never opening a good address, `request_quit` called only where it is
a no-op. A good address is not tried on the PC or the Web from the shared step: it would open
a real tab.

The browsers have their own half (`apps/web/src/selftest.rs`, `tools/web-test/run.mjs`): the
self-test first proves that **a good address with no gesture is refused**, then waits for the
harness's click, opens one tab on it (the harness checks that no tab existed before the click,
that exactly one exists after, and that it is the page's own `/trino-open-url-test`), and
proves the gesture was spent: a second request in the same frame is refused.
`gesture::GestureWindow`'s boundary (exactly one second, a clock ahead, spent, forgotten) and
the PC's launcher (an argv with `&;$` in the address, no shell, a missing program) are host
tests.

## Cost on the N64

Five defaulted trait methods add five `dyn Platform` vtable slots to each backend (a few dozen
bytes of `.rodata`) and the `host services` step adds one `#[inline(never)]`,
`optimize(size)` function and its log line. The CI's N64 job prints the heap headroom; the PR
quotes it.
