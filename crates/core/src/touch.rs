//! Fingers on a touch screen (issue #199, ADR 0063): up to [`MAX_TOUCHES`]
//! of them at once, each with an id, a position in game pixels and a phase.
//! A game reads them from [`InputState::touches`](crate::InputState::touches).
//!
//! | Target | Fingers |
//! |---|---|
//! | Web | up to 5 (`TouchEvent`) |
//! | PC | up to 5 (winit's `WindowEvent::Touch`) |
//! | 3DS | 1 (the touch screen, [`Touch::screen`] 1) |
//! | N64 | none: no touch hardware, and no storage ([`TOUCH_CAPACITY`] is 0) |
//!
//! **The life of a finger.** [`TouchPhase::Began`] the frame it lands,
//! then [`Moved`](TouchPhase::Moved) or [`Stationary`](TouchPhase::Stationary)
//! every frame it stays, then one frame of [`Ended`](TouchPhase::Ended)
//! (lifted) or [`Cancelled`](TouchPhase::Cancelled) (the system took it: a
//! lost focus, a rotated screen, a resized window), and it is gone. A tap
//! that lands and lifts between two frames still gives a `Began` frame and
//! an `Ended` frame. The id is the engine's own count of landings and is
//! never used twice in a run, whatever the system calls the finger.
//!
//! **More than five.** The first five count; a sixth is ignored for as long
//! as it stays on the screen, even after one of the five lifts.
//!
//! [`TouchTracker`] is what a backend feeds with its system's events to get
//! all of the above.

use crate::input::InputState;
use crate::math::Vec2;
use crate::render::Screen;

/// The most fingers a game sees at once.
pub const MAX_TOUCHES: usize = 5;

/// The fingers an [`InputState`](crate::InputState) stores on this target:
/// [`MAX_TOUCHES`], and 0 on the N64, which has no touch screen and must not
/// pay for one.
#[cfg(not(target_os = "none"))]
pub const TOUCH_CAPACITY: usize = MAX_TOUCHES;
/// See the other targets' value.
#[cfg(target_os = "none")]
pub const TOUCH_CAPACITY: usize = 0;

/// Where a finger is in its life ([module docs](self)).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum TouchPhase {
    /// It landed: the position is where.
    #[default]
    Began = 0,
    /// Down, and somewhere else than last frame.
    Moved = 1,
    /// Down, where it was last frame.
    Stationary = 2,
    /// Lifted: its last frame.
    Ended = 3,
    /// Taken away by the system, not lifted by the player: its last frame.
    /// Don't treat it as a tap or a release.
    Cancelled = 4,
}

impl TouchPhase {
    /// Is the finger still on the screen (`Began`, `Moved`, `Stationary`)?
    pub const fn is_down(self) -> bool {
        matches!(
            self,
            TouchPhase::Began | TouchPhase::Moved | TouchPhase::Stationary
        )
    }

    /// The phase with this discriminant (a recording's byte).
    pub const fn from_u8(v: u8) -> Option<TouchPhase> {
        Some(match v {
            0 => TouchPhase::Began,
            1 => TouchPhase::Moved,
            2 => TouchPhase::Stationary,
            3 => TouchPhase::Ended,
            4 => TouchPhase::Cancelled,
            _ => return None,
        })
    }
}

/// One finger this frame.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Touch {
    /// The engine's count of the landing: 1, 2, 3, … never used twice.
    pub id: u32,
    /// In the pixels of [`screen`](Self::screen), mapped as the pointer is
    /// (internal resolution, letterbox, device pixel ratio). A finger in the
    /// bars around the picture, or one dragged off it, is outside the
    /// picture: negative, or past its size.
    pub position: Vec2,
    pub phase: TouchPhase,
    /// 0 = the main screen, 1 = the second screen (the 3DS touch screen),
    /// as [`InputState::pointer_screen`](crate::InputState::pointer_screen).
    /// A finger keeps the screen it landed on.
    pub screen: u8,
}

impl Touch {
    /// An unused slot.
    pub const EMPTY: Touch = Touch {
        id: 0,
        position: Vec2::ZERO,
        phase: TouchPhase::Began,
        screen: 0,
    };

    /// Is the finger on `screen`?
    pub fn on(&self, screen: Screen) -> bool {
        self.screen == screen.index()
    }
}

/// What moved [`InputState::pointer`](crate::InputState::pointer) and its
/// buttons last ([`InputState::pointer_source`](crate::InputState::pointer_source)).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PointerSource {
    /// A mouse (also where there is no pointer at all, and over the
    /// network, which carries no fingers).
    #[default]
    Mouse,
    /// A finger: the pointer is the oldest finger down and `Primary` is
    /// held while any is. A game that reads the fingers ignores the pointer
    /// while this is its source, or it would get each tap twice.
    Touch,
}

/// Where a finger is on the game's pictures, as a backend maps its system's
/// position.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct TouchPoint {
    /// In the pixels of `screen`, not clamped to the picture.
    pub position: Vec2,
    pub screen: u8,
    /// Is it on the picture? A finger in the bars has no pointer position,
    /// like a mouse there.
    pub inside: bool,
}

/// Fingers the tracker follows: five down, plus lifted ones whose frames are
/// still to be reported.
const TRACKED: usize = 2 * MAX_TOUCHES;

#[derive(Clone, Copy, Debug)]
struct Slot<P> {
    /// The system's name for the finger.
    key: u64,
    id: u32,
    start: P,
    now: P,
    /// The last sample a frame reported; `None` before the `Began` frame.
    reported: Option<P>,
    /// Set once the finger left: `Ended` or `Cancelled`.
    end: Option<TouchPhase>,
    /// The backend's memory of the finger's screen.
    screen: Option<u8>,
}

/// From a system's finger events to the frames a game sees ([module
/// docs](self)). `P` is whatever the backend measures a position in; no
/// allocation.
#[derive(Clone, Debug)]
pub struct TouchTracker<P> {
    /// Packed, oldest landing first.
    slots: [Option<Slot<P>>; TRACKED],
    len: usize,
    last_id: u32,
    /// The id of the last frame's pointer finger (0: none; ids start at 1),
    /// and whether this frame cancelled it.
    primary: u32,
    primary_cancelled: bool,
}

impl<P: Copy + PartialEq> Default for TouchTracker<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Copy + PartialEq> TouchTracker<P> {
    pub const fn new() -> TouchTracker<P> {
        TouchTracker {
            slots: [const { None }; TRACKED],
            len: 0,
            last_id: 0,
            primary: 0,
            primary_cancelled: false,
        }
    }

    /// The finger `key` that is still down.
    fn live(&mut self, key: u64) -> Option<&mut Slot<P>> {
        self.slots[..self.len]
            .iter_mut()
            .flatten()
            .find(|s| s.key == key && s.end.is_none())
    }

    fn down_count(&self) -> usize {
        self.slots[..self.len]
            .iter()
            .flatten()
            .filter(|s| s.end.is_none())
            .count()
    }

    /// A finger landed. Ignored past [`MAX_TOUCHES`] fingers down. A key
    /// that is still down is cancelled first (the system lost its release).
    pub fn down(&mut self, key: u64, at: P) {
        self.cancel(key);
        if self.down_count() >= MAX_TOUCHES || self.len == TRACKED {
            return;
        }
        self.last_id = self.last_id.wrapping_add(1);
        self.slots[self.len] = Some(Slot {
            key,
            id: self.last_id,
            start: at,
            now: at,
            reported: None,
            end: None,
            screen: None,
        });
        self.len += 1;
    }

    /// A finger moved (ignored for one that isn't tracked).
    pub fn moved(&mut self, key: u64, at: P) {
        if let Some(s) = self.live(key) {
            s.now = at;
        }
    }

    /// A finger lifted.
    pub fn up(&mut self, key: u64, at: P) {
        if let Some(s) = self.live(key) {
            s.now = at;
            s.end = Some(TouchPhase::Ended);
        }
    }

    /// The system took a finger away.
    pub fn cancel(&mut self, key: u64) {
        if let Some(s) = self.live(key) {
            s.end = Some(TouchPhase::Cancelled);
        }
    }

    /// Every finger still down is cancelled (lost focus, hidden page,
    /// rotated or resized screen).
    pub fn cancel_all(&mut self) {
        self.retain(|_| false);
    }

    /// Cancel every finger still down whose key `held` rejects (the system's
    /// own list of fingers no longer has it).
    pub fn retain(&mut self, mut held: impl FnMut(u64) -> bool) {
        for s in self.slots[..self.len].iter_mut().flatten() {
            if s.end.is_none() && !held(s.key) {
                s.end = Some(TouchPhase::Cancelled);
            }
        }
    }

    /// The latest sample of the finger `key` while it is down.
    pub fn sample(&self, key: u64) -> Option<P> {
        self.slots[..self.len]
            .iter()
            .flatten()
            .find(|s| s.key == key && s.end.is_none())
            .map(|s| s.now)
    }

    /// Has any finger ever landed?
    pub fn seen(&self) -> bool {
        self.last_id != 0
    }

    /// A backend that only polls one finger (the 3DS): `at` is where the
    /// screen is touched now, `None` when it isn't.
    pub fn single(&mut self, at: Option<P>) {
        match (at, self.sample(0)) {
            (Some(p), None) => self.down(0, p),
            (Some(p), Some(_)) => self.moved(0, p),
            (None, Some(last)) => self.up(0, last),
            (None, None) => {}
        }
    }

    /// Did the last [`frame_into`](Self::frame_into) cancel the finger that
    /// was the pointer? The backend then marks the input
    /// ([`InputState::set_pointer_cancelled`]), even if another finger takes
    /// the pointer over.
    pub fn primary_cancelled(&self) -> bool {
        self.primary_cancelled
    }

    /// [`frame`](Self::frame) into a game's input: the fingers added to
    /// `state` (none where [`TOUCH_CAPACITY`] is 0), `map` giving each
    /// sample's place on the pictures. Returns the pointer's finger: the
    /// oldest one down.
    pub fn frame_into(
        &mut self,
        state: &mut InputState,
        mut map: impl FnMut(P, &mut Option<u8>) -> TouchPoint,
    ) -> Option<TouchPoint> {
        let mut primary = None;
        let was = self.primary;
        let (mut now, mut cancelled) = (0, false);
        self.frame(|id, phase, sample, screen| {
            let at = map(sample, screen);
            cancelled |= id == was && phase == TouchPhase::Cancelled;
            if primary.is_none() && phase.is_down() {
                primary = Some(at);
                now = id;
            }
            state.push_touch(Touch {
                id,
                position: at.position,
                phase,
                screen: at.screen,
            });
        });
        self.primary = now;
        self.primary_cancelled = cancelled;
        primary
    }

    /// One frame: call once per poll. `report` gets each finger of the frame,
    /// oldest first, at most [`MAX_TOUCHES`]: its id, its phase, its sample
    /// and a slot to remember its screen in. A finger that doesn't fit waits
    /// for the next frame.
    pub fn frame(&mut self, mut report: impl FnMut(u32, TouchPhase, P, &mut Option<u8>)) {
        let mut kept = 0;
        let mut told = 0;
        for i in 0..self.len {
            let Some(mut s) = self.slots[i].take() else {
                continue;
            };
            let mut gone = false;
            if told < MAX_TOUCHES {
                told += 1;
                let (phase, at) = match (s.reported, s.end) {
                    (None, _) => (TouchPhase::Began, s.start),
                    (Some(_), Some(end)) => {
                        gone = true;
                        (end, s.now)
                    }
                    (Some(last), None) if last != s.now => (TouchPhase::Moved, s.now),
                    (Some(_), None) => (TouchPhase::Stationary, s.now),
                };
                s.reported = Some(at);
                report(s.id, phase, at, &mut s.screen);
            }
            if !gone {
                self.slots[kept] = Some(s);
                kept += 1;
            }
        }
        self.len = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Frame = Vec<(u32, TouchPhase, i32)>;

    fn frame(t: &mut TouchTracker<i32>) -> Frame {
        let mut out = Vec::new();
        t.frame(|id, phase, at, _| out.push((id, phase, at)));
        out
    }

    use TouchPhase::{Began, Cancelled, Ended, Moved, Stationary};

    #[test]
    fn a_finger_begins_moves_rests_and_ends() {
        let mut t = TouchTracker::new();
        t.down(7, 10);
        assert_eq!(frame(&mut t), [(1, Began, 10)]);
        assert_eq!(frame(&mut t), [(1, Stationary, 10)]);
        t.moved(7, 20);
        assert_eq!(frame(&mut t), [(1, Moved, 20)]);
        t.up(7, 30);
        assert_eq!(frame(&mut t), [(1, Ended, 30)]);
        assert_eq!(frame(&mut t), []);
    }

    #[test]
    fn a_finger_that_moved_before_the_first_frame_begins_where_it_landed() {
        let mut t = TouchTracker::new();
        t.down(1, 10);
        t.moved(1, 40);
        assert_eq!(frame(&mut t), [(1, Began, 10)]);
        assert_eq!(frame(&mut t), [(1, Moved, 40)]);
    }

    #[test]
    fn only_a_cancelled_pointer_finger_is_reported() {
        let mut t = TouchTracker::<i32>::new();
        let poll = |t: &mut TouchTracker<i32>| {
            let mut s = InputState::IDLE;
            t.frame_into(&mut s, |_, _| TouchPoint::default());
            t.primary_cancelled()
        };
        t.down(0, 1);
        t.down(1, 2);
        assert!(!poll(&mut t));
        // The second finger is not the pointer.
        t.cancel(1);
        assert!(!poll(&mut t));
        t.cancel(0);
        assert!(poll(&mut t));
        assert!(!poll(&mut t), "for one frame");
        // A lifted pointer finger isn't cancelled.
        t.down(0, 1);
        assert!(!poll(&mut t));
        t.up(0, 1);
        assert!(!poll(&mut t));
    }

    #[test]
    fn a_tap_between_two_frames_reaches_the_game() {
        let mut t = TouchTracker::new();
        t.down(0, 5);
        t.up(0, 6);
        assert_eq!(frame(&mut t), [(1, Began, 5)]);
        assert_eq!(frame(&mut t), [(1, Ended, 6)]);
        assert_eq!(frame(&mut t), []);
    }

    #[test]
    fn ids_never_repeat_when_the_system_reuses_a_key() {
        let mut t = TouchTracker::new();
        for round in 1..=3 {
            t.down(0, round);
            assert_eq!(frame(&mut t), [(round as u32, Began, round)]);
            t.up(0, round);
            assert_eq!(frame(&mut t), [(round as u32, Ended, round)]);
        }
        // Two taps of the same key between two frames are two fingers.
        t.down(0, 1);
        t.up(0, 1);
        t.down(0, 2);
        assert_eq!(frame(&mut t), [(4, Began, 1), (5, Began, 2)]);
        assert_eq!(frame(&mut t), [(4, Ended, 1), (5, Stationary, 2)]);
    }

    #[test]
    fn a_sixth_finger_is_ignored_and_takes_nobodys_place() {
        let mut t = TouchTracker::new();
        for k in 0..6 {
            t.down(k, k as i32);
        }
        let ids: Vec<u32> = frame(&mut t).iter().map(|f| f.0).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
        t.up(0, 0);
        t.moved(5, 99);
        assert_eq!(frame(&mut t)[0], (1, Ended, 0));
        // The sixth never appears, though a place is free now.
        assert_eq!(
            frame(&mut t).iter().map(|f| f.0).collect::<Vec<_>>(),
            [2, 3, 4, 5]
        );
        // A new landing takes it.
        t.down(9, 9);
        assert_eq!(frame(&mut t).last(), Some(&(6, Began, 9)));
    }

    #[test]
    fn a_finger_lifted_and_landed_within_one_frame_is_not_lost() {
        let mut t = TouchTracker::new();
        for k in 0..5 {
            t.down(k, 0);
        }
        frame(&mut t);
        t.up(2, 1);
        t.down(2, 2);
        // Five reported: the four held and the one that ends.
        assert_eq!(frame(&mut t).len(), 5);
        // The new one comes a frame later, with its Began.
        assert_eq!(frame(&mut t).last(), Some(&(6, Began, 2)));
    }

    #[test]
    fn cancel_all_ends_every_finger_as_cancelled() {
        let mut t = TouchTracker::new();
        t.down(1, 1);
        t.down(2, 2);
        frame(&mut t);
        t.cancel_all();
        // The system's later events for them are ignored.
        t.moved(1, 50);
        t.up(2, 60);
        assert_eq!(frame(&mut t), [(1, Cancelled, 1), (2, Cancelled, 2)]);
        assert_eq!(frame(&mut t), []);
        // One that never had a frame still begins before it is cancelled.
        t.down(3, 3);
        t.cancel_all();
        assert_eq!(frame(&mut t), [(3, Began, 3)]);
        assert_eq!(frame(&mut t), [(3, Cancelled, 3)]);
    }

    #[test]
    fn retain_cancels_a_finger_the_system_forgot() {
        let mut t = TouchTracker::new();
        t.down(1, 1);
        t.down(2, 2);
        frame(&mut t);
        t.retain(|k| k == 2);
        assert_eq!(frame(&mut t), [(1, Cancelled, 1), (2, Stationary, 2)]);
    }

    #[test]
    fn a_polled_screen_is_one_finger() {
        let mut t = TouchTracker::new();
        t.single(None);
        assert!(!t.seen());
        t.single(Some(4));
        assert_eq!(frame(&mut t), [(1, Began, 4)]);
        t.single(Some(8));
        assert_eq!(frame(&mut t), [(1, Moved, 8)]);
        t.single(None);
        assert_eq!(frame(&mut t), [(1, Ended, 8)]);
        t.single(Some(2));
        assert_eq!(frame(&mut t), [(2, Began, 2)]);
        assert!(t.seen());
    }
}
