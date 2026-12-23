# ADR 0063: Multi-touch — up to five fingers in `InputState`, ids that never repeat, one field in `TREC`

Status: accepted (December 2026). GitHub #199.

`InputState` had one pointer. A touch screen has several fingers, and a game with on-screen
controls needs two of them at once (move with one thumb, act with the other).

| | PC | Web | 3DS | N64 |
|---|---|---|---|---|
| fingers | 5 | 5 | 1 (the bottom screen) | none |
| `Platform::has_touch_screen` | once a finger has landed | `maxTouchPoints > 0` | yes | no |
| `Platform::is_mobile` | no | phone or tablet | no | no |

## Decisions

### What a game reads

- **`InputState::touches()`**: a slice of `Touch { id, position, phase, screen }`, oldest
  landing first. `position` is in the pixels of `screen`, the space of `pointer`, and is not
  clamped: a finger in the bars, or dragged off the picture, keeps a position outside it.
- **`id` is the engine's**, counted up from 1 for every landing. The system's own names repeat
  (a browser's `Touch.identifier` returns to 0), and a game would take a new finger for the old
  one.
- **Every finger is seen.** A finger begins in one frame (`Began`, where it landed) and ends in
  a later one (`Ended` or `Cancelled`), even when both events arrived between two polls. So a
  tap shorter than a frame reaches the game.
- **Five at most.** A sixth finger landing while five are down is never reported; it doesn't
  take anybody's place when one of them lifts.
- **The pointer stays what it was:** the oldest finger down is the pointer and holds
  `Primary`. `InputState::pointer_source()` says `Touch` then, and keeps saying it until the
  mouse moves or clicks, so the frame the finger lifts still reads `Touch`. A game that reads
  fingers ignores the pointer while the source is `Touch`.
- **Fingers that can't be followed are cancelled:** `touchcancel`, the window or page losing
  focus, a hidden page, a turned screen and a picture that changes size.
- **A press taken away is not a click.** When the pointer's finger is cancelled, or the focus
  is lost with a mouse button held, the buttons release in a frame where
  `InputState::pointer_cancelled()` is true. The engine's UI drops what was pressed; a game
  that clicks on release asks first. It is bit 7 of the pointer buttons' byte, so recordings,
  netplay and `merge` carry it with no format change.

### Focus

A window or page that loses the keyboard gets no releases (on Wayland a key held while
leaving the window stayed down until pressed again). So on losing focus the PC and the Web
let go of every key and mouse button and cancel every finger; pads keep reporting.
`Platform::focused()` (always true on the consoles) tells the game. It is the host's state,
not part of the recorded input: pause or mute on it, don't branch the simulation on it.

A loss is held until the game has read it: no frame runs while a page is hidden, and the
focus is often back before the next one. So every loss reads `false` for one frame at least.

A touch on the Web's canvas focuses it. The prevented tap would not, and a game embedded in
another page would read unfocused for good.

### Where it lives

- `trino_core::touch::TouchTracker` turns the system's events into frames. The PC, the Web and
  the 3DS use it, so the rules above are written once and tested on the host.
- The N64 stores no finger (`TOUCH_CAPACITY == 0`): its controller has no touch screen.
  `InputState` keeps its size there: the count and the pointer's source share one byte that
  was padding.

### The recording (`TREC`)

- One new bit in a player's field mask, `touches`: a byte (the count in bits 0..2, bit 7 = the
  pointer is a finger's), then per finger `id` (u32), `x` and `y` (f32 bits), `phase` and
  `screen` (u8).
- **No version bump.** The bit is written only when the fingers or the source change, so a
  recording without touches has the bytes it always had, and old recordings read. A build from
  before this ADR can't decode a frame that has the bit: its replay stops there, as at any
  broken frame, and its verdict covers only the frames before it.
- **A target that stores no finger refuses such a recording** ("refused at frame N") instead of
  replaying it with less input than the players gave.

### Netcode

`NetPad` and `NetInput` have no free room, and every peer (the local player included) feeds the
game the quantized input. So **a netplayed game reads no touches anywhere**; a finger still
reaches it as the pointer (`[net] pointer`), with the source `Mouse`. Sending fingers would
change the wire format and is left for when a game needs it.

### Game API

`InputState` crosses the hot-reload boundary, so `GAME_API_VERSION` is 6.

## Not done

- Gestures (pinch, swipe) and on-screen controls: a game, or a later module, builds them from
  `touches()`.
- Pressure and contact size.
- A PC with a touch screen was not available: the `winit` path is proven with synthetic
  events. winit does not say whether a touch screen exists, so the PC only knows after the
  first finger.
