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
replay never makes it.

### The PC: once, for three seconds at most

- **Where.** In winit's `exiting`, the one place every end of the loop passes: the close
  button, `request_quit`, macOS's Quit menu. Not after a smoke run, a replay or a bot's run:
  nobody closed those, and they must not write the player's save. A process killed from
  outside gets no call.
- **Order.** The recording and the pipeline cache are written first, so a game that hangs
  loses nothing the host holds. After the call the host stores what the game changed in it
  (volumes, accessibility, achievements).
- **The limit is 3 s** (`trino_runner_pc::closing::LIMIT`). The call runs on the main thread,
  where the game lives, and nothing in Rust can interrupt it. So another thread waits, and past
  the limit it says so on stderr (`TRINO_CLOSING:`) and ends the process with code 70; if the C
  library's exit handlers wait for the thread that hangs, `abort` follows a second later. Why 3:
  a save takes milliseconds, a disk that sleeps may take a second or two, and Windows calls a
  window that answers nothing for 5 s hung. A save cut in the middle is what the A/B slots are
  for: the one before it still loads. The limit is not a setting; a game that needs longer
  should save while it runs.

### The Web: best effort, and maybe not the last

`visibilitychange` to hidden, and `pagehide`. The first is the last thing a phone's browser
reliably says; the second covers a page left for another address. A closed tab says both, so the
game hears each disappearance once: again only when frames ran in between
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

## Not done

The other three items of issue #221: the real save capacity, damaged saves kept aside, the
cursor.
