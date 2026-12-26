//! What a surface mirrors of its surroundings under the linear-light tier
//! (issue #237, ADR 0069): the CPU reference of `lin_mirror` in
//! `linear.wgsl`.
//!
//! The surroundings are three colors by height, and the surface is the
//! microfacet model of the glTF 2.0 specification (appendix B: the GGX
//! distribution, Smith's masking, Schlick's Fresnel). Over a light that
//! changes with height alone, the reflection needs three numbers of the
//! lobe the surface gathers light with: how much it gathers, its mean
//! direction and how wide it is around the horizon. The short formulas here
//! are fits to those integrals, made for this engine;
//! `crates/core/tests/reflection.rs` integrates the model and holds them to
//! it.

use crate::lit::Ambient;
use crate::math::Vec3;
use crate::math3d::sqrt;
use crate::post::exp2;
use crate::sky_table::SkyTable;

/// The share of the light a surface that is no metal mirrors when seen
/// head-on (an index of refraction of 1.5).
pub const DIELECTRIC_F0: f32 = 0.04;

/// The brightest light [`Reflection::finite`] lets a surface mirror: with
/// the rest of the frame's light on top it still fits the 16-bit floats the
/// post stack draws into.
pub const BRIGHTEST: f32 = 32768.0;

/// The surroundings a [`crate::lit::LinearLight`]'s surfaces mirror, in
/// linear light: `sky` straight up, `horizon`, `ground` straight down, mixed
/// linearly in the direction's height between them.
///
/// Every lit draw mirrors them by its gloss, its metal and the angle it is
/// seen at: a metal in its own color, anything else 4 % head-on and more at
/// grazing angles.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Reflection {
    pub sky: Vec3,
    pub horizon: Vec3,
    pub ground: Vec3,
    /// Multiplies the three colors. 0, the default, is off: nothing is
    /// mirrored, the picture is the one without it. Up to 1 it also takes a
    /// metal's share of the ambient away, which stands in for the reflection
    /// it doesn't have.
    pub strength: f32,
    /// How far the share of the light a surface mirrors goes from the
    /// split sum of [`Lobe`] (0, the default) to [`grazing_share`] (1), a
    /// stronger rim measured on a widely used renderer (issue #247, ADR
    /// 0083). The direction and the blur stay the lobe's.
    pub grazing: f32,
}

impl Reflection {
    pub const OFF: Reflection = Reflection {
        sky: Vec3::ZERO,
        horizon: Vec3::ZERO,
        ground: Vec3::ZERO,
        strength: 0.0,
        grazing: 0.0,
    };

    /// The ambient's own colors, up, across and down, at full strength: a
    /// start for a scene that has no others. Exact for
    /// [`Ambient::Flat`] and [`Ambient::Trilight`]; harmonics hold light
    /// that was already spread, so theirs is paler than the sky it came
    /// from.
    pub fn from_ambient(ambient: &Ambient) -> Reflection {
        let at = |x, y, z| ambient.eval(Vec3::new(x, y, z));
        Reflection {
            sky: at(0.0, 1.0, 0.0),
            horizon: (at(1.0, 0.0, 0.0)
                + at(-1.0, 0.0, 0.0)
                + at(0.0, 0.0, 1.0)
                + at(0.0, 0.0, -1.0))
                * 0.25,
            ground: at(0.0, -1.0, 0.0),
            strength: 1.0,
            grazing: 0.0,
        }
    }

    pub fn is_on(&self) -> bool {
        self.strength > 0.0
    }

    /// With every number that is not finite as 0, no color past
    /// [`BRIGHTEST`] once multiplied by the strength (the product could
    /// leave `f32`, and what does draws black), and [`Reflection::OFF`] when
    /// it is off, whatever its colors.
    pub fn finite(&self) -> Reflection {
        if !self.strength.is_finite() || self.strength <= 0.0 {
            return Reflection::OFF;
        }
        // Under a tiny strength, still small enough to subtract two colors.
        let most = (BRIGHTEST / self.strength).min(1e38);
        let f = |v: f32| {
            if v.is_finite() {
                v.clamp(-most, most)
            } else {
                0.0
            }
        };
        let v3 = |v: Vec3| Vec3::new(f(v.x), f(v.y), f(v.z));
        Reflection {
            sky: v3(self.sky),
            horizon: v3(self.horizon),
            ground: v3(self.ground),
            strength: self.strength,
            grazing: f(self.grazing).clamp(0.0, 1.0),
        }
    }

    /// How much of the ambient a surface of `metal` 0..1 still scatters: a
    /// metal scatters none, and keeps what the reflection doesn't replace.
    pub fn ambient_kept(&self, metal: f32) -> f32 {
        1.0 - metal * self.strength.clamp(0.0, 1.0)
    }

    /// The light the surface of unit normal `n`, seen from the unit
    /// direction `v`, mirrors. `f0`: the color it mirrors head-on
    /// ([`head_on`]) at this `metal`, which only `grazing` reads again.
    pub fn mirrored(&self, n: Vec3, v: Vec3, gloss: f32, f0: Vec3, metal: f32) -> Vec3 {
        self.mirrored_by(None, n, v, gloss, f0, metal)
    }

    /// [`mirrored`](Self::mirrored) with a `table` in the place of the three
    /// colors ([`crate::lit::LinearLight::sky_table`]). It is read by the
    /// gloss and by the height of the lobe's mean direction, which leans to
    /// the normal as the surface is matte and seen from the side; `grazing`
    /// takes that height, too, to the plain mirrored eye's.
    pub fn mirrored_by(
        &self,
        table: Option<&SkyTable>,
        n: Vec3,
        v: Vec3,
        gloss: f32,
        f0: Vec3,
        metal: f32,
    ) -> Vec3 {
        let nv = n.dot(v).clamp(0.0, 1.0);
        let l = Lobe::new(nv, gloss);
        // The heights of the normal and of the mirrored eye.
        let y = l.along_normal * n.y + l.along_mirror * (2.0 * nv * n.y - v.y);
        let wide = sqrt(y * y * l.steep + l.width * l.width);
        let light = match table {
            Some(t) => {
                let (an, am) = (l.along_normal, l.along_mirror);
                let mean = y / sqrt(an * an + am * am + 2.0 * an * am * nv);
                let eye = 2.0 * nv * n.y - v.y;
                let l = t.at(mean + (eye - mean) * self.grazing, 1.0 - gloss);
                // As `finite` keeps the colors.
                let most = BRIGHTEST / self.strength.max(1e-30);
                Vec3::new(l.x.min(most), l.y.min(most), l.z.min(most))
            }
            None => {
                self.horizon
                    + (self.sky - self.horizon) * ((wide + y) * 0.5)
                    + (self.ground - self.horizon) * ((wide - y) * 0.5)
            }
        };
        let k = |light: f32, f0: f32| {
            let mut share = f0 * l.scale + l.bias;
            if self.grazing > 0.0 {
                share += (grazing_share(f0, nv, gloss, metal) - share) * self.grazing;
            }
            (light * share * self.strength).max(0.0)
        };
        Vec3::new(k(light.x, f0.x), k(light.y, f0.y), k(light.z, f0.z))
    }
}

impl Default for Reflection {
    fn default() -> Self {
        Reflection::OFF
    }
}

/// The color a surface mirrors head-on: [`DIELECTRIC_F0`], toward its albedo
/// as it is a metal.
pub fn head_on(albedo: Vec3, metal: f32) -> Vec3 {
    let d = Vec3::ONE * DIELECTRIC_F0;
    d + (albedo - d) * metal
}

/// The share of the light around it a surface mirrors under
/// [`Reflection::grazing`]: `(f0 + (edge − f0)·(1 − n·v)⁴) / (1 + α²)`,
/// where `edge = min(1, gloss + 1 − 0.96·(1 − metal))` and `α = (1 − gloss)²`.
///
/// The numerator is the law measured in issue #247 (for what is no metal:
/// 4 % head-on and `gloss` more at the rim). `1 / (1 + α²)` is the part of a
/// GGX lobe seen head-on that leaves the surface: the distribution's
/// cumulative (Walter et al. 2007, equation 35) at the 45 degrees past which
/// a facet throws the light back into it.
pub fn grazing_share(f0: f32, nv: f32, gloss: f32, metal: f32) -> f32 {
    let gloss = gloss.clamp(0.0, 1.0);
    let edge = (gloss + 1.0 - (1.0 - DIELECTRIC_F0) * (1.0 - metal)).min(1.0);
    let x = 1.0 - nv.clamp(0.0, 1.0);
    let x2 = x * x;
    let r = 1.0 - gloss;
    let a = r * r;
    (f0 + (edge - f0) * (x2 * x2)) / (1.0 + a * a)
}

/// The light a surface gathers toward the eye by reflection, summed up. Its
/// roughness is `1 − gloss`, the distribution's α its square (the glTF
/// specification's own convention).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lobe {
    /// Under a light of 1 everywhere the surface mirrors `f0·scale + bias`
    /// (the split of Karis 2013).
    pub scale: f32,
    pub bias: f32,
    /// The mean of the directions the light comes from: this much of the
    /// normal and this much of the mirrored eye direction.
    pub along_normal: f32,
    pub along_mirror: f32,
    /// How far around the horizon the lobe blurs the change from sky to
    /// ground: the mean of `|y|` over it is `√(steep · mean² + width²)`.
    pub width: f32,
    /// See `width`: less than 1 as the lobe leaves the horizon behind.
    pub steep: f32,
}

impl Lobe {
    /// For the cosine `nv` between the normal and the eye, 0..1, and a gloss
    /// of 0..1. At a gloss of 1 it is a mirror.
    pub fn new(nv: f32, gloss: f32) -> Lobe {
        let r = 1.0 - gloss.clamp(0.0, 1.0);
        let a = r * r;
        let bias = exp2(nv * (-5.849 - 9.317 * nv) + r * (-2.028 + 10.336 * nv - 7.155 * r));
        let whole = 1.0
            - a * (1.433 - 2.362 * nv - 2.068 * r + 6.279 * r * nv - 0.245 * nv * nv
                + a * (1.013 - 3.366 * nv));
        Lobe {
            scale: whole - bias,
            bias,
            along_normal: a * ((2.636 - 2.601 * nv) * (1.0 - r) + 0.629 * r),
            along_mirror: (1.0 - a) * (1.0 + a * (0.548 * nv - 0.602)),
            width: r * (0.613 - 0.157 * r),
            steep: 1.0 - 0.497 * a,
        }
    }
}
