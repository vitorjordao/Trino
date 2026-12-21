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

/// `sqrt(x)` to about one ulp (`0` for `x <= 0` or a NaN): the same
/// reciprocal-root bit trick as [`math3d::sqrt`](crate::math3d::sqrt), with
/// three Newton steps instead of two and a last correction on the root
/// itself, so a normalized vector is unit length to 1e-7, not 5e-6. The raster's
/// `sqrt` stays as it is: changing it would change every recorded hash.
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

/// `(sin x, cos x)` for `x` in radians, accurate to a few ulps for
/// `|x| < 1e5` (past that the reduction runs out of bits; a NaN or an
/// infinity gives NaNs).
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
fn atan_unit(a: f32) -> f32 {
    if a > 0.414_213_57 {
        FRAC_PI_4 - atan_small((1.0 - a) / (1.0 + a))
    } else {
        atan_small(a)
    }
}

/// `atan2(y, x)` in `(-pi, pi]`, accurate to a few ulps; `atan2(0, 0)` is 0.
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

    #[test]
    fn sin_cos_match_std_to_a_few_ulps() {
        let mut worst = 0.0f32;
        for i in -20_000..=20_000 {
            let x = i as f32 * 0.0123;
            let (s, c) = sin_cos(x);
            worst = worst.max(abs(s - x.sin())).max(abs(c - x.cos()));
        }
        assert!(worst < 3e-7, "worst error {worst}");
        assert_eq!(sin_cos(0.0), (0.0, 1.0));
    }

    #[test]
    fn sqrt_matches_std_to_an_ulp_or_two() {
        let mut worst = 0.0f32;
        for i in 1..5000 {
            let x = i as f32 * 0.0371;
            worst = worst.max(abs(sqrt(x) - x.sqrt()) / x.sqrt());
        }
        for x in [1e-6f32, 1e-3, 1.0, 4.0, 1e6, 1e12] {
            worst = worst.max(abs(sqrt(x) - x.sqrt()) / x.sqrt());
        }
        assert!(worst < 3e-7, "worst relative error {worst}");
        assert_eq!((sqrt(0.0), sqrt(-1.0), sqrt(f32::NAN)), (0.0, 0.0, 0.0));
    }

    #[test]
    fn atan2_matches_std_to_a_few_ulps() {
        let mut worst = 0.0f32;
        for i in 0..2000 {
            let a = i as f32 / 2000.0 * 2.0 * PI - PI;
            for r in [1e-3f32, 1.0, 3e2] {
                let (y, x) = (a.sin() * r, a.cos() * r);
                worst = worst.max(abs(atan2(y, x) - y.atan2(x)));
            }
        }
        assert!(worst < 3e-7, "worst error {worst}");
        assert_eq!(atan2(0.0, 0.0), 0.0);
        assert_eq!(atan2(1.0, 0.0), FRAC_PI_2);
        assert_eq!(atan2(-1.0, 0.0), -FRAC_PI_2);
        assert_eq!(atan2(0.0, -1.0), PI);
        assert_eq!(atan2(0.0, 1.0), 0.0);
    }
}
