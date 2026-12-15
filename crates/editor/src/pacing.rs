//! The event loop waits for a frame without spinning.
//!
//! eframe asks winit for a redraw and sets `ControlFlow::Poll` until it is
//! delivered. On Wayland the redraw comes with the compositor's frame
//! callback: up to a whole refresh later, and not at all while the window is
//! hidden or the session is locked. Until then the loop turned as fast as it
//! could, so an open editor held one CPU core at 100 %, drawn or not (a
//! session left open for 4 h 30 min used 4 h 30 min of CPU).
//!
//! [`Paced`] wraps eframe's handler and turns that poll into short waits. An
//! event still wakes the loop at once, the frame callback included, so no
//! frame comes later than before; where a redraw needs the loop to turn, it
//! turns within [`STEP`].

use std::time::{Duration, Instant};

use eframe::{EframeWinitApplication, UserEvent};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::WindowId;

/// How long the loop sleeps between two looks for the redraw it asked for.
pub const STEP: Duration = Duration::from_millis(2);
/// With no redraw delivered for this long, nobody is asking for frames (a
/// hidden window, a locked session)...
pub const HIDDEN_AFTER: Duration = Duration::from_millis(250);
/// ... and the loop looks this often instead.
pub const HIDDEN_STEP: Duration = Duration::from_millis(100);

/// What the loop is told to do while a redraw is awaited. (Apart from the
/// handler, so it is tested without a window.)
#[derive(Default, Debug)]
pub struct Pace {
    /// Since when a redraw has been awaited.
    waiting_since: Option<Instant>,
    /// The wake-up asked for last.
    wake: Option<Instant>,
}

impl Pace {
    /// A redraw was delivered: frames are flowing.
    pub fn frame(&mut self) {
        *self = Self::default();
    }

    /// Before the loop waits: the flow to wait with, when it is not the one
    /// eframe left (`flow`).
    pub fn before_wait(&mut self, flow: ControlFlow, now: Instant) -> Option<ControlFlow> {
        match flow {
            // Nothing to draw, or a repaint at a later time: eframe's own
            // wait is right.
            ControlFlow::Wait => {
                *self = Self::default();
                return None;
            }
            ControlFlow::WaitUntil(at) if at > now => {
                // (This module's own wait, still running, keeps its count.)
                if self.wake != Some(at) {
                    *self = Self::default();
                }
                return None;
            }
            // A redraw was asked for and has not come (or a wait that is
            // over, which turns the loop the same way).
            ControlFlow::Poll | ControlFlow::WaitUntil(_) => {}
        }
        let since = *self.waiting_since.get_or_insert(now);
        let step = if now.saturating_duration_since(since) < HIDDEN_AFTER {
            STEP
        } else {
            HIDDEN_STEP
        };
        let wake = now + step;
        self.wake = Some(wake);
        Some(ControlFlow::WaitUntil(wake))
    }
}

/// eframe's application with a paced wait: every event goes to eframe
/// unchanged.
pub struct Paced<'a> {
    app: EframeWinitApplication<'a>,
    pace: Pace,
}

impl<'a> Paced<'a> {
    pub fn new(app: EframeWinitApplication<'a>) -> Self {
        Self {
            app,
            pace: Pace::default(),
        }
    }
}

impl ApplicationHandler<UserEvent> for Paced<'_> {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(event_loop, cause);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.app.resumed(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(event_loop, event);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::RedrawRequested) {
            self.pace.frame();
        }
        self.app.window_event(event_loop, id, event);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.app.device_event(event_loop, id, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.app.about_to_wait(event_loop);
        if let Some(flow) = self
            .pace
            .before_wait(event_loop.control_flow(), Instant::now())
        {
            event_loop.set_control_flow(flow);
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.app.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.app.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.app.memory_warning(event_loop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wake(flow: Option<ControlFlow>) -> Instant {
        match flow {
            Some(ControlFlow::WaitUntil(at)) => at,
            other => panic!("expected a wait with an end, got {other:?}"),
        }
    }

    #[test]
    fn a_poll_for_a_redraw_becomes_a_short_wait() {
        let mut pace = Pace::default();
        let t0 = Instant::now();
        assert_eq!(wake(pace.before_wait(ControlFlow::Poll, t0)), t0 + STEP);
        // Woken by something else before the wait ended: it goes on.
        let early = t0 + STEP / 2;
        assert_eq!(
            pace.before_wait(ControlFlow::WaitUntil(t0 + STEP), early),
            None
        );
        // The wait ended and no redraw came: another short one.
        let t1 = t0 + STEP;
        assert_eq!(
            wake(pace.before_wait(ControlFlow::WaitUntil(t1), t1)),
            t1 + STEP
        );
    }

    #[test]
    fn eframes_own_waits_are_left_alone() {
        let mut pace = Pace::default();
        let t0 = Instant::now();
        assert_eq!(pace.before_wait(ControlFlow::Wait, t0), None);
        // A repaint scheduled for later (a blinking cursor).
        let later = t0 + Duration::from_millis(500);
        assert_eq!(pace.before_wait(ControlFlow::WaitUntil(later), t0), None);
    }

    #[test]
    fn with_frames_flowing_the_wait_stays_short() {
        let mut pace = Pace::default();
        let mut now = Instant::now();
        // A second of 60 Hz frames: each redraw comes within a refresh.
        for _ in 0..60 {
            for _ in 0..8 {
                assert_eq!(wake(pace.before_wait(ControlFlow::Poll, now)), now + STEP);
                now += STEP;
            }
            pace.frame();
        }
    }

    #[test]
    fn with_no_frame_asked_for_the_loop_nearly_sleeps() {
        let mut pace = Pace::default();
        let t0 = Instant::now();
        let mut now = t0;
        let mut turns = 0;
        // Ten seconds hidden: the redraw never comes.
        while now < t0 + Duration::from_secs(10) {
            now = wake(pace.before_wait(ControlFlow::Poll, now));
            turns += 1;
        }
        // 125 short looks, then ten a second (it turned without limit).
        assert!((200..=240).contains(&turns), "{turns} turns in ten seconds");
        // A repaint asked for meanwhile (a file changed) does not bring the
        // short waits back: still no frame was drawn.
        assert_eq!(
            wake(pace.before_wait(ControlFlow::Poll, now)),
            now + HIDDEN_STEP
        );
        // Shown again: the first frame brings them back.
        pace.frame();
        assert_eq!(wake(pace.before_wait(ControlFlow::Poll, now)), now + STEP);
    }

    #[test]
    fn an_idle_stretch_starts_the_count_again() {
        let mut pace = Pace::default();
        let t0 = Instant::now();
        pace.before_wait(ControlFlow::Poll, t0);
        // eframe had nothing to draw for a second (its own wait)...
        assert_eq!(pace.before_wait(ControlFlow::Wait, t0 + STEP), None);
        // ... so the next redraw's wait is a short one, not a hidden one.
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(wake(pace.before_wait(ControlFlow::Poll, t1)), t1 + STEP);
    }
}
