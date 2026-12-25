# ADR 0080: mouse cursor control

Status: accepted (December 2026). Issue #221, item 4. Two defaulted `Platform` methods
(`set_cursor`, `cursor`), a `CursorMode` enum, a `Caps::cursor_control` flag, and a
shared `HostedCursor` state machine. Zero changes to console backends.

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
  does not bump and console crates add zero code.

### 2. Focus loss and panic safety

A locked or hidden cursor must never trap the player:

- **`HostedCursor` (`trino_core::cursor`)** holds the state machine shared by `PcPlatform`
  and `WebPlatform`.
  - When unsupported (`!caps.cursor_control`) or unfocused (`!focused`), `effective()` is
    always `CursorMode::Normal`.
  - Losing focus releases a `Locked` request back to `Normal`, so returning focus does not
    unexpectedly re-trap the player (matching the browser's Pointer Lock rule, which
    requires a fresh user gesture anyway). A `Hidden` request shows `Normal` while
    unfocused and hides again when focus returns.
  - `on_lock_lost()` handles an external Pointer Lock exit (Escape on the Web) by resetting
    `Locked` to `Normal`.
- **PC (`trino_runner_pc::cursor`, `apps/pc`):**
  - `WindowEvent::Focused(focused)` updates focus and applies `Normal` to the winit window
    immediately without waiting for the next redraw.
  - `CursorWindow::set_locked(true)` requests `CursorGrabMode::Locked` with fallback to
    `CursorGrabMode::Confined` on platforms where `Locked` is unsupported.
  - `Drop for Ctx` (and `CursorGuard` RAII) unconditionally restores `CursorMode::Normal`
    both on normal exit and during panic unwinding.
- **Web (`trino_platform_web`):**
  - `Normal`: `document.exitPointerLock()` + `canvas.style.cursor = ""`.
  - `Hidden`: `document.exitPointerLock()` + `canvas.style.cursor = "none"`.
  - `Locked`: `canvas.style.cursor = "none"` + `canvas.requestPointerLock()`.
  - `blur` and `visibilitychange` (hidden) listeners restore the canvas cursor and exit
    Pointer Lock immediately; `pointerlockchange` notifies `on_lock_lost()` when the
    browser leaves Pointer Lock (e.g. Escape).
  - `install_panic_hook()` exits Pointer Lock and clears `canvas.style.cursor` before
    displaying the error overlay.

### 3. Consoles

Documented no-op: `Caps::{N64,N3DS}.cursor_control` is `false`, `set_cursor` does nothing,
and `cursor()` always returns `CursorMode::Normal`. No console code changes.
