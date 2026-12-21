//! A fixed-step accumulator for simulations that were written for one (issue #182).
//!
//! [`Game::update`](crate::Game::update) runs once a frame with the measured
//! `dt`. A simulation whose numbers were tuned at a fixed step (Unity's
//! `FixedUpdate` at 0.02 s: jump distances, friction, a boss's timings) must
//! keep that step whatever the frame rate is. [`FixedStep`] is the loop every
//! such port writes:
//!
//! ```text
//! frame(dt):
//!     steps = fixed.advance(dt)
//!     repeat steps.count times: sim.step(fixed.step_dt())
//!     draw sim interpolated by steps.alpha
//! ```
//!
//! **Time is counted in integers.** `dt` is rounded to whole microseconds
//! (what the platforms measure anyway) and the accumulator holds
//! `microseconds * hz`, so one step is exactly `1_000_000` units. There is no
//! float drift and no `acc -= step` rounding: 60 frames of `1/60 s` at 50 Hz
//! run 50 steps (give or take the microsecond that `1/60` was rounded by), the
//! leftover is exact, and the same `dt` series gives the same counts on every
//! target. `dt` arrives from the platform or from a `TREC` recording as a
//! float, but the conversion is the engine's own bit-defined
//! [`to_i32`](crate::math3d::to_i32) (a NaN, a negative or a zero `dt` adds
//! nothing), so a recorded session replays with the same step counts.
//!
//! **The catch-up is capped.** After a long frame (a debugger stop, a load, a
//! window drag) running every owed step would take longer than the frame it
//! is paying back, and the next frame would owe even more. `advance` returns
//! at most [`max_steps`](FixedStep::max_steps) steps (default
//! [`DEFAULT_MAX_STEPS`]) and discards the rest of the whole steps it owed,
//! keeping the fraction of a step so [`Steps::alpha`] stays continuous.
//! [`Steps::dropped`] says how many were discarded; the simulation's clock
//! slows for that frame instead of freezing the machine.
//!
//! **Drawing between steps.** [`Steps::alpha`] is the fraction of a step that
//! has passed since the last one, in `[0, 1)`. A renderer that draws a body at
//! `lerp(previous, current, alpha)` shows motion as smooth as the frame rate
//! with the simulation still at the fixed step, at the price of showing the
//! world up to one step in the past. Keep the previous and the current
//! position in the state (the cookbook recipe does).
//!
//! Pause and hit-stop are the game's `dt`: pass `0.0` (or a scaled `dt`).

use crate::math3d::to_i32;

/// Accumulator units in one step: the accumulator holds `microseconds * hz`.
const UNITS_PER_STEP: u64 = 1_000_000;

/// The default cap on steps run in one frame, so a long frame cannot start a
/// spiral of ever longer frames. At 50 Hz it is a tenth of a second of
/// catch-up.
pub const DEFAULT_MAX_STEPS: u32 = 5;

/// The highest rate the accumulator takes (a step is 1000 µs at this rate).
pub const MAX_HZ: u32 = 1000;

/// What one frame owes the simulation (see [`FixedStep::advance`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Steps {
    /// How many fixed steps to run this frame (at most the cap).
    pub count: u32,
    /// The fraction of a step left over after those: `[0, 1)`, the blend
    /// factor for drawing between the previous and the current state.
    pub alpha: f32,
    /// Whole steps the frame owed beyond the cap and the accumulator threw
    /// away (0 on a normal frame).
    pub dropped: u32,
}

/// A fixed-rate accumulator. `Copy`, no allocation, deterministic (integer
/// arithmetic on a rounded `dt`); see the [module](self) for the rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FixedStep {
    hz: u32,
    max_steps: u32,
    /// `microseconds * hz` not yet turned into steps; always below
    /// `UNITS_PER_STEP` between calls.
    acc: u64,
}

impl FixedStep {
    /// A stepper at `hz` steps a second (clamped to `1..=`[`MAX_HZ`]) with the
    /// default cap and no time owed. `FixedStep::new(50)` is Unity's default
    /// 0.02 s.
    pub const fn new(hz: u32) -> FixedStep {
        let hz = if hz < 1 {
            1
        } else if hz > MAX_HZ {
            MAX_HZ
        } else {
            hz
        };
        FixedStep {
            hz,
            max_steps: DEFAULT_MAX_STEPS,
            acc: 0,
        }
    }

    /// The same stepper with another cap on the steps of one frame (at least 1).
    pub const fn with_max_steps(mut self, max_steps: u32) -> FixedStep {
        self.max_steps = if max_steps < 1 { 1 } else { max_steps };
        self
    }

    /// Steps per second.
    pub const fn hz(&self) -> u32 {
        self.hz
    }

    /// The most steps one [`advance`](FixedStep::advance) returns.
    pub const fn max_steps(&self) -> u32 {
        self.max_steps
    }

    /// The `dt` to give the simulation for each step: `1 / hz`.
    pub fn step_dt(&self) -> f32 {
        1.0 / self.hz as i32 as f32
    }

    /// The fraction of a step already accumulated: `[0, 1)`. The same value
    /// the last [`advance`](FixedStep::advance) returned as [`Steps::alpha`].
    pub fn alpha(&self) -> f32 {
        // acc < 1_000_000 < 2^24: exact in an f32.
        self.acc as u32 as i32 as f32 / UNITS_PER_STEP as i32 as f32
    }

    /// Forget the time owed (after a pause menu, a scene load, a teleport):
    /// the next frame starts a fresh step.
    pub fn reset(&mut self) {
        self.acc = 0;
    }

    /// Add a frame's `dt` (seconds) and say how many steps to run now.
    ///
    /// `dt` is rounded to the nearest microsecond. A NaN, a negative or a zero
    /// `dt` adds nothing; a huge one saturates (and is then capped like any
    /// long frame).
    pub fn advance(&mut self, dt: f32) -> Steps {
        // dt * 1e6 + 0.5 rounds half up; to_i32 saturates and maps NaN to 0.
        let micros = to_i32(dt * 1_000_000.0 + 0.5).max(0) as u64;
        self.acc += micros * self.hz as u64;
        let owed = (self.acc / UNITS_PER_STEP) as u32;
        self.acc -= owed as u64 * UNITS_PER_STEP;
        let count = owed.min(self.max_steps);
        Steps {
            count,
            alpha: self.alpha(),
            dropped: owed - count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a `dt` series and collect the step counts.
    fn counts(mut f: FixedStep, dts: &[f32]) -> Vec<u32> {
        dts.iter().map(|&dt| f.advance(dt).count).collect()
    }

    #[test]
    fn construction_clamps_and_reports() {
        let f = FixedStep::new(50);
        assert_eq!((f.hz(), f.max_steps(), f.alpha()), (50, 5, 0.0));
        assert_eq!(f.step_dt(), 0.02);
        assert_eq!(FixedStep::new(0).hz(), 1);
        assert_eq!(FixedStep::new(100_000).hz(), MAX_HZ);
        assert_eq!(f.with_max_steps(0).max_steps(), 1);
        assert_eq!(f.with_max_steps(9).max_steps(), 9);
        assert_eq!(FixedStep::new(60).step_dt(), 1.0 / 60.0);
    }

    #[test]
    fn one_step_exactly_per_matching_frame() {
        // dt = the step: one step each frame, nothing left over (50 Hz is
        // 20_000 µs; 0.02f32 rounds to 20_000 µs).
        let mut f = FixedStep::new(50);
        for _ in 0..10 {
            let s = f.advance(0.02);
            assert_eq!((s.count, s.alpha, s.dropped), (1, 0.0, 0));
        }
    }

    #[test]
    fn a_slow_frame_rate_runs_whole_steps_and_keeps_the_rest() {
        // By hand: 50 Hz is 20 ms a step; 16 ms frames (62.5 fps) accumulate
        // 16, 32, 48, 64, 80, 96, 112, 128, 144, 160 ms: the totals' floors of
        // total / 20 are 0, 1, 2, 3, 4, 4, 5, 6, 7, 8, so the per-frame counts
        // are their differences. 160 ms is exactly 8 steps, so frame 10 ends
        // with nothing left over.
        let dts = [0.016f32; 10];
        assert_eq!(
            counts(FixedStep::new(50), &dts),
            [0, 1, 1, 1, 1, 0, 1, 1, 1, 1]
        );
        let mut f = FixedStep::new(50);
        let s = f.advance(0.016);
        // 16 ms of 20 ms owed so far.
        assert_eq!((s.count, s.alpha), (0, 0.8));
        let s = f.advance(0.016);
        // 32 ms: one step, 12 ms left = 0.6.
        assert_eq!((s.count, s.alpha), (1, 0.6));
    }

    #[test]
    fn a_fast_frame_rate_runs_a_step_every_few_frames() {
        // 200 fps is 5 ms a frame: a step (20 ms) every fourth frame.
        let counts = counts(FixedStep::new(50), &[0.005; 8]);
        assert_eq!(counts, [0, 0, 0, 1, 0, 0, 0, 1]);
    }

    #[test]
    fn a_long_frame_catches_up_to_the_cap_and_drops_the_rest() {
        // 0.35 s at 50 Hz owes 17 steps and 10 ms (0.5 of a step). The default
        // cap is 5: 5 run, 12 are dropped, the half step stays.
        let mut f = FixedStep::new(50);
        let s = f.advance(0.35);
        assert_eq!((s.count, s.dropped, s.alpha), (5, 12, 0.5));
        // The backlog is gone: the next normal frame is a normal frame.
        let s = f.advance(0.02);
        assert_eq!((s.count, s.dropped, s.alpha), (1, 0, 0.5));
        // A cap of 2 on a 3-step frame: 2 run, 1 dropped.
        let mut f = FixedStep::new(50).with_max_steps(2);
        let s = f.advance(0.06);
        assert_eq!((s.count, s.dropped), (2, 1));
        // Exactly the cap drops nothing.
        let s = f.advance(0.04);
        assert_eq!((s.count, s.dropped), (2, 0));
    }

    #[test]
    fn a_stalled_frame_cannot_start_a_spiral() {
        // An hour-long frame still returns the cap, and the very next frame
        // is back to normal.
        let mut f = FixedStep::new(60);
        let s = f.advance(3600.0);
        assert_eq!(s.count, DEFAULT_MAX_STEPS);
        assert!(s.dropped > 100_000, "{}", s.dropped);
        assert_eq!(f.advance(1.0 / 60.0).count, 1);
        // Saturated input stays defined.
        assert_eq!(f.advance(f32::INFINITY).count, DEFAULT_MAX_STEPS);
        assert_eq!(f.advance(f32::MAX).count, DEFAULT_MAX_STEPS);
    }

    #[test]
    fn bad_dt_adds_nothing() {
        let mut f = FixedStep::new(50);
        f.advance(0.01);
        let before = f;
        for dt in [0.0, -0.5, f32::NAN, f32::NEG_INFINITY, 1e-9] {
            let s = f.advance(dt);
            assert_eq!((s.count, s.dropped, s.alpha), (0, 0, 0.5), "{dt}");
        }
        assert_eq!(f, before);
    }

    #[test]
    fn time_is_not_lost_or_made_up_over_a_long_run() {
        // 60 fps frames of 16_667 us (1/60 s rounded): after 3600 frames the
        // total is 60_001_200 us, which at 50 Hz is 3_000_060_000 units: 3000
        // steps and 60_000 units (0.06 of a step) left. No drift beyond the
        // rounding of 1/60 itself.
        let mut f = FixedStep::new(50);
        let total: u32 = (0..3600).map(|_| f.advance(1.0 / 60.0).count).sum();
        assert_eq!(total, 3000);
        assert!((f.alpha() - 0.06).abs() < 1e-6, "{}", f.alpha());
    }

    #[test]
    fn the_same_dts_give_the_same_counts_however_they_are_grouped() {
        // Splitting a 40 ms frame into two 20 ms frames owes the same steps.
        let mut a = FixedStep::new(50);
        let one = a.advance(0.04).count;
        let mut b = FixedStep::new(50);
        let two = b.advance(0.02).count + b.advance(0.02).count;
        assert_eq!((one, two), (2, 2));
        assert_eq!(a, b);
    }

    #[test]
    fn reset_forgets_the_time_owed() {
        let mut f = FixedStep::new(50);
        f.advance(0.015);
        assert!(f.alpha() > 0.7);
        f.reset();
        assert_eq!(f, FixedStep::new(50));
    }

    #[test]
    fn the_counts_of_a_fixed_dt_series_are_pinned() {
        // The series the `sim helpers` self-test also runs on every target
        // (its pinned hash covers the same counts): 120 Hz, a cap of 2, frame
        // times of `4000 + (i * 7919) % 20000` microseconds, all integers, so
        // every target builds the same floats. One step is 1e6 / 120 us, so
        // with t_i the running total in us the steps owed by frame i are
        // floor(t_i * 120 / 1e6) minus those of the frame before. Worked out
        // from that definition, outside this file:
        //
        //   i  dt_us  owed  run  dropped   i  dt_us  owed  run  dropped
        //   0   4000    0    0     0       8   7352    1    1     0
        //   1  11919    1    1     0       9  15271    2    2     0
        //   2  19838    3    2     1      10  23190    3    2     1
        //   3   7757    1    1     0      11  11109    1    1     0
        //   4  15676    2    2     0      12  19028    2    2     0
        //   5  23595    2    2     0      13   6947    1    1     0
        //   6  11514    2    2     0      14  14866    2    2     0
        //   7  19433    2    2     0      15  22785    3    2     1
        let mut f = FixedStep::new(120).with_max_steps(2);
        let (mut run, mut dropped) = ([0u32; 16], [0u32; 16]);
        for i in 0..16u32 {
            let dt = (4_000 + (i * 7_919) % 20_000) as i32 as f32 * 1e-6;
            let s = f.advance(dt);
            (run[i as usize], dropped[i as usize]) = (s.count, s.dropped);
        }
        assert_eq!(run, [0, 1, 2, 1, 2, 2, 2, 2, 1, 2, 2, 1, 2, 1, 2, 2]);
        assert_eq!(dropped, [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
        // 113_600 / 1e6 of a step is left after the last frame.
        assert_eq!(f.alpha(), 0.1136);
    }
}
