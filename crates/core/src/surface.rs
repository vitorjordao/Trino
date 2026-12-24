//! Two fields of the surface material past what a vertex color holds (issue
//! #186, ADR 0065): an emissive brighter than white and a metal value. This
//! is their arithmetic, the reference the PC's shaders are held to
//! (`crates/platform-pc/tests/material_surface.rs`).
//!
//! Both are the PC native profile's and the Web's. The consoles and the
//! PC's console profiles ignore them and draw the frame they always drew:
//! the emissive color at its own 0..=255, no metal.
//!
//! **Emissive strength.** The draw's emissive is `color · strength`, added to
//! the lit color without a cut at white; the texture then multiplies the sum,
//! and only the target cuts it. In the post stack's float target it stays
//! above 1, so bloom sees it.
//!
//! **Metal.** Light that enters a metal is absorbed, so it has no diffuse of
//! its own, and what it reflects takes the metal's color
//! ([`diffuse`], [`highlight`]). The ambient stays: a surface that reflects
//! surroundings of one brightness everywhere, which is what the ambient term
//! stands for, sends back that light times its color, as the diffuse did.

use crate::math::Color;

/// How many times its color a draw's emissive shines
/// ([`crate::ModelParams::emissive_strength`]): sixteenths in one byte, 0 to
/// 15.9375. [`ONE`](Self::ONE), the default, is the color as it is.
///
/// A byte because every draw carries it. The steps lose nothing an 8-bit
/// color keeps: [`split`](Self::split) finds the pair for an HDR color.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EmissiveStrength(pub u8);

impl EmissiveStrength {
    /// The emissive color as it is.
    pub const ONE: EmissiveStrength = EmissiveStrength(16);
    /// The strongest: 15.9375.
    pub const MAX: EmissiveStrength = EmissiveStrength(u8::MAX);

    /// The nearest step to `strength` (clamped to 0..=15.9375; NaN is 0).
    pub const fn new(strength: f32) -> Self {
        // The cast saturates and maps NaN to 0.
        EmissiveStrength((strength * 16.0 + 0.5) as u8)
    }

    /// The factor.
    pub const fn get(self) -> f32 {
        self.0 as f32 / 16.0
    }

    /// The color and strength of an HDR emission (linear factors, 1 =
    /// white): the smallest strength of at least 1 that holds it, the color
    /// what is left. A color within white keeps [`ONE`](Self::ONE).
    pub fn split(rgb: [f32; 3]) -> (Color, EmissiveStrength) {
        let top = rgb[0].max(rgb[1]).max(rgb[2]);
        let s = if top > 1.0 {
            let steps = top * 16.0;
            let whole = steps as u8;
            // Rounded up, so that no channel is cut.
            EmissiveStrength(whole.saturating_add(((whole as f32) < steps) as u8))
        } else {
            Self::ONE
        };
        let c = |v: f32| (v / s.get() * 255.0 + 0.5) as u8;
        (Color::rgb(c(rgb[0]), c(rgb[1]), c(rgb[2])), s)
    }
}

impl Default for EmissiveStrength {
    fn default() -> Self {
        Self::ONE
    }
}

/// What `emissive` at `strength` adds to the lit color (1 = white), before
/// the texture and the fog.
pub fn glow(emissive: Color, strength: EmissiveStrength) -> [f32; 3] {
    [emissive.r, emissive.g, emissive.b].map(|c| c as f32 / 255.0 * strength.get())
}

/// The share of a light's diffuse that a surface of `metal` (0..=255,
/// [`crate::ModelParams::metal`]) keeps.
pub fn diffuse(metal: u8) -> f32 {
    1.0 - metal as f32 / 255.0
}

/// The color of the highlights of a surface of `albedo` (its unlit color
/// times its texture, 0..1): the light's own (white) without metal, times
/// the albedo for a full metal.
pub fn highlight(albedo: [f32; 3], metal: u8) -> [f32; 3] {
    let m = metal as f32 / 255.0;
    albedo.map(|a| 1.0 + (a - 1.0) * m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strength_is_sixteenths_clamped() {
        assert_eq!(EmissiveStrength::new(1.0), EmissiveStrength::ONE);
        assert_eq!(EmissiveStrength::default(), EmissiveStrength::ONE);
        assert_eq!(EmissiveStrength::new(4.0).get(), 4.0);
        assert_eq!(EmissiveStrength::new(0.0).get(), 0.0);
        assert_eq!(EmissiveStrength::new(-3.0).get(), 0.0);
        assert_eq!(EmissiveStrength::new(99.0), EmissiveStrength::MAX);
        assert_eq!(EmissiveStrength::new(f32::NAN).get(), 0.0);
        assert_eq!(EmissiveStrength::MAX.get(), 15.9375);
        for b in 0..=u8::MAX {
            assert_eq!(EmissiveStrength::new(EmissiveStrength(b).get()).0, b);
        }
    }

    #[test]
    fn split_keeps_an_hdr_color_within_a_byte_step_of_its_strength() {
        let (c, s) = EmissiveStrength::split([1.0, 0.5, 0.0]);
        assert_eq!((c, s), (Color::rgb(255, 128, 0), EmissiveStrength::ONE));
        assert_eq!(
            EmissiveStrength::split([4.0, 2.0, 0.0]),
            (Color::rgb(255, 128, 0), EmissiveStrength::new(4.0))
        );
        for hdr in [[1.5, 0.5, 0.1], [2.71, 2.7, 0.03], [1.001, 0.2, 1.0]] {
            let (c, s) = EmissiveStrength::split(hdr);
            for (g, want) in glow(c, s).iter().zip(hdr) {
                assert!((g - want).abs() <= s.get() / 255.0, "{hdr:?}: {g} {want}");
            }
        }
        // Past the range: the strongest, its brightest channel at white.
        assert_eq!(
            EmissiveStrength::split([40.0, 0.0, 0.0]),
            (Color::rgb(255, 0, 0), EmissiveStrength::MAX)
        );
    }

    #[test]
    fn metal_trades_the_diffuse_for_a_colored_highlight() {
        assert_eq!(diffuse(0), 1.0);
        assert_eq!(diffuse(255), 0.0);
        let gold = [1.0, 0.75, 0.25];
        assert_eq!(highlight(gold, 0), [1.0; 3]);
        assert_eq!(highlight(gold, 255), gold);
    }
}
