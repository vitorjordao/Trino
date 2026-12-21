//! Scalar helpers a ported game reaches for every frame (issue #183): `lerp`
//! (clamped and not), `inverse_lerp`, `move_towards`, the angle helpers and
//! `smooth_damp`.
//!
//! Every function is written from its mathematical definition, in `f32`, with
//! no allocation and no libm: only `+ - * /`, comparisons and the core's own
//! bit-defined [`to_i32`](crate::math3d::to_i32), so the PC, the Web, the N64
//! and the 3DS give the same bits. The engine does **not** promise the bits of
//! Unity's `Mathf`: a port held to recorded trajectories keeps its own layer
//! and validates it against vectors recorded in Unity
//! ([`docs/unity/MIGRATING.md`](../../../docs/unity/MIGRATING.md), step 4.2).
//! What differs, on purpose, is listed on each function and in that table.
//!
//! **Angles are radians**, like everything else in the engine (`Mat34`'s
//! Euler angles, `atan2`, a camera's field of view); [`DEG_TO_RAD`] and
//! [`RAD_TO_DEG`] convert at the border of a port.
//!
//! The vector helpers (`project_on_plane`, `signed_angle`, `clamp_magnitude`)
//! are methods of [`Vec3`](crate::Vec3), in [`math3d`](crate::math3d).

use core::f32::consts::{PI, TAU};

use crate::math3d::to_i32;

/// Multiply degrees by this for radians.
pub const DEG_TO_RAD: f32 = PI / 180.0;
/// Multiply radians by this for degrees.
pub const RAD_TO_DEG: f32 = 180.0 / PI;

#[inline]
pub(crate) fn abs(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

/// `a > b`, false when either is a NaN (so `!is_greater` is "not above": a NaN
/// takes the guarded branch). Spelled out so the intent survives clippy.
#[inline]
pub(crate) fn is_greater(a: f32, b: f32) -> bool {
    a > b
}

/// `a < b`, false when either is a NaN.
#[inline]
pub(crate) fn is_less(a: f32, b: f32) -> bool {
    a < b
}

/// `1.0` for `x >= 0` (zero and `-0.0` included) and `-1.0` below it. Unity's
/// `Mathf.Sign(0)` is also 1, and a port that tests `sign == 0` must not;
/// `f32::signum` is 1 for `+0.0` and -1 for `-0.0`. A NaN gives `-1.0`.
#[inline]
pub fn sign(x: f32) -> f32 {
    if x >= 0.0 { 1.0 } else { -1.0 }
}

/// `x` limited to `[0, 1]`; a NaN gives 0.
#[inline]
pub fn clamp01(x: f32) -> f32 {
    if x > 0.0 {
        if x < 1.0 { x } else { 1.0 }
    } else {
        0.0
    }
}

/// The largest whole number not above `x`, as an `f32` (bit-defined: no libm).
/// Values from `2^23` up are whole already and come back unchanged, as does
/// a NaN.
pub fn floor(x: f32) -> f32 {
    if !is_less(abs(x), 8_388_608.0) {
        return x;
    }
    let i = to_i32(x) as f32;
    if i > x { i - 1.0 } else { i }
}

/// `t` wrapped into `[0, len)`: `t - floor(t / len) * len`. `len <= 0` gives 0.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn repeat(t: f32, len: f32) -> f32 {
    if !is_greater(len, 0.0) {
        return 0.0;
    }
    let r = t - floor(t / len) * len;
    // Rounding can land exactly on `len` for a tiny negative `t`.
    if r >= len { 0.0 } else { r }
}

/// `a + (b - a) * t` with `t` limited to `[0, 1]`: `t <= 0` is exactly `a` and
/// `t >= 1` exactly `b`. (Unity's `Mathf.Lerp` clamps too; its unclamped twin is
/// [`lerp_unclamped`].)
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    if t >= 1.0 {
        b
    } else if t > 0.0 {
        a + (b - a) * t
    } else {
        a
    }
}

/// `a + (b - a) * t` for any `t`: it extrapolates.
#[inline]
pub fn lerp_unclamped(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Where `v` sits between `a` and `b`: `(v - a) / (b - a)` limited to `[0, 1]`,
/// the inverse of [`lerp`]. `a == b` gives 0 (there is no "between").
pub fn inverse_lerp(a: f32, b: f32, v: f32) -> f32 {
    if a == b {
        return 0.0;
    }
    clamp01((v - a) / (b - a))
}

/// `current` moved toward `target` by at most `max_delta`, never past it. A
/// negative `max_delta` pushes `current` away from the target, as Unity's
/// `Mathf.MoveTowards` does.
pub fn move_towards(current: f32, target: f32, max_delta: f32) -> f32 {
    let d = target - current;
    if abs(d) <= max_delta {
        target
    } else {
        current + sign(d) * max_delta
    }
}

/// The shortest signed rotation from `current` to `target`, in radians, in
/// `(-pi, pi]`: `delta_angle(0.1, TAU - 0.1)` is `-0.2`, not `TAU - 0.2`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn delta_angle(current: f32, target: f32) -> f32 {
    let d = repeat(target - current, TAU);
    if d > PI { d - TAU } else { d }
}

/// [`move_towards`] along the shortest arc: `current` turned toward `target`
/// by at most `max_delta` radians. It returns `current + delta_angle(..)` once
/// it arrives, which may differ from `target` by a whole turn (the same angle).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn move_towards_angle(current: f32, target: f32, max_delta: f32) -> f32 {
    move_towards(current, current + delta_angle(current, target), max_delta)
}

/// `e^-x` for `x >= 0` as the reciprocal of `e^x`'s Taylor polynomial to
/// `x^6`: about 1e-5 off for `x <= 0.5`, always positive and falling, so a
/// long `dt` makes the spring settle, never blow up.
fn exp_neg(x: f32) -> f32 {
    1.0 / (1.0
        + x * (1.0
            + x * (0.5
                + x * (1.0 / 6.0 + x * (1.0 / 24.0 + x * (1.0 / 120.0 + x * (1.0 / 720.0)))))))
}

/// Move `current` toward `target` like a critically damped spring and return
/// the new position; `velocity` is the spring's state, kept by the caller
/// between frames (start it at 0).
///
/// `smooth_time` is roughly the seconds to arrive (the spring's natural
/// frequency is `2 / smooth_time`, floored at 0.0001 s), `max_speed` caps how
/// far the spring may think the target is (`max_speed * smooth_time`, so the
/// peak speed stays near `max_speed`; `f32::INFINITY` for no cap) and `dt` is
/// the step. The step is the exact solution of the spring over `dt`, with `e^-x`
/// by [`exp_neg`]'s polynomial, so it gives the same answer for one `dt` of 0.1
/// as for ten of 0.01 (to that polynomial's error) and is stable for any `dt`.
/// It never overshoots: a step that would cross `target` lands on it and zeroes
/// the velocity. `dt <= 0` or a NaN changes nothing.
///
/// Unity's `Mathf.SmoothDamp` is the same spring with a different
/// approximation of the exponential: the two agree to about three digits.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn smooth_damp(
    current: f32,
    target: f32,
    velocity: &mut f32,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> f32 {
    if !is_greater(dt, 0.0) {
        return current;
    }
    let smooth_time = if smooth_time > 0.0001 {
        smooth_time
    } else {
        0.0001
    };
    let omega = 2.0 / smooth_time;
    let decay = exp_neg(omega * dt);
    // How far the spring may see the target.
    let max_change = if max_speed > 0.0 {
        max_speed * smooth_time
    } else {
        0.0
    };
    let mut change = current - target;
    if change > max_change {
        change = max_change;
    } else if change < -max_change {
        change = -max_change;
    }
    let goal = current - change;
    // d(t) = (d0 + (v0 + w d0) t) e^-wt, v(t) = (v0 - w (v0 + w d0) t) e^-wt.
    let temp = (*velocity + omega * change) * dt;
    *velocity = (*velocity - omega * temp) * decay;
    let out = goal + (change + temp) * decay;
    if (target - current > 0.0) == (out > target) {
        *velocity = 0.0;
        return target;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_of_zero_is_one() {
        assert_eq!(
            (sign(0.0), sign(-0.0), sign(2.5), sign(-0.1)),
            (1.0, 1.0, 1.0, -1.0)
        );
        assert_eq!(sign(f32::NEG_INFINITY), -1.0);
    }

    #[test]
    fn floor_and_repeat_follow_their_definitions() {
        for (x, want) in [
            (2.5, 2.0),
            (-2.5, -3.0),
            (-3.0, -3.0),
            (0.0, 0.0),
            (-0.25, -1.0),
        ] {
            assert_eq!(floor(x), want, "floor({x})");
        }
        assert_eq!(floor(1.0e9), 1.0e9);
        assert!(floor(f32::NAN).is_nan());
        assert_eq!(repeat(5.5, 2.0), 1.5);
        assert_eq!(repeat(-0.5, 2.0), 1.5);
        assert_eq!(repeat(2.0, 2.0), 0.0);
        assert_eq!(repeat(3.0, 0.0), 0.0);
        assert_eq!(repeat(-1.0e-9, 2.0), 0.0);
    }

    #[test]
    fn lerp_clamps_and_unclamped_does_not() {
        assert_eq!(lerp(10.0, 20.0, 0.25), 12.5);
        assert_eq!(lerp(10.0, 20.0, -3.0), 10.0);
        assert_eq!(lerp(10.0, 20.0, 7.0), 20.0);
        assert_eq!(lerp(10.0, 20.0, f32::NAN), 10.0);
        assert_eq!(lerp(0.1, 0.7, 1.0).to_bits(), 0.7f32.to_bits());
        assert_eq!(lerp_unclamped(10.0, 20.0, 1.5), 25.0);
        assert_eq!(lerp_unclamped(10.0, 20.0, -0.5), 5.0);
    }

    #[test]
    fn inverse_lerp_inverts_lerp_and_clamps() {
        assert_eq!(inverse_lerp(10.0, 20.0, 12.5), 0.25);
        assert_eq!(inverse_lerp(10.0, 20.0, 5.0), 0.0);
        assert_eq!(inverse_lerp(10.0, 20.0, 99.0), 1.0);
        assert_eq!(inverse_lerp(20.0, 10.0, 12.5), 0.75);
        assert_eq!(inverse_lerp(3.0, 3.0, 3.0), 0.0);
        assert_eq!(lerp(2.0, 8.0, inverse_lerp(2.0, 8.0, 5.0)), 5.0);
    }

    #[test]
    fn move_towards_stops_on_the_target() {
        assert_eq!(move_towards(0.0, 10.0, 3.0), 3.0);
        assert_eq!(move_towards(9.0, 10.0, 3.0), 10.0);
        assert_eq!(move_towards(10.0, 10.0, 3.0), 10.0);
        assert_eq!(move_towards(5.0, -10.0, 4.0), 1.0);
        // A negative step pushes away.
        assert_eq!(move_towards(5.0, 10.0, -2.0), 3.0);
        assert_eq!(move_towards(5.0, 5.0, 0.0), 5.0);
    }

    #[test]
    fn delta_angle_takes_the_short_way() {
        let near = |a: f32, b: f32| assert!(abs(a - b) < 1e-6, "{a} vs {b}");
        near(delta_angle(0.1, TAU - 0.1), -0.2);
        near(delta_angle(TAU - 0.1, 0.1), 0.2);
        near(delta_angle(0.0, PI / 2.0), PI / 2.0);
        near(delta_angle(PI / 2.0, 0.0), -PI / 2.0);
        near(delta_angle(0.0, 3.0 * TAU + 0.5), 0.5);
        near(delta_angle(-5.0 * TAU, 0.25), 0.25);
        // Half a turn is +pi, from either side.
        assert_eq!(delta_angle(0.0, PI), PI);
        assert_eq!(delta_angle(1.0, 1.0), 0.0);
    }

    #[test]
    fn move_towards_angle_turns_the_short_way_and_stops() {
        let near = |a: f32, b: f32| assert!(abs(a - b) < 1e-6, "{a} vs {b}");
        // From 350 degrees to 10: the short way is up through 0.
        let from = 350.0 * DEG_TO_RAD;
        let to = 10.0 * DEG_TO_RAD;
        near(
            move_towards_angle(from, to, 5.0 * DEG_TO_RAD),
            355.0 * DEG_TO_RAD,
        );
        near(move_towards_angle(from, to, 1.0), from + 20.0 * DEG_TO_RAD);
        // From 10 to 350 it goes down through 0.
        near(
            move_towards_angle(to, from, 5.0 * DEG_TO_RAD),
            5.0 * DEG_TO_RAD,
        );
        // Arrived: the same angle, maybe a turn apart.
        near(delta_angle(move_towards_angle(0.5, 0.75, 1.0), 0.75), 0.0);
    }

    #[test]
    fn smooth_damp_settles_without_overshoot() {
        let (mut x, mut v) = (0.0f32, 0.0f32);
        let mut prev = x;
        for _ in 0..600 {
            x = smooth_damp(x, 10.0, &mut v, 0.3, f32::INFINITY, 1.0 / 60.0);
            assert!(x >= prev && x <= 10.0, "x went {prev} -> {x}");
            prev = x;
        }
        assert!(abs(x - 10.0) < 1e-3 && abs(v) < 1e-2, "{x} {v}");
    }

    #[test]
    fn smooth_damp_follows_the_critically_damped_solution() {
        // From rest, d(t) = d0 (1 + w t) e^-wt with w = 2 / smooth_time. At
        // t = 0.3 s with smooth_time 0.3: w t = 2, d = d0 * 3 * e^-2 = 0.40601.
        // Ten steps of 0.03 s must land there (to the exponential's polynomial).
        let (mut x, mut v) = (0.0f32, 0.0f32);
        for _ in 0..10 {
            x = smooth_damp(x, 1.0, &mut v, 0.3, f32::INFINITY, 0.03);
        }
        let want = 1.0 - 3.0 * (-2.0f32).exp();
        assert!(abs(x - want) < 1e-3, "{x} vs {want}");
        // And v(t) = -w^2 t d0 e^-wt: here 1 * (2/0.3)^2 * 0.3 * e^-2 = 1.8045 toward the target.
        let want_v = (2.0f32 / 0.3).powi(2) * 0.3 * (-2.0f32).exp();
        assert!(abs(v - want_v) < 1e-2, "{v} vs {want_v}");
        // One step of 0.3 s gets the same place, because the step is exact.
        let (mut y, mut w) = (0.0f32, 0.0f32);
        y = smooth_damp(y, 1.0, &mut w, 0.3, f32::INFINITY, 0.3);
        assert!(abs(y - x) < 2e-3, "{y} vs {x}");
    }

    #[test]
    fn smooth_damp_caps_the_speed_and_guards_its_input() {
        // max_speed 2 with smooth_time 0.5: the spring sees the target 1.0 away
        // at most, so from far away the first step covers at most 1.0 * (1 - decay-ish)
        // and never a jump of the whole distance.
        let (mut x, mut v) = (0.0f32, 0.0f32);
        x = smooth_damp(x, 1000.0, &mut v, 0.5, 2.0, 0.1);
        assert!(x > 0.0 && x < 0.2, "{x}");
        // dt <= 0 and NaN change nothing.
        let (mut v0, mut v1) = (3.0f32, 3.0f32);
        assert_eq!(smooth_damp(4.0, 9.0, &mut v0, 0.3, 10.0, 0.0), 4.0);
        assert_eq!(smooth_damp(4.0, 9.0, &mut v1, 0.3, 10.0, f32::NAN), 4.0);
        assert_eq!((v0, v1), (3.0, 3.0));
        // A huge dt lands on the target (no blow-up) and stops.
        let mut v = 5.0;
        assert_eq!(
            smooth_damp(0.0, 1.0, &mut v, 0.3, f32::INFINITY, 1000.0),
            1.0
        );
        // The velocity decays with the same factor (about 1e-23 here), so it is
        // rest to the last visible digit, not necessarily the exact 0.
        assert!(v.abs() < 1e-12, "{v}");
        // Already there at rest stays there.
        let mut v = 0.0;
        assert_eq!(smooth_damp(2.0, 2.0, &mut v, 0.3, 5.0, 0.016), 2.0);
    }
}
