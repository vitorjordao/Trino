# ADR 0080: mouse cursor control

Status: accepted (December 2026). Issue #221, item 4. Two defaulted `Platform` methods
(`set_cursor`, `cursor`), a `CursorMode` enum, a `Caps::cursor_control` flag, and a
shared pure `HostedCursor` state machine (`CursorAction`, `LockAction`). Zero changes to
console backends.

## Context

Games with a pause menu and 3D camera or aim control need the mouse cursor visible in
menus and hidden or locked to the window during play. `Platform` had no way to ask for
this, so neither the PC runner nor the Web host changed cursor visibility or lock state
under game control.

## Decision

### 1. Capability and API

- **`Caps::cursor_control: bool`**: `true` on `Caps::PC` and `Caps::WEB`; `false` on
  `Caps::N64` (`N64_EXPANDED`) and `Caps::N3DS` (`N3DS_NEW`), and on the PC's simulated
  console profiles.
- **`CursorMode`**: three well-defined states (`Normal`, `Hidden`, `Locked`). Using an
  enum instead of `(visible: bool, locked: bool)` rules out the invalid "visible + locked"
  combination, which browser Pointer Lock cannot represent.
- **`Platform::set_cursor(&mut self, mode: CursorMode)`** and **`Platform::cursor(&self) -> CursorMode`**:
  defaulted no-op and `CursorMode::Normal`. Because both have defaults, `GAME_API_VERSION`
  does not bump and console crates add zero code (only the `Platform` trait vtable gains
  the two defaulted entries).
- **Online netplay (`Neutral`):** rollback sessions run `Game::update_with` on `Neutral`,
  which does not forward `set_cursor` (just as it does not forward saves or URL opening).
  A game should restore `CursorMode::Normal` before entering an online session or manage
  cursor mode outside the rollback step.

### 2. Pure state machine (`HostedCursor`), focus loss and panic safety

A locked or hidden cursor must never trap the player or lie about lock state:

- **`HostedCursor` (`trino_core::cursor`)** is a pure state machine shared by `PcPlatform`
  and `WebPlatform`. It takes game requests (`set`), focus transitions (`set_focused`),
  OS/browser lock outcomes (`on_lock_acquired`, `on_lock_denied`,
  `on_pointer_lock_change`), user gestures (`on_user_gesture`) and `reset`, and emits
  concrete `CursorAction { visible, lock: LockAction::{Keep, Acquire, Release} }`
  commands.
  - **Truthful `effective()`**: returns `CursorMode::Normal` when unsupported or
    unfocused, `Hidden` when hidden and focused, and `Locked` **only** once the OS or
    browser has actually granted the lock (`os_locked == true`). While a lock request is
    pending or after refusal, `effective()` is `Normal` and `visible` stays `true`, so a
    refused lock never leaves an invisible unlocked cursor.
  - **Focus loss**: releases a `Locked` request back to `Normal` immediately so returning
    focus never unexpectedly re-traps the player. A `Hidden` request shows `Normal` while
    unfocused and hides again when focus returns.
  - **Refusal and retry**: `on_lock_denied()` keeps a `Locked` request armed while
    suppressing repeated `Acquire` attempts (so a game calling `set_cursor(Locked)` every
    frame does not spam requests); the next `on_user_gesture()` (click, key or touch)
    retries `Acquire`.
  - **Async browser races & external locks**: switching `Locked` -> `Hidden` emits
    `Release` with `visible: false`, and the later `pointerlockchange(false)` leaves
    `Hidden` intact. Switching `Locked` -> `Normal` (or losing focus) before a pending
    `requestPointerLock()` resolves remembers the cancelled in-flight request so the late
    `pointerlockchange(true)` emits an immediate `LockAction::Release`. Pointer locks
    acquired outside `Platform::set_cursor` (such as the Web page toolbar's Lock mouse
    button in `apps/web/index.html` or `WebHost::request_pointer_lock`) are left alone
    when the game never asked to lock.
- **PC (`trino_runner_pc::cursor`, `trino_platform_pc::input`, `apps/pc`):**
  - `WindowEvent::Focused(focused)` updates focus and restores `Normal` on the winit
    window immediately without waiting for the next redraw.
  - `CursorWindow::set_locked(true)` requests `CursorGrabMode::Locked`, falling back to
    `CursorGrabMode::Confined` on X11 (which refuses `Locked`); Wayland, Windows and
    macOS accept `Locked` (macOS has no `Confined`). Its boolean result is fed back via
    `PcPlatform::on_cursor_lock_result` so a refusal keeps the cursor visible and
    `cursor()` at `Normal`, retrying automatically on the next click or key press
    (`PcInput::take_cursor_gesture` -> `PcPlatform::on_cursor_user_gesture`).
  - **Locked mouse motion (`DeviceEvent::MouseMotion`):** while `CursorMode::Locked` is
    active, `PcInput` keeps `WindowEvent::CursorMoved` from moving the virtual pointer
    (preventing double-counting when an OS delivers both events) and advances a virtual
    pointer from `DeviceEvent::MouseMotion` deltas (OS-defined raw motion units, not
    guaranteed identical to physical window pixels across compositors), clamped to the
    window bounds and mapped via `PcRenderer::window_to_pointer`. Unlocking immediately
    restores `InputState::pointer` to the real OS cursor position so a click before the
    next mouse movement hits the right target. Because the virtual pointer clamps at the
    window/canvas edges and `InputState` does not yet carry an unclamped per-frame mouse
    delta, unbounded 360° free-look is deferred to issue #285 (extending `InputState`
    touches `GAME_API_VERSION`, `TREC` recordings, and `NetInput` packets).
  - **`GuardedWindow<Window>`** (pairing `Arc<Window>` with `CursorRestore<Arc<Window>>`)
    is the window field type of `Ctx` in both `trino-runner-pc` and `apps/pc`, so `Ctx`
    cannot hold a window without unconditionally restoring `CursorMode::Normal` on normal
    shutdown or panic unwinding (pinned by `ctx_window_is_guarded_against_cursor_trap`).
- **Web (`trino_platform_web`):**
  - `apply_cursor_action` applies `LockAction::{Keep, Acquire, Release}` and
    `canvas.style.cursor` (`""` or `"none"`). `requestPointerLock()` is called through
    `js_sys::Reflect` with a reusable Promise rejection handler, and `document` listens
    to both `pointerlockchange` and `pointerlockerror` without unconditionally clearing
    `canvas.style.cursor`.
  - `blur` and `visibilitychange` (hidden) restore the canvas cursor and exit Pointer
    Lock immediately; a late `pointerlockchange(true)` while unfocused exits immediately
    even while `requestAnimationFrame` is paused.
  - `install_panic_hook()` exits Pointer Lock and clears `canvas.style.cursor` before
    displaying the error overlay.

### 3. Consoles

Documented no-op: `Caps::{N64,N3DS}.cursor_control` is `false`, `set_cursor` does nothing,
and `cursor()` always returns `CursorMode::Normal`. No console code changes.
