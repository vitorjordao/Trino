//! Mouse cursor visibility and lock control (issue #221, item 4; ADR 0080).
//!
//! A menu wants the system cursor visible; gameplay may hide it or lock it to
//! the window (Pointer Lock on the Web). Consoles have no mouse cursor
//! (`Caps::cursor_control == false`), so [`crate::Platform::set_cursor`] is a
//! documented no-op there and [`crate::Platform::cursor`] stays
//! [`CursorMode::Normal`].
//!
//! [`HostedCursor`] is a pure state machine shared by the PC and Web backends:
//! it consumes game requests, focus changes, OS/browser lock outcomes and user
//! gestures, and emits explicit [`CursorAction`] commands (`visible` plus
//! [`LockAction`]). [`HostedCursor::effective`] always tells the truth: it
//! reports [`CursorMode::Locked`] only once the host has actually acquired the
//! lock, and never leaves the cursor hidden and unlocked when a lock request
//! fails or is still awaiting a browser user gesture.

/// How the host displays and constrains the mouse cursor
/// ([`crate::Platform::set_cursor`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum CursorMode {
    /// System cursor visible and free to leave the window (the default).
    #[default]
    Normal,
    /// Cursor hidden while over the window/canvas, but free to leave it.
    Hidden,
    /// Cursor hidden and locked to the window/canvas (Pointer Lock on the
    /// Web). Moves a virtual pointer clamped to the window/canvas edges;
    /// unbounded 360° free-look requires an unclamped per-frame pointer delta
    /// (tracked in issue #285). Released automatically on focus loss or panic.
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

/// Lock transition emitted by [`HostedCursor::take_action`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LockAction {
    /// Leave the OS/browser lock state unchanged.
    Keep,
    /// Ask the OS/browser to acquire pointer lock.
    Acquire,
    /// Ask the OS/browser to release pointer lock.
    Release,
}

/// Concrete host operation emitted by [`HostedCursor::take_action`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct CursorAction {
    /// Whether the system/canvas cursor should be visible.
    pub visible: bool,
    /// Whether to acquire, release, or leave pointer lock unchanged.
    pub lock: LockAction,
}

/// Host-side cursor state machine shared by the PC and the Web.
///
/// Tracks whether the target supports cursor control, what the game last asked
/// for, whether the window/page has focus, whether the OS/browser currently
/// holds the pointer lock, whether a lock request is in flight or awaiting a
/// user gesture after refusal, and what visibility was last applied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HostedCursor {
    supported: bool,
    requested: CursorMode,
    focused: bool,
    os_locked: bool,
    lock_requested: bool,
    /// A game-initiated `Acquire` was cancelled before the browser settled it
    /// (e.g. `Locked` -> `Normal` or blur in flight): if `pointerlockchange(true)`
    /// arrives late, release it; otherwise leave external locks (like the page
    /// toolbar's Lock mouse button) untouched.
    cancel_pending_lock: bool,
    awaiting_gesture: bool,
    applied_visible: bool,
}

impl HostedCursor {
    /// Start visible and unlocked, with focus assumed until the host says
    /// otherwise.
    pub const fn new(supported: bool) -> Self {
        HostedCursor {
            supported,
            requested: CursorMode::Normal,
            focused: true,
            os_locked: false,
            lock_requested: false,
            cancel_pending_lock: false,
            awaiting_gesture: false,
            applied_visible: true,
        }
    }

    /// Whether this target supports cursor control (`Caps::cursor_control`).
    pub const fn is_supported(&self) -> bool {
        self.supported
    }

    /// Record what the game asked for (no-op when unsupported or unchanged).
    ///
    /// Repeating the same mode while a denied `Locked` request is waiting for
    /// a user gesture does not clear that wait, so a game that calls
    /// `set_cursor(Locked)` every frame does not spam lock requests.
    pub fn set(&mut self, mode: CursorMode) {
        if !self.supported || self.requested == mode {
            return;
        }
        self.requested = mode;
        self.awaiting_gesture = false;
        if mode == CursorMode::Locked {
            self.cancel_pending_lock = false;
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
            self.awaiting_gesture = false;
        }
    }

    /// The OS or browser granted pointer lock (synchronous `true` from winit's
    /// grab on PC, or `pointerlockchange` with the canvas locked on the Web).
    pub fn on_lock_acquired(&mut self) {
        if !self.supported {
            return;
        }
        self.os_locked = true;
        self.lock_requested = false;
        self.cancel_pending_lock = false;
        self.awaiting_gesture = false;
    }

    /// The OS or browser refused pointer lock (synchronous `false` from
    /// winit's grab on PC, or `pointerlockerror` / rejected Promise on the
    /// Web). Keeps a `Locked` request armed so [`on_user_gesture`](Self::on_user_gesture)
    /// can retry on the next click or key, while [`effective`](Self::effective)
    /// truthfully reports [`CursorMode::Normal`] and keeps the cursor visible.
    pub fn on_lock_denied(&mut self) {
        if !self.supported {
            return;
        }
        self.os_locked = false;
        self.lock_requested = false;
        self.cancel_pending_lock = false;
        self.awaiting_gesture = self.requested == CursorMode::Locked;
    }

    /// The browser reported `pointerlockchange` (`locked == true` when locked
    /// to the canvas, `false` when unlocked).
    ///
    /// - `true`: if the lock came from the game (active `Locked` request or a
    ///   cancelled in-flight `Acquire`), marks it acquired so a cancelled
    ///   request immediately emits [`LockAction::Release`] on the next
    ///   [`take_action`](Self::take_action). External locks requested outside
    ///   `Platform::set_cursor` (such as the Web page toolbar button or
    ///   `WebHost::request_pointer_lock`) are left alone.
    /// - `false` while the lock was held for `Locked` (e.g. player pressed
    ///   Escape): resets the request to [`CursorMode::Normal`].
    /// - `false` after our own `Locked` -> `Hidden` or `Normal` release:
    ///   leaves `requested` untouched so `Hidden` stays hidden.
    /// - `false` while a lock request was still in flight without ever being
    ///   acquired: treated as a denial so the next user gesture retries.
    pub fn on_pointer_lock_change(&mut self, locked: bool) {
        if !self.supported {
            return;
        }
        if locked {
            if self.lock_requested
                || self.cancel_pending_lock
                || self.requested == CursorMode::Locked
            {
                self.on_lock_acquired();
            }
        } else if self.os_locked {
            self.os_locked = false;
            self.lock_requested = false;
            self.cancel_pending_lock = false;
            self.awaiting_gesture = false;
            if self.requested == CursorMode::Locked {
                self.requested = CursorMode::Normal;
            }
        } else if self.lock_requested && self.requested == CursorMode::Locked {
            self.on_lock_denied();
        } else {
            self.cancel_pending_lock = false;
        }
    }

    /// A click, key press or touch happened: if a `Locked` request was refused
    /// for lacking a user gesture, re-arm it so the next
    /// [`take_action`](Self::take_action) retries [`LockAction::Acquire`].
    pub fn on_user_gesture(&mut self) {
        if self.supported && self.focused && self.requested == CursorMode::Locked && !self.os_locked
        {
            self.awaiting_gesture = false;
        }
    }

    /// Force the cursor back to [`CursorMode::Normal`] (shutdown / panic).
    pub fn reset(&mut self) -> Option<CursorAction> {
        self.requested = CursorMode::Normal;
        self.awaiting_gesture = false;
        self.take_action()
    }

    /// The mode currently in effect:
    /// - [`CursorMode::Normal`] when unsupported or unfocused;
    /// - [`CursorMode::Hidden`] when `Hidden` is requested and focused;
    /// - [`CursorMode::Locked`] only when `Locked` is requested, focused, and
    ///   the OS/browser actually holds the lock (otherwise [`CursorMode::Normal`]).
    pub const fn effective(&self) -> CursorMode {
        if !self.supported || !self.focused {
            return CursorMode::Normal;
        }
        match self.requested {
            CursorMode::Normal => CursorMode::Normal,
            CursorMode::Hidden => CursorMode::Hidden,
            CursorMode::Locked => {
                if self.os_locked {
                    CursorMode::Locked
                } else {
                    CursorMode::Normal
                }
            }
        }
    }

    /// Compute the next concrete [`CursorAction`] to apply to the OS window or
    /// browser canvas, or `None` when the host already matches the state.
    pub fn take_action(&mut self) -> Option<CursorAction> {
        if !self.supported {
            return None;
        }
        let wants_lock = self.focused && self.requested == CursorMode::Locked;
        let lock = if wants_lock {
            if !self.os_locked && !self.lock_requested && !self.awaiting_gesture {
                self.lock_requested = true;
                LockAction::Acquire
            } else {
                LockAction::Keep
            }
        } else if self.os_locked || self.lock_requested {
            if self.lock_requested && !self.os_locked {
                self.cancel_pending_lock = true;
            }
            self.os_locked = false;
            self.lock_requested = false;
            LockAction::Release
        } else {
            LockAction::Keep
        };

        // Visible whenever `effective()` is `Normal` (including while a
        // `Locked` request is still pending or denied, so a refused lock never
        // leaves an invisible unlocked cursor).
        let visible = self.effective() == CursorMode::Normal;
        let vis_changed = visible != self.applied_visible;
        if lock == LockAction::Keep && !vis_changed {
            return None;
        }
        self.applied_visible = visible;
        Some(CursorAction { visible, lock })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Ev {
        Set(CursorMode),
        Focus(bool),
        LockAcquired,
        LockDenied,
        Plc(bool),
        Gesture,
        Reset,
    }

    struct Step {
        ev: Ev,
        action: Option<CursorAction>,
        effective: CursorMode,
    }

    fn run_table(name: &str, steps: &[Step]) {
        let mut c = HostedCursor::new(true);
        for (i, s) in steps.iter().enumerate() {
            let act = match s.ev {
                Ev::Set(m) => {
                    c.set(m);
                    c.take_action()
                }
                Ev::Focus(f) => {
                    c.set_focused(f);
                    c.take_action()
                }
                Ev::LockAcquired => {
                    c.on_lock_acquired();
                    c.take_action()
                }
                Ev::LockDenied => {
                    c.on_lock_denied();
                    c.take_action()
                }
                Ev::Plc(locked) => {
                    c.on_pointer_lock_change(locked);
                    c.take_action()
                }
                Ev::Gesture => {
                    c.on_user_gesture();
                    c.take_action()
                }
                Ev::Reset => c.reset(),
            };
            assert_eq!(
                act, s.action,
                "{name} step {i} ({:?}): unexpected action",
                s.ev
            );
            assert_eq!(
                c.effective(),
                s.effective,
                "{name} step {i} ({:?}): unexpected effective mode",
                s.ev
            );
        }
    }

    const fn act(visible: bool, lock: LockAction) -> Option<CursorAction> {
        Some(CursorAction { visible, lock })
    }

    #[test]
    fn unsupported_target_is_always_normal() {
        let mut c = HostedCursor::new(false);
        assert!(!c.is_supported());
        c.set(CursorMode::Hidden);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_action(), None);
        c.set(CursorMode::Locked);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_action(), None);
        c.on_pointer_lock_change(true);
        assert_eq!(c.effective(), CursorMode::Normal);
        assert_eq!(c.take_action(), None);
    }

    #[test]
    fn b1_locked_to_hidden_stays_hidden_after_late_pointerlockchange_false() {
        run_table(
            "B1 Locked->Hidden",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(true),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Locked,
                },
                Step {
                    ev: Ev::Set(CursorMode::Hidden),
                    action: act(false, LockAction::Release),
                    effective: CursorMode::Hidden,
                },
                // Trailing pointerlockchange(false) arrives 600 ms later:
                // must NOT restore Normal or flip visibility back to true.
                Step {
                    ev: Ev::Plc(false),
                    action: None,
                    effective: CursorMode::Hidden,
                },
                // And returning to Normal later restores visibility cleanly.
                Step {
                    ev: Ev::Set(CursorMode::Normal),
                    action: act(true, LockAction::Keep),
                    effective: CursorMode::Normal,
                },
            ],
        );
    }

    #[test]
    fn b2_denied_lock_stays_visible_truthful_and_retries_on_user_gesture() {
        run_table(
            "B2 denied lock + gesture retry",
            &[
                // Start from Hidden so we also prove denial never leaves the
                // cursor stuck invisible.
                Step {
                    ev: Ev::Set(CursorMode::Hidden),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Hidden,
                },
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::LockDenied,
                    action: None,
                    effective: CursorMode::Normal,
                },
                // Repeating set(Locked) every frame does not spam Acquire or
                // hide the cursor while waiting for a gesture.
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: None,
                    effective: CursorMode::Normal,
                },
                // Next click or key re-arms Acquire.
                Step {
                    ev: Ev::Gesture,
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                // This time the browser grants Pointer Lock.
                Step {
                    ev: Ev::Plc(true),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Locked,
                },
            ],
        );
    }

    #[test]
    fn b4_locked_then_normal_releases_even_when_lock_resolves_late() {
        // Case 1: Locked then Normal in the same frame — never emits Acquire.
        let mut c = HostedCursor::new(true);
        c.set(CursorMode::Locked);
        c.set(CursorMode::Normal);
        assert_eq!(c.take_action(), None);
        assert_eq!(c.effective(), CursorMode::Normal);

        // Case 2: Locked emitted Acquire, then game switches to Normal (or
        // loses focus) before the browser resolves the pending promise.
        run_table(
            "B4 late promise after Normal",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Set(CursorMode::Normal),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                // Pending requestPointerLock() resolves late: must Release at once.
                Step {
                    ev: Ev::Plc(true),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(false),
                    action: None,
                    effective: CursorMode::Normal,
                },
            ],
        );

        run_table(
            "B4 late promise after blur",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Focus(false),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(true),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Focus(true),
                    action: None,
                    effective: CursorMode::Normal,
                },
            ],
        );
    }

    #[test]
    fn focus_loss_releases_locked_cursor_and_shows_hidden_one() {
        run_table(
            "focus loss",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::LockAcquired,
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Locked,
                },
                // Focus lost while locked: unlocks and shows immediately, and
                // stays Normal when focus returns.
                Step {
                    ev: Ev::Focus(false),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Focus(true),
                    action: None,
                    effective: CursorMode::Normal,
                },
                // Hidden shows while unfocused and hides again on focus return.
                Step {
                    ev: Ev::Set(CursorMode::Hidden),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Hidden,
                },
                Step {
                    ev: Ev::Focus(false),
                    action: act(true, LockAction::Keep),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Focus(true),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Hidden,
                },
            ],
        );
    }

    #[test]
    fn escape_exit_and_reset_return_to_normal() {
        run_table(
            "Escape exit and reset",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(true),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Locked,
                },
                // Player presses Escape: lock lost externally -> Normal + visible.
                Step {
                    ev: Ev::Plc(false),
                    action: act(true, LockAction::Keep),
                    effective: CursorMode::Normal,
                },
                // A subsequent click does NOT re-lock because Escape returned
                // the requested mode to Normal.
                Step {
                    ev: Ev::Gesture,
                    action: None,
                    effective: CursorMode::Normal,
                },
                // Reset from Hidden restores visibility.
                Step {
                    ev: Ev::Set(CursorMode::Hidden),
                    action: act(false, LockAction::Keep),
                    effective: CursorMode::Hidden,
                },
                Step {
                    ev: Ev::Reset,
                    action: act(true, LockAction::Keep),
                    effective: CursorMode::Normal,
                },
            ],
        );
    }

    #[test]
    fn n3_external_lock_is_not_released_when_game_is_normal() {
        // Page toolbar's "Lock mouse" button (apps/web/index.html) or
        // WebHost::request_pointer_lock locks directly while the game stays in
        // Normal without ever calling set_cursor: must NOT emit Release.
        run_table(
            "N3 external lock in Normal",
            &[
                Step {
                    ev: Ev::Plc(true),
                    action: None,
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(false),
                    action: None,
                    effective: CursorMode::Normal,
                },
            ],
        );

        // Even after a game-initiated Locked->Normal settles via denial, a
        // later external lock from the page button must still be left alone.
        run_table(
            "N3 external lock after settled game cancel",
            &[
                Step {
                    ev: Ev::Set(CursorMode::Locked),
                    action: act(true, LockAction::Acquire),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Set(CursorMode::Normal),
                    action: act(true, LockAction::Release),
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::LockDenied,
                    action: None,
                    effective: CursorMode::Normal,
                },
                Step {
                    ev: Ev::Plc(true),
                    action: None,
                    effective: CursorMode::Normal,
                },
            ],
        );
    }
}
