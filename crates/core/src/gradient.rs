//! Color gradients: color keys and alpha keys, blended or stepped (issue #183).
//!
//! A [`Gradient`] maps a time in `[0, 1]` (or any range the keys use) to a
//! [`Color`]: a particle's tint over its life, a health bar's green to red, a
//! sky over the hours of a day. Like [`Curve`](crate::curve::Curve) it borrows
//! slices, so a gradient is `const` game data and nothing allocates.
//!
//! Color and alpha are separate key lists, as in Unity's `Gradient`: the RGB
//! of a [`ColorKey`] and the alpha of an [`AlphaKey`] each follow their own
//! times. Keys must be in increasing time. Before the first key and after the
//! last, the end key's value holds. A list with no keys is white (colors) or
//! opaque (alphas).
//!
//! - [`GradientMode::Blend`]: between two keys each channel is interpolated
//!   linearly in `f32` and rounded to the nearest 8-bit value (half up).
//! - [`GradientMode::Fixed`]: the value steps: each key's value holds from the
//!   previous key's time up to its own time (a time exactly on a key reads
//!   that key), and the last key's holds from there on.
//!
//! Only `+ - * /`, comparisons and the core's bit-defined float-to-int
//! conversion: the same bytes on every target.

use crate::math::Color;
use crate::math3d::to_i32;
use crate::scalar::is_greater;

/// How a [`Gradient`] moves between keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GradientMode {
    /// Interpolate linearly.
    #[default]
    Blend,
    /// Hold each key's value until the next key's time (see the module docs).
    Fixed,
}

/// A color at a time. The `a` of the color is ignored: alpha has its own keys.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ColorKey {
    pub time: f32,
    pub color: Color,
}

impl ColorKey {
    pub const fn new(time: f32, color: Color) -> ColorKey {
        ColorKey { time, color }
    }
}

/// An alpha (0 transparent, 255 opaque) at a time.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AlphaKey {
    pub time: f32,
    pub alpha: u8,
}

impl AlphaKey {
    pub const fn new(time: f32, alpha: u8) -> AlphaKey {
        AlphaKey { time, alpha }
    }
}

/// A color gradient over borrowed key slices. `Copy`, `const`-friendly.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Gradient<'a> {
    colors: &'a [ColorKey],
    alphas: &'a [AlphaKey],
    mode: GradientMode,
}

impl<'a> Gradient<'a> {
    pub const fn new(
        colors: &'a [ColorKey],
        alphas: &'a [AlphaKey],
        mode: GradientMode,
    ) -> Gradient<'a> {
        Gradient {
            colors,
            alphas,
            mode,
        }
    }

    pub const fn colors(&self) -> &'a [ColorKey] {
        self.colors
    }

    pub const fn alphas(&self) -> &'a [AlphaKey] {
        self.alphas
    }

    pub const fn mode(&self) -> GradientMode {
        self.mode
    }

    /// The color at `t`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn evaluate(&self, t: f32) -> Color {
        let (r, g, b) = self.rgb(t);
        Color::rgba(r, g, b, self.alpha(t))
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn rgb(&self, t: f32) -> (u8, u8, u8) {
        let k = self.colors;
        let c = |i: usize| k[i].color;
        let Some((i, j, f)) = segment(k.len(), &|i| k[i].time, t, self.mode) else {
            return (255, 255, 255);
        };
        let (a, b) = (c(i), c(j));
        (mix(a.r, b.r, f), mix(a.g, b.g, f), mix(a.b, b.b, f))
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn alpha(&self, t: f32) -> u8 {
        let k = self.alphas;
        match segment(k.len(), &|i| k[i].time, t, self.mode) {
            Some((i, j, f)) => mix(k[i].alpha, k[j].alpha, f),
            None => 255,
        }
    }
}

/// Which two keys `t` lies between and how far (`0..1`) from the first, for
/// `n` keys with times `time(i)`; `None` for no keys. Outside the keys, and
/// in `Fixed` mode, both indices are the same key.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn segment(
    n: usize,
    time: &dyn Fn(usize) -> f32,
    t: f32,
    mode: GradientMode,
) -> Option<(usize, usize, f32)> {
    if n == 0 {
        return None;
    }
    if !is_greater(t, time(0)) {
        // Before the first key, on it, or NaN.
        return Some((0, 0, 0.0));
    }
    if t >= time(n - 1) {
        return Some((n - 1, n - 1, 0.0));
    }
    // time(lo) < t <= time(hi) throughout the search.
    let (mut lo, mut hi) = (0, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if time(mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (t0, t1) = (time(lo), time(hi));
    match mode {
        // The first key at or after `t`.
        GradientMode::Fixed => Some((hi, hi, 0.0)),
        GradientMode::Blend => {
            let span = t1 - t0;
            let f = if span > 0.0 { (t - t0) / span } else { 0.0 };
            Some((lo, hi, f))
        }
    }
}

/// `a + (b - a) * f` rounded half up to a byte.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn mix(a: u8, b: u8, f: f32) -> u8 {
    if f == 0.0 {
        return a;
    }
    let (a, b) = (a as i32 as f32, b as i32 as f32);
    let v = to_i32(a + (b - a) * f + 0.5);
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}
