//! [`Rope`]: a chain of points of fixed segment length, stepped every frame.

use super::Strand;
use crate::math::Vec3;
use crate::trig;

/// How a [`Rope`] moves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RopeConfig {
    /// Fraction of its speed a free point loses per second (0: none; 1 or
    /// more: stops within a frame).
    pub damping: f32,
    /// Passes of the length constraint per step (each pass sweeps the rope
    /// both ways). More makes a stiffer, truer rope and costs `N` work each.
    pub iterations: u8,
}

impl RopeConfig {
    pub const DEFAULT: RopeConfig = RopeConfig {
        damping: 0.2,
        iterations: 8,
    };
}

impl Default for RopeConfig {
    fn default() -> Self {
        RopeConfig::DEFAULT
    }
}

/// A rope of `N` points (`N - 1` segments of one length), integrated with
/// Verlet steps and held to its segment length by relaxation. One or both
/// ends are pinned to points the game moves; a free end hangs.
///
/// The result is a [`Strand`] (point 0 is the start). It is plain `f32`
/// arithmetic with the accurate square root of the core's rotation helpers,
/// so the same steps give the same bits on every target: step it from the
/// fixed step ([`FixedStep`](crate::fixed_step::FixedStep)) to keep that
/// across frame rates. There is no collision: a game that needs one moves the
/// points after `step` and before it draws.
///
/// If the pinned ends are farther apart than the rope is long, no state
/// satisfies both: the segments stretch evenly and the rope is a straight
/// line.
#[derive(Clone, Debug)]
pub struct Rope<const N: usize> {
    pub config: RopeConfig,
    positions: [Vec3; N],
    previous: [Vec3; N],
    segment: f32,
}

impl<const N: usize> Rope<N> {
    /// A rope of total `length`, laid straight from `start` toward `end`
    /// (when they coincide it hangs along -Y). Needs `N >= 2`; a shorter
    /// rope has no segments and does nothing.
    pub fn new(start: Vec3, end: Vec3, length: f32, config: RopeConfig) -> Rope<N> {
        let mut r = Rope {
            config,
            positions: [start; N],
            previous: [start; N],
            segment: if N > 1 && length > 0.0 {
                length / (N - 1) as f32
            } else {
                0.0
            },
        };
        r.lay_out(start, end);
        r
    }

    /// Put the points in a straight line from `start` toward `end`, one
    /// segment apart, and stop them (a respawn).
    pub fn lay_out(&mut self, start: Vec3, end: Vec3) {
        let d = end - start;
        let l2 = d.dot(d);
        let dir = if l2 > 1e-12 && l2.is_finite() {
            d * (1.0 / trig::sqrt(l2))
        } else {
            Vec3::new(0.0, -1.0, 0.0)
        };
        for k in 0..N {
            let p = start + dir * (self.segment * k as f32);
            self.positions[k] = p;
            self.previous[k] = p;
        }
    }

    /// Length of one segment.
    pub fn segment_length(&self) -> f32 {
        self.segment
    }

    /// The points, start first.
    pub fn points(&self) -> &[Vec3; N] {
        &self.positions
    }

    /// Advance `dt` seconds under `gravity` (an acceleration). `start` and
    /// `end` pin the first and last point where they are `Some`; `None` leaves
    /// that end free. A `dt` that is not positive and finite does nothing, and
    /// so does a non-finite pin or gravity (the state stays finite).
    pub fn step(&mut self, dt: f32, gravity: Vec3, start: Option<Vec3>, end: Option<Vec3>) {
        let finite = |v: Vec3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        if N < 2
            || !(dt > 0.0 && dt.is_finite())
            || !finite(gravity)
            || start.is_some_and(|v| !finite(v))
            || end.is_some_and(|v| !finite(v))
        {
            return;
        }
        let keep = {
            let k = 1.0 - self.config.damping * dt;
            if k > 0.0 { k } else { 0.0 }
        };
        let accel = gravity * (dt * dt);
        for k in 0..N {
            let p = self.positions[k];
            let v = (p - self.previous[k]) * keep;
            self.previous[k] = p;
            self.positions[k] = p + v + accel;
        }
        let pin = |rope: &mut Self| {
            if let Some(s) = start {
                rope.positions[0] = s;
                rope.previous[0] = s;
            }
            if let Some(e) = end {
                rope.positions[N - 1] = e;
                rope.previous[N - 1] = e;
            }
        };
        pin(self);
        for _ in 0..self.config.iterations {
            for k in 0..N - 1 {
                self.relax(k, start.is_some(), end.is_some());
            }
            for k in (0..N - 1).rev() {
                self.relax(k, start.is_some(), end.is_some());
            }
        }
        pin(self);
    }

    /// Move segment `k`'s two points toward the segment length (a pinned
    /// point doesn't move).
    fn relax(&mut self, k: usize, pin_start: bool, pin_end: bool) {
        let (a, b) = (k, k + 1);
        let wa = if a == 0 && pin_start { 0.0 } else { 1.0 };
        let wb = if b == N - 1 && pin_end { 0.0 } else { 1.0 };
        let w = wa + wb;
        if w == 0.0 {
            return;
        }
        let delta = self.positions[b] - self.positions[a];
        let dist = trig::sqrt(delta.dot(delta));
        if dist < 1e-9 {
            return;
        }
        let corr = delta * ((dist - self.segment) / dist / w);
        self.positions[a] += corr * wa;
        self.positions[b] -= corr * wb;
    }
}

impl<const N: usize> Strand for Rope<N> {
    fn len(&self) -> usize {
        N
    }

    fn point(&self, i: usize) -> Vec3 {
        self.positions[i]
    }
}
