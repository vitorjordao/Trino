//! Accurate sine, cosine and arctangent for the rotation helpers (issue #183).
//!
//! [`math3d::sin`](crate::math3d::sin) and [`atan2`](crate::math3d::atan2) are
//! built for a raster: about 1e-3 and 5e-3 of error, which is a third of a
//! degree. A rotation that is composed, converted to Euler angles and back, or
//! interpolated for a second needs the f32 limit instead, so the quaternion and
//! angle helpers use these. They are the Taylor series of the definitions, cut
//! where the next term is below f32's last bit, with a fixed operation order
//! and no division but the one in the arctangent's reduction: bit-identical on
//! every target, like the rest of the core's math. Not public: the engine's
//! trigonometry stays the two functions in `math3d`.

use core::f32::consts::{FRAC_1_PI, FRAC_PI_2, FRAC_PI_4, PI};

use crate::math3d::to_i32;

/// `pi` split for Cody-Waite reduction: `PI_HI` has 8 significant bits, so
/// `k * PI_HI` is exact for `|k| < 2^16`, and `PI_LO` is the rest.
const PI_HI: f32 = 3.140625;
const PI_LO: f32 = 9.676_536e-4;

/// `sqrt(x)` within 1 ulp of the correctly rounded result for normal `x`
/// (measured over the grid of the tests; `0` for `x <= 0` or a NaN): the same
/// reciprocal-root bit trick as [`math3d::sqrt`](crate::math3d::sqrt), with
/// three Newton steps instead of two and a last correction on the root
/// itself, so a normalized vector is unit length to 1e-7, not 5e-6. The raster's
/// `sqrt` stays as it is: changing it would change every recorded hash.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn sqrt(x: f32) -> f32 {
    if !crate::scalar::is_greater(x, 0.0) {
        return 0.0;
    }
    let mut y = f32::from_bits(0x5f37_59df_u32.wrapping_sub(x.to_bits() >> 1));
    y *= 1.5 - 0.5 * x * y * y;
    y *= 1.5 - 0.5 * x * y * y;
    y *= 1.5 - 0.5 * x * y * y;
    let r = x * y;
    r + 0.5 * y * (x - r * r)
}

#[inline]
fn abs(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

/// `(sin x, cos x)` for `x` in radians, for `|x| < 1e5` (past that the
/// reduction runs out of bits; a NaN or an infinity gives NaNs). Each is
/// within 3 ulp of the correctly rounded result wherever its magnitude is at
/// least 0.5, and within 2.03e-7 (under 2 ulp of 1.0) of the true value
/// everywhere: near a zero the error stays that small in absolute terms, so
/// it is no longer a few ulp of a result that is itself tiny.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn sin_cos(x: f32) -> (f32, f32) {
    // x = k * pi + r with r in [-pi/2, pi/2]; sin and cos change sign with
    // the parity of k.
    let k = to_i32(x * FRAC_1_PI + if x < 0.0 { -0.5 } else { 0.5 });
    let kf = k as f32;
    let r = (x - kf * PI_HI) - kf * PI_LO;
    let r2 = r * r;
    // sin r = r (1 - r^2/3! + r^4/5! - r^6/7! + r^8/9! - r^10/11!)
    let s = r
        * (1.0
            + r2 * (-1.0 / 6.0
                + r2 * (1.0 / 120.0
                    + r2 * (-1.0 / 5040.0 + r2 * (1.0 / 362_880.0 + r2 * (-1.0 / 39_916_800.0))))));
    // cos r = 1 - r^2/2! + r^4/4! - r^6/6! + r^8/8! - r^10/10! + r^12/12!
    let c = 1.0
        + r2 * (-0.5
            + r2 * (1.0 / 24.0
                + r2 * (-1.0 / 720.0
                    + r2 * (1.0 / 40_320.0
                        + r2 * (-1.0 / 3_628_800.0 + r2 * (1.0 / 479_001_600.0))))));
    if k & 1 != 0 { (-s, -c) } else { (s, c) }
}

/// `atan(u)` for `0 <= u <= tan(pi/8)`: the Taylor series to `u^15`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn atan_small(u: f32) -> f32 {
    let s = u * u;
    u * (1.0
        + s * (-1.0 / 3.0
            + s * (1.0 / 5.0
                + s * (-1.0 / 7.0
                    + s * (1.0 / 9.0 + s * (-1.0 / 11.0 + s * (1.0 / 13.0 + s * (-1.0 / 15.0))))))))
}

/// `atan(a)` for `0 <= a <= 1`, reduced by `atan(a) = pi/4 - atan((1-a)/(1+a))`
/// when `a` is past `tan(pi/8)`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn atan_unit(a: f32) -> f32 {
    if a > 0.414_213_57 {
        FRAC_PI_4 - atan_small((1.0 - a) / (1.0 + a))
    } else {
        atan_small(a)
    }
}

/// `atan2(y, x)` in `(-pi, pi]`, within 3 ulp of the correctly rounded result
/// (measured over the grid of the tests); `atan2(0, 0)` is 0.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn atan2(y: f32, x: f32) -> f32 {
    let (ax, ay) = (abs(x), abs(y));
    if ax == 0.0 && ay == 0.0 {
        return 0.0;
    }
    let mut r = if ay <= ax {
        atan_unit(ay / ax)
    } else {
        FRAC_PI_2 - atan_unit(ax / ay)
    };
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 { -r } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distance between two finite floats in representable steps (0 for
    /// equal values, with `-0.0 == 0.0`): the error in ulps of the result.
    fn ulp_distance(a: f32, b: f32) -> u32 {
        // Map the bits onto a line where neighbours differ by one.
        fn key(f: f32) -> i64 {
            let b = f.to_bits();
            if b & 0x8000_0000 != 0 {
                -((b & 0x7fff_ffff) as i64)
            } else {
                b as i64
            }
        }
        (key(a) - key(b)).unsigned_abs() as u32
    }

    /// A deterministic integer generator (a 32-bit linear congruential one):
    /// the same inputs on every host, from no platform function.
    struct Lcg(u32);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0 >> 8
        }

        /// A float in `[1, 2)` with a random 23-bit mantissa, scaled by `2^e`
        /// with `e` in `[-lo, hi]` and a random sign.
        fn float(&mut self, lo: i32, hi: i32) -> f32 {
            let mantissa = f32::from_bits(0x3f80_0000 | (self.next() & 0x7f_ffff));
            let e = (self.next() % (lo + hi + 1) as u32) as i32 - lo;
            let v = mantissa * pow2(e);
            if self.next() & 1 == 0 { v } else { -v }
        }
    }

    /// `2^e` for `|e| < 100`, by multiplication: exact, no `powi`.
    fn pow2(e: i32) -> f32 {
        let mut v = 1.0f32;
        for _ in 0..e.unsigned_abs() {
            v *= if e < 0 { 0.5 } else { 2.0 };
        }
        v
    }

    #[test]
    fn sin_cos_match_std_to_a_few_ulps() {
        // `i * 0.0123` is one IEEE multiplication: the same x on every host.
        // The reference is f64 rounded to f32 (the correctly rounded result,
        // barring a tie within 1e-16 of a rounding boundary), so the platform
        // f32 libm is not in the test at all. Measured worst case over this
        // grid: 2.027e-7 absolute (1.7 ulp of 1.0); 3 ulp where the result is
        // at least 0.5 in magnitude. Near a zero a tiny result carries the
        // same absolute error, which is many ulp of itself, so the bound
        // there is the absolute one.
        let mut worst = 0.0f64;
        let mut worst_ulp = 0u32;
        for i in -20_000..=20_000 {
            let x = i as f32 * 0.0123;
            let (s, c) = sin_cos(x);
            let (rs, rc) = ((x as f64).sin(), (x as f64).cos());
            for (got, want) in [(s, rs), (c, rc)] {
                worst = worst.max((got as f64 - want).abs());
                if want.abs() >= 0.5 {
                    worst_ulp = worst_ulp.max(ulp_distance(got, want as f32));
                }
            }
        }
        assert!(worst <= 2.03e-7, "worst absolute error {worst:e}");
        assert!(worst_ulp <= 3, "worst error {worst_ulp} ulp");
        assert_eq!(sin_cos(0.0), (0.0, 1.0));
    }

    #[test]
    fn sqrt_matches_std_to_an_ulp_or_two() {
        // Measured worst case over this grid and the generated inputs: 1 ulp
        // of the correctly rounded result.
        let mut worst_ulp = 0u32;
        let mut check = |x: f32| {
            let want = (x as f64).sqrt() as f32;
            worst_ulp = worst_ulp.max(ulp_distance(sqrt(x), want));
        };
        for i in 1..5000 {
            check(i as f32 * 0.0371);
        }
        for x in [1e-6f32, 1e-3, 1.0, 4.0, 1e6, 1e12] {
            check(x);
        }
        let mut g = Lcg(7);
        for _ in 0..20_000 {
            check(abs(g.float(60, 60)));
        }
        assert!(worst_ulp <= 1, "worst error {worst_ulp} ulp");
        assert_eq!((sqrt(0.0), sqrt(-1.0), sqrt(f32::NAN)), (0.0, 0.0, 0.0));
    }

    #[test]
    fn atan2_matches_std_to_a_few_ulps() {
        // Inputs are exact grids and an integer generator (no platform
        // sin/cos), the reference is f64, the error is counted in ulp of the
        // f32 result. Measured worst case: 3 ulp (the old absolute bound of
        // 3e-7 was one ulp near pi, where an ulp is 2.4e-7, and failed on a
        // host whose libm rounded differently).
        let mut worst = 0u32;
        let mut at = (0.0f32, 0.0f32);
        let mut check = |y: f32, x: f32| {
            let want = (y as f64).atan2(x as f64) as f32;
            let d = ulp_distance(atan2(y, x), want);
            if d > worst {
                (worst, at) = (d, (y, x));
            }
        };
        // Every quadrant and both axes, at tiny, unit and large magnitudes.
        for (sy, sx) in [
            (1.0f32, 1.0f32),
            (1e-3, 1e-3),
            (3e2, 3e2),
            (1e-20, 1e-20),
            (1e20, 1e20),
            (1.0, 1e-6),
            (1e-6, 1.0),
            (1.0, 1e6),
            (1e6, 1.0),
        ] {
            for a in -12..=12 {
                for b in -12..=12 {
                    check(a as f32 * sy, b as f32 * sx);
                }
            }
        }
        // Just above and below the negative x axis, where one ulp of the
        // result is 2.4e-7: y = +-2^-k against x = -1.
        for k in 1..60 {
            check(pow2(-k), -1.0);
            check(-pow2(-k), -1.0);
            check(pow2(-k), 1.0);
            check(1.0, pow2(-k));
            check(-1.0, pow2(-k));
        }
        let mut g = Lcg(12345);
        for _ in 0..50_000 {
            check(g.float(20, 20), g.float(20, 20));
        }
        assert!(worst <= 3, "worst error {worst} ulp at (y, x) = {at:?}");
        assert_eq!(atan2(0.0, 0.0), 0.0);
        assert_eq!(atan2(1.0, 0.0), FRAC_PI_2);
        assert_eq!(atan2(-1.0, 0.0), -FRAC_PI_2);
        assert_eq!(atan2(0.0, -1.0), PI);
        assert_eq!(atan2(0.0, 1.0), 0.0);
    }
}
