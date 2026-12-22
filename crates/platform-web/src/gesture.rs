//! The rule behind [`Platform::open_url`](trino_core::Platform::open_url) in
//! a browser (issue #200): a page may open a tab only while the player's
//! click, key press or tap is still fresh. Browsers keep that "transient
//! user activation" for a second (Safari) to five (Chrome, Firefox) and spend
//! it on the first window that opens, so the game has to ask in the update
//! that sees the press.
//!
//! [`GestureWindow`] is that rule on the page's clock, with no browser in it:
//! the host notes each gesture's time ([`note`](GestureWindow::note)) and
//! `open_url` asks [`active`](GestureWindow::active). It uses the strictest
//! browser's second, so a request it lets through is one every browser
//! accepts; the browser still has the last word (`window.open` returns
//! nothing when it refuses).

/// How long a gesture stays fresh, in microseconds: Safari's second.
pub const GESTURE_WINDOW_US: u64 = 1_000_000;

/// The page's last user gesture, on the page clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GestureWindow {
    /// The gesture a request may spend (`None`: none, or spent).
    last: Option<u64>,
    /// The newest gesture the host ever reported, so a gesture already
    /// spent (or [`forget`](Self::forget)-ten) isn't counted twice when the
    /// host reports it again.
    seen: u64,
}

impl GestureWindow {
    pub const fn new() -> GestureWindow {
        GestureWindow {
            last: None,
            seen: 0,
        }
    }

    /// The host's latest gesture time (`None`: none yet). Only a gesture
    /// newer than every one reported before counts, so calling this every
    /// frame with the same time is harmless.
    pub fn note(&mut self, gesture_at_us: Option<u64>) {
        if let Some(t) = gesture_at_us
            && t > self.seen
        {
            self.seen = t;
            self.last = Some(t);
        }
    }

    /// A tab may open at `now_us`: a gesture, at most
    /// [`GESTURE_WINDOW_US`] ago (a time ahead of the clock is "just now").
    pub fn active(&self, now_us: u64) -> bool {
        self.last
            .is_some_and(|t| now_us.saturating_sub(t) <= GESTURE_WINDOW_US)
    }

    /// Spend the gesture: the browser gives one tab per activation, so a
    /// second request in the same frame must wait for a new press.
    pub fn spend(&mut self) {
        self.last = None;
    }

    /// Drop the gesture (a test's start; the same as [`spend`](Self::spend)).
    pub fn forget(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    #[test]
    fn nothing_opens_before_a_gesture() {
        let g = GestureWindow::new();
        assert!(!g.active(0));
        assert!(!g.active(100 * S));
    }

    #[test]
    fn a_gesture_opens_for_one_second_and_no_longer() {
        let mut g = GestureWindow::new();
        g.note(Some(10 * S));
        assert!(g.active(10 * S), "the same instant");
        assert!(g.active(10 * S + 16_667), "the next frame");
        assert!(g.active(11 * S), "exactly one second on");
        assert!(!g.active(11 * S + 1), "one microsecond too late");
        assert!(!g.active(15 * S), "a held-open dialog is not a gesture");
    }

    #[test]
    fn a_gesture_ahead_of_the_clock_counts_as_now() {
        let mut g = GestureWindow::new();
        g.note(Some(5 * S));
        assert!(g.active(4 * S));
    }

    #[test]
    fn a_tab_spends_the_gesture_and_a_new_press_restores_it() {
        let mut g = GestureWindow::new();
        g.note(Some(10 * S));
        assert!(g.active(10 * S + 1));
        g.spend();
        assert!(!g.active(10 * S + 2), "one tab per activation");
        // The host reports the same gesture again next frame: still spent.
        g.note(Some(10 * S));
        assert!(!g.active(10 * S + 3));
        // A newer press counts.
        g.note(Some(10 * S + 500_000));
        assert!(g.active(10 * S + 500_001));
    }

    #[test]
    fn forgetting_sticks_until_a_newer_gesture() {
        let mut g = GestureWindow::new();
        g.note(Some(3 * S));
        g.forget();
        g.note(Some(3 * S));
        g.note(None);
        assert!(!g.active(3 * S));
        g.note(Some(3 * S + 1));
        assert!(g.active(3 * S + 1));
    }

    #[test]
    fn an_older_report_never_replaces_a_newer_one() {
        let mut g = GestureWindow::new();
        g.note(Some(8 * S));
        g.note(Some(2 * S));
        assert!(g.active(8 * S));
        assert!(!g.active(8 * S + S + 1), "only the 8 s gesture was kept");
    }
}
