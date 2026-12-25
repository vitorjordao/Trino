# ADR 0072: the game's last call before it ends

Status: accepted (December 2026). Issue #221, item 1. A defaulted `Game` method and one more
hot-reload export (`trino_game_closing`, `GAME_API_VERSION` 7).

## Context

The PC's hosts answered the close button by leaving the loop. Whatever changed since the last
`save_write` was lost, and `request_quit` ended the same way. A browser says a page is going
only through events the game never saw.

## Decision

`Game::closing(&mut self, platform: &mut dyn Platform)`, a no-op by default. The game writes
its save there. It has no `dt`, input or audio: it is not an update, it is not recorded, and a
replay never makes it. A host may go on after it (the Web), in the middle of a recording, so
it must not change anything that enters `state_hash`: the recording would diverge.

### Only a game that has updated, on the player's own platform

A game gets the `Platform` only in `update_with`, so it reads its save on its first update.
Before that its state is the empty one, and a last call would write it over the player's
progress: a window closed while it loads, a tab opened in the background and closed unseen.
So no host makes the call before the first update.

Online play is the same case at any time: the session updates the game on `Neutral`, which
has no save, so the state never held the player's. Those updates don't count, and a game that
played online only is not told.

`trino_runner_pc::closing::due(updates, smoke, replay)` is the PC's rule, window or not. The
count is the host's, so a hot reload doesn't reset it. On the Web
`trino_platform_web::closing::HideCalls` holds the count.

### The PC: once, for three seconds at most

- **Where.** In winit's `exiting`, the one place every end of the loop passes: the close
  button, `request_quit`, macOS's Quit menu. Not after a smoke run, a replay or a bot's run:
  nobody closed those, and they must not write the player's save. A process killed from
  outside gets no call. A headless run (`TRINO_HEADLESS=1`) makes it at its end, after its
  outputs are written, unless it is a replay: it keeps no save to protect.
- **Order.** The recording and the pipeline cache are written first, so a game that hangs
  loses nothing the host holds. After the call the host stores what the game changed in it
  (volumes, accessibility, achievements).
- **The limit is 3 s** (`trino_runner_pc::closing::LIMIT`). The call runs on the main thread,
  where the game lives, and nothing in Rust can interrupt it. So another thread waits, and past
  the limit it says so on stderr (`TRINO_CLOSING:`) and ends the process with code 70. The
  hanging thread may hold stderr, or what the C library's exit handlers wait for, so the
  thread that calls `abort` a second later starts before either. Why 3:
  a save takes milliseconds, a disk that sleeps may take a second or two, and Windows calls a
  window that answers nothing for 5 s hung. A save cut in the middle is what the A/B slots are
  for: the one before it still loads. The limit is not a setting; a game that needs longer
  should save while it runs.

### The Web: best effort, and maybe not the last

`visibilitychange` to hidden, and `pagehide`. The first is the last thing a phone's browser
reliably says; the second covers a page left for another address. A closed tab says both, so the
game hears each disappearance once: again only when it updated in between
(`trino_platform_web::closing::HideCalls`).

The browser doesn't tell a tab that closes from one that comes back. So **the game may go on
after the call**, and saves there without taking anything down. `save_write` is synchronous
(`localStorage`) and finishes; a request or a promise may not. There is no time limit of ours:
the page has one thread, so nothing could watch it. A game that hangs there is the browser's
to end, as in any frame, and closing the tab does it.

### The consoles: never

Nobody tells an N64 it is being switched off. The 3DS could hear HOME, but its loop has no exit
path yet (ADR 0060 §2). A game that saves only here saves nothing there: `closing` is for the
last seconds, not instead of saving at checkpoints. No console code changes; the default is one
empty function in the vtable.

## Updating a game or a host

A game needs no change: the method has a default. `GAME_API_VERSION` is 7, so restart a
hot-reload session: a dylib and a host of different versions stop with a message that says so.
**A host of your own** changes, and nothing warns when it doesn't (the game is just never
told):

- **with hot reload:** declare `trino_game_closing` beside the other `trino_game_*` functions
  and forward `Game::closing` to it in the wrapper, after checking the version, since the dylib
  may have been swapped after the last update (`apps/pc/src/main.rs`, `HotGame`);
- **with its own PC loop:** call `Game::closing` in `ApplicationHandler::exiting`, through
  `closing::due` and `closing::last_call`;
- **with its own Web frame** (`trino_platform_web::run` instead of `run_game`): register the
  call with `WebHost::on_closing` before `run`, unless the page plays a smoke run or a replay,
  and call `WebHost::note_update` after each update of the game. Without the second the page
  counts as one that never played.

## Not done

The other three items of issue #221: the real save capacity, damaged saves kept aside, the
cursor.
