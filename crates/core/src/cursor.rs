//! Mouse cursor visibility and lock control (issue #221, item 4; ADR 0080).
//!
//! A menu wants the system cursor visible; gameplay may hide it or lock it to
//! the window (Pointer Lock on the Web). Consoles have no mouse cursor
//! (`Caps::cursor_control == false`), so [`crate::Platform::set_cursor`] is a
//! documented no-op there and [`crate::Platform::cursor`] stays
//! [`CursorMode::Normal`].
//!
//! [`HostedCursor`] holds the state shared by the PC and Web backends:
//! whenever focus is lost, the effective mode immediately falls back to
//! [`CursorMode::Normal`] and any [`CursorMode::Locked`] request is released
//! so the player is never trapped.

/// How the host displays and constrains the mouse cursor
/// ([`crate::Platform::set_cursor`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum CursorMode {
    /// System cursor visible and free to leave the window (the default).
    #[default]
    Normal,
    /// Cursor hidden while over the window/canvas, but free to leave it.
    Hidden,
    /// Cursor hidden and locked to the window/canvas (3D look / aim; Pointer
    /// Lock on the Web). Released automatically on focus loss or panic.
    Locked,
}

impl CursorMode {
    /// Short name for logs and browser harness info (`normal` / `hidden` /
    /// `locked`).
    pub const fn label(self) -> &'static str {
        match self {
            CursorMode::Normal => "normal",
            CursorMode::Hidden => "hidden",
            CursorMode::Locked => "locked",
        }
    }
}

/// Host-side cursor state machine shared by the PC and the Web.
///
/// Tracks whether the target supports cursor control, what the game last asked
/// for, whether the window/page has focus, and what was last applied to the
/// OS window or browser canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HostedCursor {
    supported: bool,
    requested: CursorMode,
    focused: bool,
    applied: CursorMode,
}

impl HostedCursor {
    /// Start visible and unlocked, with focus assumed until the host says
    /// otherwise.
    pub const fn new(supported: bool) -> Self {
        HostedCursor {
            supported,
            requested: CursorMode::Normal,
            focused: true,
            applied: CursorMode::Normal,
        }
    }

    /// Whether this target supports cursor control (`Caps::cursor_control`).
    pub const fn is_supported(&self) -> bool {
        self.supported
    }

    /// Record what the game asked for (no-op when unsupported).
    pub fn set(&mut self, mode: CursorMode) {
        if self.supported {
            self.requested = mode;
        }
    }

    /// Update whether the window/page has focus. Losing focus immediately
    /// releases a [`CursorMode::Locked`] request back to [`CursorMode::Normal`]
    /// so returning focus never re-traps the player unexpectedly (matching the
    /// browser's Pointer Lock rule). A [`CursorMode::Hidden`] request stays
    /// remembered while showing [`CursorMode::Normal`] until focus returns.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if !focused && self.requested == CursorMode::Locked {
            self.requested = CursorMode::Normal;
        }
    }

    /// The OS or browser released the lock on its own (for example Escape or
    /// `pointerlockchange` on the Web).
    pub fn on_lock_lost(&mut self) {
        if self.requested == CursorMode::Locked {
            self.requested = CursorMode::Normal;
        }
        if self.applied == CursorMode::Locked {
            self.applied = CursorMode::Normal;
        }
    }

    /// Force the cursor back to [`CursorMode::Normal`] (shutdown / panic).
    pub fn reset(&mut self) -> Option<CursorMode> {
        self.requested = CursorMode::Normal;
        self.take_change()
    }

    /// The mode currently in effect: always [`CursorMode::Normal`] when
    /// unsupported or unfocused.
    pub const fn effective(&self) -> CursorMode {
        if !self.supported || !self.focused {
            CursorMode::Normal
        } else {
            self.requested
        }
    }

    /// Returns the new mode to apply to the OS window / browser canvas when
    /// [`effective`](Self::effective) differs from what was last applied.
    pub fn take_change(&mut self) -> Option<CursorMode> {
        let want = self.effective();
        if want != self.applied {
            self.applied = want;
            Some(want)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_target_is_always_normal() {
        let mut c = HostedCursor::new(false);
        assert!(!c.is_supported());
        c.set(CursorMode::Hidden);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), None);
        c.set(CursorMode::Locked);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), None);
    }

    #[test]
    fn focus_loss_releases_locked_cursor_and_shows_hidden_one() {
        let mut c = HostedCursor::new(true);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), None);

        // Lock cursor during play.
        c.set(CursorMode::Locked);
        assert_eq!(c.effective(), CursorMode::Locked);
        assert_eq!(c.take_change(), Some(CursorMode::Locked));
        assert_eq!(c.take_change(), None);

        // Focus lost: cursor must become Normal immediately and stay Normal on
        // return until the game explicitly locks again.
        c.set_focused(false);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), Some(CursorMode::Normal));
        c.set_focused(true);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), None);

        // Hidden cursor shows while unfocused and hides again on return.
        c.set(CursorMode::Hidden);
        assert_eq!(c.take_change(), Some(CursorMode::Hidden));
        c.set_focused(false);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), Some(CursorMode::Normal));
        c.set_focused(true);
        assert_eq!(c.effective(), CursorMode::Hidden);
        assert_eq!(c.take_change(), Some(CursorMode::Hidden));
    }

    #[test]
    fn browser_lock_exit_and_reset_return_to_normal() {
        let mut c = HostedCursor::new(true);
        c.set(CursorMode::Locked);
        assert_eq!(c.take_change(), Some(CursorMode::Locked));
        c.on_lock_lost();
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_change(), None);

        c.set(CursorMode::Hidden);
        assert_eq!(c.take_change(), Some(CursorMode::Hidden));
        assert_eq!(c.reset(), Some(CursorMode::Normal));
        assert_eq!(c.effective(), CursorMode::Normal);
    }
}
