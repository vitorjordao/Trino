//! Applying [`trino_core::CursorMode`] to a PC window (issue #221, item 4;
//! ADR 0080), and restoring it on focus loss or panic so the player is never
//! trapped without a cursor.

use trino_core::CursorMode;
use trino_platform_pc::PcPlatform;
use winit::window::{CursorGrabMode, Window};

/// The two operations a PC window exposes for cursor control, abstracted so
/// focus-loss and panic-recovery tests run without a display server.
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
            // Wayland and Windows may refuse `Locked`; fall back to `Confined`.
            self.set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.set_cursor_grab(CursorGrabMode::Confined))
                .is_ok()
        } else {
            self.set_cursor_grab(CursorGrabMode::None).is_ok()
        }
    }
}

/// Apply `mode` to `window` immediately.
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
            let _ = window.set_locked(true);
            window.set_visible(false);
        }
    }
}

/// Apply any pending cursor mode change from `platform` to `window`.
pub fn sync<W: CursorWindow + ?Sized>(platform: &mut PcPlatform, window: &W) {
    if let Some(mode) = platform.take_cursor_change() {
        apply(window, mode);
    }
}

/// Handle a window focus change right away: updates `platform`'s focus state
/// and immediately unlocks and shows the cursor when focus is lost.
pub fn on_focus<W: CursorWindow + ?Sized>(platform: &mut PcPlatform, window: &W, focused: bool) {
    platform.set_focused(focused);
    sync(platform, window);
}

/// RAII guard that unconditionally restores [`CursorMode::Normal`] on drop —
/// including when a game panics mid-frame and unwinds the stack.
pub struct CursorGuard<'a, W: CursorWindow + ?Sized> {
    window: &'a W,
}

impl<'a, W: CursorWindow + ?Sized> CursorGuard<'a, W> {
    pub fn new(window: &'a W) -> Self {
        CursorGuard { window }
    }
}

impl<W: CursorWindow + ?Sized> Drop for CursorGuard<'_, W> {
    fn drop(&mut self) {
        apply(self.window, CursorMode::Normal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use trino_core::{Caps, Platform};

    struct FakeWindow {
        visible: Cell<bool>,
        locked: Cell<bool>,
        calls: Cell<usize>,
    }

    impl FakeWindow {
        fn new() -> Self {
            FakeWindow {
                visible: Cell::new(true),
                locked: Cell::new(false),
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
            self.locked.set(locked);
            self.calls.set(self.calls.get() + 1);
            true
        }
    }

    #[test]
    fn show_hide_lock_and_restore_on_focus_loss() {
        let w = FakeWindow::new();
        let mut p = PcPlatform::new(&Caps::PC);
        assert_eq!(p.cursor(), CursorMode::Normal);

        // Hide cursor.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w);
        assert!(!w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Hidden);

        // Lock cursor.
        p.set_cursor(CursorMode::Locked);
        sync(&mut p, &w);
        assert!(!w.visible.get() && w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Locked);

        // Focus lost while locked: cursor immediately becomes visible and unlocked.
        on_focus(&mut p, &w, false);
        assert!(w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Normal);

        // Focus regained: stays Normal until the game asks to lock again.
        on_focus(&mut p, &w, true);
        assert!(w.visible.get() && !w.locked.get());
        assert_eq!(p.cursor(), CursorMode::Normal);

        // Hidden cursor shows while unfocused and hides again on focus return.
        p.set_cursor(CursorMode::Hidden);
        sync(&mut p, &w);
        assert!(!w.visible.get());
        on_focus(&mut p, &w, false);
        assert!(w.visible.get() && !w.locked.get());
        on_focus(&mut p, &w, true);
        assert!(!w.visible.get() && !w.locked.get());
    }

    #[test]
    fn panic_with_locked_cursor_restores_visible_and_unlocked() {
        let w = FakeWindow::new();
        let mut p = PcPlatform::new(&Caps::PC);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = CursorGuard::new(&w);
            p.set_cursor(CursorMode::Locked);
            sync(&mut p, &w);
            assert!(!w.visible.get() && w.locked.get());
            panic!("simulated game panic while cursor is locked");
        }));
        assert!(outcome.is_err(), "panic occurred");
        assert!(
            w.visible.get() && !w.locked.get(),
            "cursor must be visible and unlocked after panic unwind"
        );
    }

    #[test]
    fn console_profiles_are_no_ops() {
        for caps in [Caps::N64, Caps::N3DS] {
            assert!(!caps.cursor_control);
            let w = FakeWindow::new();
            let mut p = PcPlatform::new(&caps);
            p.set_cursor(CursorMode::Locked);
            sync(&mut p, &w);
            assert_eq!(p.cursor(), CursorMode::Normal);
            assert_eq!(w.calls.get(), 0);
        }
    }
}
