//! Applying [`trino_core::CursorMode`] to a PC window (issue #221, item 4;
//! ADR 0080), and restoring it on focus loss or panic so the player is never
//! trapped without a cursor.

use std::sync::Arc;

use trino_core::{CursorAction, CursorMode, LockAction, Platform};
use trino_platform_pc::{PcInput, PcPlatform};
use winit::window::{CursorGrabMode, Window};

/// The two operations a PC window exposes for cursor control, abstracted so
/// focus-loss, grab-refusal and drop/panic tests run without a display server.
pub trait CursorWindow {
    fn set_visible(&self, visible: bool);
    fn set_locked(&self, locked: bool) -> bool;
}

impl CursorWindow for Window {
    fn set_visible(&self, visible: bool) {
        self.set_cursor_visible(visible);
    }

    fn set_locked(&self, locked: bool) -> bool {
        if locked {
            // X11 refuses `Locked` and falls back to `Confined`; Wayland,
            // Windows and macOS accept `Locked` (macOS has no `Confined`).
            self.set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.set_cursor_grab(CursorGrabMode::Confined))
                .is_ok()
        } else {
            self.set_cursor_grab(CursorGrabMode::None).is_ok()
        }
    }
}

impl<W: CursorWindow + ?Sized> CursorWindow for Arc<W> {
    fn set_visible(&self, visible: bool) {
        (**self).set_visible(visible);
    }

    fn set_locked(&self, locked: bool) -> bool {
        (**self).set_locked(locked)
    }
}

/// Apply `mode` unconditionally to `window` (used on window exit / drop).
pub fn apply<W: CursorWindow + ?Sized>(window: &W, mode: CursorMode) {
    match mode {
        CursorMode::Normal => {
            let _ = window.set_locked(false);
            window.set_visible(true);
        }
        CursorMode::Hidden => {
            let _ = window.set_locked(false);
            window.set_visible(false);
        }
        CursorMode::Locked => {
            if window.set_locked(true) {
                window.set_visible(false);
            } else {
                window.set_visible(true);
            }
        }
    }
}

/// Apply one [`CursorAction`] to `window`, reporting synchronous lock grab
/// success or refusal back into `platform` so [`Platform::cursor`] tells the
/// truth and a refused grab never hides the cursor (B5).
fn apply_action<W: CursorWindow + ?Sized>(
    platform: &mut PcPlatform,
    window: &W,
    action: CursorAction,
) {
    match action.lock {
        LockAction::Keep => {
            window.set_visible(action.visible);
        }
        LockAction::Release => {
            let _ = window.set_locked(false);
            window.set_visible(action.visible);
        }
        LockAction::Acquire => {
            let acquired = window.set_locked(true);
            platform.on_cursor_lock_result(acquired);
            if !acquired {
                window.set_visible(true);
            }
        }
    }
}

/// Apply any pending cursor actions from `platform` to `window` and keep
/// `input`'s locked-motion mode (`DeviceEvent::MouseMotion`) synchronized.
pub fn sync<W: CursorWindow + ?Sized>(platform: &mut PcPlatform, window: &W, input: &mut PcInput) {
    if input.take_cursor_gesture() {
        platform.on_cursor_user_gesture();
    }
    // At most two iterations: `Acquire` -> `on_cursor_lock_result(true)` ->
    // `visible: false`.
    for _ in 0..4 {
        let Some(action) = platform.take_cursor_action() else {
            break;
        };
        apply_action(platform, window, action);
    }
    input.set_cursor_locked(platform.cursor() == CursorMode::Locked);
}

/// Handle a window focus change right away: updates `platform`'s focus state,
/// immediately unlocks and shows the cursor when focus is lost, and updates
/// `input`'s locked-motion mode.
pub fn on_focus<W: CursorWindow + ?Sized>(
    platform: &mut PcPlatform,
    window: &W,
    input: &mut PcInput,
    focused: bool,
) {
    platform.set_focused(focused);
    sync(platform, window, input);
}

/// Owned RAII guard held by [`GuardedWindow`] inside `Ctx` (in both
/// `trino-runner-pc` and `apps/pc`): unconditionally restores
/// [`CursorMode::Normal`] when dropped — both on normal exit and during panic
/// unwinding.
pub struct CursorRestore<W: CursorWindow> {
    window: W,
}

impl<W: CursorWindow> CursorRestore<W> {
    pub fn new(window: W) -> Self {
        CursorRestore { window }
    }
}

impl<W: CursorWindow> Drop for CursorRestore<W> {
    fn drop(&mut self) {
        apply(&self.window, CursorMode::Normal);
    }
}

/// Holds a host window together with its [`CursorRestore`] guard so `Ctx`
/// cannot hold a window without unconditionally restoring [`CursorMode::Normal`]
/// when `Ctx` drops (normal exit or panic unwind).
pub struct GuardedWindow<W: CursorWindow> {
    window: Arc<W>,
    _restore: CursorRestore<Arc<W>>,
}

impl<W: CursorWindow> GuardedWindow<W> {
    pub fn new(window: Arc<W>) -> Self {
        let restore = CursorRestore::new(window.clone());
        GuardedWindow {
            window,
            _restore: restore,
        }
    }
}

impl<W: CursorWindow> core::ops::Deref for GuardedWindow<W> {
    type Target = W;
    fn deref(&self) -> &W {
        &self.window
    }
}

impl<W: CursorWindow> AsRef<W> for GuardedWindow<W> {
    fn as_ref(&self) -> &W {
        &self.window
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use trino_core::Caps;

    struct FakeWindow {
        visible: Cell<bool>,
        locked: Cell<bool>,
        allow_lock: Cell<bool>,
        calls: Cell<usize>,
    }

    impl FakeWindow {
        fn new() -> Self {
            FakeWindow {
                visible: Cell::new(true),
                locked: Cell::new(false),
                allow_lock: Cell::new(true),
                calls: Cell::new(0),
            }
        }
    }

    impl CursorWindow for FakeWindow {
        fn set_visible(&self, visible: bool) {
            self.visible.set(visible);
            self.calls.set(self.calls.get() + 1);
        }

        fn set_locked(&self, locked: bool) -> bool {
            self.calls.set(self.calls.get() + 1);
            if locked && !self.allow_lock.get() {
                self.locked.set(false);
                return false;
            }
            self.locked.set(locked);
            true
        }
    }

    #[test]
    fn show_hide_lock_unlock_to_hidden_and_restore_on_focus_loss() {
        let w = FakeWindow::new();
        let mut p = PcPlatform::new(&Caps::PC);
        let mut input = PcInput::new();
        assert_eq!(p.cursor(), CursorMode::Normal);
        assert!(!input.is_cursor_locked());

        // Hide cursor.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Hidden);
        assert!(!input.is_cursor_locked());

        // Lock cursor.
        p.set_cursor(CursorMode::Locked);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get() && w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Locked);
        assert!(input.is_cursor_locked());

        // Locked -> Hidden MUST release the grab while staying invisible.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Hidden);
        assert!(!input.is_cursor_locked());

        // Re-lock, then lose focus: immediately visible, unlocked, Normal.
        p.set_cursor(CursorMode::Locked);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get() && w.locked.get());
        on_focus(&mut p, &w, &mut input, false);
        assert!(w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Normal);
        assert!(!input.is_cursor_locked());

        // Focus regained: stays Normal until the game asks to lock again.
        on_focus(&mut p, &w, &mut input, true);
        assert!(w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Normal);

        // Hidden cursor shows while unfocused and hides again on focus return.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get());
        on_focus(&mut p, &w, &mut input, false);
        assert!(w.visible.get() && !w.locked.get());
        on_focus(&mut p, &w, &mut input, true);
        assert!(!w.visible.get() && !w.locked.get());
    }

    #[test]
    fn refused_pc_lock_keeps_cursor_visible_and_reports_normal() {
        let w = FakeWindow::new();
        w.allow_lock.set(false);
        let mut p = PcPlatform::new(&Caps::PC);
        let mut input = PcInput::new();

        // Even starting from Hidden, a refused lock must restore visibility
        // rather than leaving an invisible unlocked cursor.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get());

        p.set_cursor(CursorMode::Locked);
        sync(&mut p, &w, &mut input);
        assert!(w.visible.get(), "refused lock must keep cursor visible");
        assert!(!w.locked.get(), "window must remain unlocked");
        assert_eq!(
            p.cursor(),
            CursorMode::Normal,
            "cursor() must report Normal when OS refuses grab"
        );
        assert!(!input.is_cursor_locked());

        // Without a new click, subsequent syncs do not spam set_locked.
        let calls_before = w.calls.get();
        w.allow_lock.set(true);
        sync(&mut p, &w, &mut input);
        assert_eq!(w.calls.get(), calls_before);
        assert_eq!(p.cursor(), CursorMode::Normal);

        // Next click retries the refused lock and succeeds (N5).
        input.handle_mouse_button(winit::event::MouseButton::Left, true);
        sync(&mut p, &w, &mut input);
        assert!(!w.visible.get() && w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Locked);
        assert!(input.is_cursor_locked());
    }

    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "GuardedWindow holds winit's Arc; the fake stays on this thread"
    )]
    #[test]
    fn context_cursor_restore_drops_cleanly_on_exit_and_panic() {
        let w = Arc::new(FakeWindow::new());
        let mut p = PcPlatform::new(&Caps::PC);
        let mut input = PcInput::new();

        // Normal scope drop (like `Ctx` dropping on exit).
        {
            let ctx_window = GuardedWindow::new(w.clone());
            p.set_cursor(CursorMode::Locked);
            sync(&mut p, ctx_window.as_ref(), &mut input);
            assert!(!w.visible.get() && w.locked.get());
        }
        assert!(
            w.visible.get() && !w.locked.get(),
            "normal drop of GuardedWindow must restore visible, unlocked cursor"
        );

        // Panic unwind (like a game panicking mid-frame while holding Ctx).
        let w2 = Arc::new(FakeWindow::new());
        let mut p2 = PcPlatform::new(&Caps::PC);
        let mut input2 = PcInput::new();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ctx_window = GuardedWindow::new(w2.clone());
            p2.set_cursor(CursorMode::Locked);
            sync(&mut p2, ctx_window.as_ref(), &mut input2);
            assert!(!w2.visible.get() && w2.locked.get());
            panic!("simulated game panic while cursor is locked");
        }));
        assert!(outcome.is_err(), "panic occurred");
        assert!(
            w2.visible.get() && !w2.locked.get(),
            "cursor must be visible and unlocked after panic unwind"
        );
    }

    #[test]
    fn console_profiles_are_no_ops() {
        for caps in [Caps::N64, Caps::N3DS] {
            assert!(!caps.cursor_control);
            let w = FakeWindow::new();
            let mut p = PcPlatform::new(&caps);
            let mut input = PcInput::new();
            p.set_cursor(CursorMode::Locked);
            sync(&mut p, &w, &mut input);
            assert_eq!(p.cursor(), CursorMode::Normal);
            assert!(!input.is_cursor_locked());
            assert_eq!(w.calls.get(), 0);
        }
    }
}
