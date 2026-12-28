//! Keyframe curves: cubic Hermite keys with in and out tangents and wrap
//! modes (issue #183).
//!
//! A [`Curve`] maps a time to a value the way an animation curve does: a
//! size over a particle's life, a damage falloff over distance, an easing
//! shape for a camera move. It borrows a slice of [`CurveKey`]s, so game data is
//! a `const` and nothing allocates:
//!
//! ```
//! use trino_core::curve::{Curve, CurveKey, Wrap};
//!
//! const KEYS: [CurveKey; 2] = [CurveKey::new(0.0, 0.0, 0.0, 0.0), CurveKey::new(1.0, 1.0, 0.0, 0.0)];
//! const EASE: Curve<'static> = Curve::new(&KEYS, Wrap::Clamp, Wrap::Clamp);
//! assert_eq!(EASE.evaluate(0.5), 0.5);
//! ```
//!
//! **Segments.** Between two keys `k0` and `k1` the value is the cubic
//! Hermite spline through `(k0.time, k0.value)` and `(k1.time, k1.value)`
//! whose slopes are `k0.out_tangent` and `k1.in_tangent` (value per unit of
//! time, as Unity's `AnimationCurve` stores them): with `s` the fraction of
//! the interval and `dt` its length,
//! `h00 v0 + h10 dt m0 + h01 v1 + h11 dt m1`, where `h00 = 2s^3 - 3s^2 + 1`,
//! `h10 = s^3 - 2s^2 + s`, `h01 = -3s^2 + 2s^3` and `h11 = s^3 - s^2`.
//! A tangent that is infinite makes the segment a **step**: the value holds
//! `k0.value` until `k1.time`.
//!
//! **Wrap modes.** Outside the first and last key the curve is extended by
//! [`Wrap`]: `Clamp` holds the end value, `Loop` repeats the span, `PingPong`
//! plays it forward and back. `pre` covers times before the first key and
//! `post` after the last.
//!
//! **Determinism.** `evaluate` uses only `+ - * /`, comparisons and the core's
//! bit-defined float-to-int conversion: the same bits on every target, for
//! the same keys. Keys are expected in strictly increasing time
//! ([`Curve::validate`]); an unsorted slice gives some value, never a panic.
//! A NaN time reads as the first key's time.
//!
//! **Authoring.** `trino-scene` reads `.curve.ron` files and
//! `cargo xtask curve export` writes them as `const` Rust data for any
//! target ([`auto_tangents`] is the rule it uses for keys that give no
//! tangent). Unity's per-key weights and tangent modes other than those
//! are not part of the engine's curve.

use crate::scalar::{abs, is_greater, repeat};

/// How a curve continues before its first key or after its last.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Wrap {
    /// Hold the end key's value.
    #[default]
    Clamp,
    /// Repeat the span of the keys.
    Loop,
    /// Play the span forward, then backward, then forward…
    PingPong,
}

/// One key of a [`Curve`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CurveKey {
    pub time: f32,
    pub value: f32,
    /// The slope arriving at this key (the segment before it).
    pub in_tangent: f32,
    /// The slope leaving this key (the segment after it).
    pub out_tangent: f32,
}

impl CurveKey {
    pub const fn new(time: f32, value: f32, in_tangent: f32, out_tangent: f32) -> CurveKey {
        CurveKey {
            time,
            value,
            in_tangent,
            out_tangent,
        }
    }

    /// A key with flat (zero) tangents: an ease in and out.
    pub const fn flat(time: f32, value: f32) -> CurveKey {
        CurveKey::new(time, value, 0.0, 0.0)
    }
}

/// Why a key list is not a valid curve.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CurveError {
    /// No keys.
    Empty,
    /// A time or a value is NaN or infinite, at this index.
    NotFinite(usize),
    /// CurveKey `i` is not later than the key before it.
    NotIncreasing(usize),
}

/// A keyframe curve over a borrowed slice of keys. `Copy`, `const`-friendly.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Curve<'a> {
    keys: &'a [CurveKey],
    pre: Wrap,
    post: Wrap,
}

impl<'a> Curve<'a> {
    pub const fn new(keys: &'a [CurveKey], pre: Wrap, post: Wrap) -> Curve<'a> {
        Curve { keys, pre, post }
    }

    pub const fn keys(&self) -> &'a [CurveKey] {
        self.keys
    }

    pub const fn pre(&self) -> Wrap {
        self.pre
    }

    pub const fn post(&self) -> Wrap {
        self.post
    }

    /// The time of the first key and of the last (0 and 0 for no keys).
    pub fn span(&self) -> (f32, f32) {
        match (self.keys.first(), self.keys.last()) {
            (Some(f), Some(l)) => (f.time, l.time),
            _ => (0.0, 0.0),
        }
    }

    /// Check that the keys are finite and in strictly increasing time (what
    /// [`evaluate`](Curve::evaluate) assumes). Tangents may be infinite
    /// (steps) but not NaN.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn validate(&self) -> Result<(), CurveError> {
        if self.keys.is_empty() {
            return Err(CurveError::Empty);
        }
        let finite = |v: f32| v.is_finite();
        for (i, k) in self.keys.iter().enumerate() {
            if !finite(k.time)
                || !finite(k.value)
                || k.in_tangent.is_nan()
                || k.out_tangent.is_nan()
            {
                return Err(CurveError::NotFinite(i));
            }
            if i > 0 && !is_greater(k.time, self.keys[i - 1].time) {
                return Err(CurveError::NotIncreasing(i));
            }
        }
        Ok(())
    }

    /// The value at `t`. No keys give 0, one key its value.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn evaluate(&self, t: f32) -> f32 {
        eval_with(self.keys.len(), |i| self.keys[i], self.pre, self.post, t)
    }
}

/// [`Curve::evaluate`] over `n` keys that `key` gives.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn eval_with(
    n: usize,
    key: impl Fn(usize) -> CurveKey,
    pre: Wrap,
    post: Wrap,
    t: f32,
) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let (first, last) = (key(0), key(n - 1));
    if n == 1 || t.is_nan() {
        return first.value;
    }
    // One call site: `wrap_time` is a copy of its own in the binary.
    let t = if t < first.time || t > last.time {
        let mode = if t < first.time { pre } else { post };
        wrap_time(t, first.time, last.time, mode)
    } else {
        t
    };
    if t >= last.time {
        return last.value;
    }
    // key(lo).time <= t < key(hi).time.
    let (mut lo, mut hi) = (0, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if key(mid).time <= t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hermite(&key(lo), &key(hi), t)
}

/// `t` brought inside `[first, last]` by `mode`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn wrap_time(t: f32, first: f32, last: f32, mode: Wrap) -> f32 {
    let span = last - first;
    match mode {
        Wrap::Clamp => {
            if t < first {
                first
            } else {
                last
            }
        }
        _ if !is_greater(span, 0.0) => first,
        Wrap::Loop => first + repeat(t - first, span),
        Wrap::PingPong => {
            let u = repeat(t - first, 2.0 * span);
            first + if u > span { 2.0 * span - u } else { u }
        }
    }
}

/// The Hermite segment from `k0` to `k1` at `t` (`k0.time <= t < k1.time`).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn hermite(k0: &CurveKey, k1: &CurveKey, t: f32) -> f32 {
    let dt = k1.time - k0.time;
    let stepped = abs(k0.out_tangent) == f32::INFINITY || abs(k1.in_tangent) == f32::INFINITY;
    if !is_greater(dt, 0.0) || stepped {
        return k0.value;
    }
    let s = (t - k0.time) / dt;
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    h00 * k0.value + h10 * dt * k0.out_tangent + h01 * k1.value + h11 * dt * k1.in_tangent
}

/// Give every key the smooth tangent through its neighbours: the slope from
/// the previous key to the next (a central difference over uneven spacing,
/// Catmull-Rom's rule), and flat (0) at the first and last key so the curve
/// eases in and out of its ends. Both tangents of a key are set. Fewer than
/// two keys are left alone.
pub fn auto_tangents(keys: &mut [CurveKey]) {
    let n = keys.len();
    if n < 2 {
        return;
    }
    for i in 0..n {
        let m = if i == 0 || i + 1 == n {
            0.0
        } else {
            (keys[i + 1].value - keys[i - 1].value) / (keys[i + 1].time - keys[i - 1].time)
        };
        keys[i].in_tangent = m;
        keys[i].out_tangent = m;
    }
}
