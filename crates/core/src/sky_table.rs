//! A reflected sky as a table (issue #299, ADR 0089): what a surface of any
//! gloss gathers around a mirrored direction of any height, worked out once
//! and read once per pixel by the linear-light tier.
//!
//! Three colors ([`crate::reflection::Reflection`]) can't hold a sky that is bright in a
//! thin band at the horizon; this holds any sky that changes with height
//! alone.
//!
//! ```
//! use trino_core::{Vec3, lit::SkyTable};
//! // At the load: a white band over a blue sky and a dark ground.
//! let sky = SkyTable::bake(&|y: f32| {
//!     let band = (1.0 - y.abs() * 8.0).max(0.0);
//!     let far = if y > 0.0 { Vec3::new(0.1, 0.2, 0.5) } else { Vec3::ONE * 0.05 };
//!     far + (Vec3::ONE - far) * band
//! });
//! # assert_eq!(sky.cells[0][SkyTable::HEIGHTS - 1], Vec3::new(0.1, 0.2, 0.5));
//! ```
//!
//! Where [`Caps::linear_light`](crate::Caps::linear_light) is false (the
//! consoles) nothing reads a table: don't bake one there.
//!
//! ```ignore
//! // At the load:
//! self.sky = r.caps().linear_light.then(|| SkyTable::bake(&painted_sky));
//! // Every frame, before the draws:
//! if let Some(sky) = &self.sky {
//!     light.sky_table = r.push_sky(sky);
//! }
//! r.set_linear_light(Some(&light));
//! ```

use crate::math::Vec3;
use crate::math3d::{cos, sqrt};
use crate::post::pow;
use crate::reflection::BRIGHTEST;

/// The light around a surface by the roughness it is gathered with and the
/// height it comes from, linear. Bake one from a sky ([`bake`](Self::bake))
/// or fill [`cells`](Self::cells) with a table made elsewhere.
///
/// 6 KB: keep it in the game's state or on the heap, not in every light. A
/// frame names it by the [`SkyId`] of [`crate::Renderer::push_sky`].
#[derive(Clone, PartialEq, Debug)]
pub struct SkyTable {
    /// `cells[row][column]`: the light a surface of roughness
    /// [`roughness(row)`](Self::roughness) gathers around the direction
    /// whose height is [`height(column)`](Self::height), averaged over its
    /// lobe. How much of it the surface mirrors is not in it.
    pub cells: [[Vec3; SkyTable::HEIGHTS]; SkyTable::ROUGHNESSES],
}

impl SkyTable {
    /// Columns: heights from straight down to straight up.
    pub const HEIGHTS: usize = 32;
    /// Rows: from a mirror to a matte surface.
    pub const ROUGHNESSES: usize = 16;

    /// The sine of the elevation column `i` holds, −1 to 1: the cube of an
    /// even step, so that half the columns are within 7 degrees of the
    /// horizon, where skies change. The two middle ones are its two sides.
    pub fn height(i: usize) -> f32 {
        let t = 2.0 * i as f32 / (Self::HEIGHTS - 1) as f32 - 1.0;
        t * t * t
    }

    /// The roughness (1 − gloss) row `i` holds: an even step to the power of
    /// 1.5, closer together near a mirror.
    pub fn roughness(i: usize) -> f32 {
        let t = i as f32 / (Self::ROUGHNESSES - 1) as f32;
        t * sqrt(t)
    }

    /// The table of a sky that gives `radiance(y)` from height `y` (the sine
    /// of the elevation, −1 to 1): each cell its average over the GGX lobe
    /// of the cell's roughness, the normal and the eye along the cell's
    /// direction (Karis 2013, "Real Shading in Unreal Engine 4").
    ///
    /// A height with no number (`NaN`) is left out of the averages, and a
    /// debug build panics. Infinity is [`BRIGHTEST`], and less than 0 is 0.
    ///
    /// Half a million calls of `radiance`, with a sine and a square root
    /// each: once, at the load, and only where
    /// [`Caps::linear_light`](crate::Caps::linear_light) is true. On the
    /// consoles [`push_sky`](crate::Renderer::push_sky) takes no table.
    pub fn bake(radiance: &dyn Fn(f32) -> Vec3) -> SkyTable {
        let radiance = &|y: f32| {
            let c = radiance(y);
            debug_assert!(lit(c).is_some(), "the sky at height {y} is NaN");
            c
        };
        SkyTable {
            cells: core::array::from_fn(|row| {
                let r = Self::roughness(row);
                core::array::from_fn(|column| gather(Self::height(column), r, radiance))
            }),
        }
    }

    /// The light a surface of `roughness` gathers around a direction of
    /// height `y`: the table between its cells, as the shader reads it.
    pub fn at(&self, y: f32, roughness: f32) -> Vec3 {
        let y = y.clamp(-1.0, 1.0);
        let t = pow(if y < 0.0 { -y } else { y }, 1.0 / 3.0);
        let t = if y < 0.0 { -t } else { t };
        let x = (t * 0.5 + 0.5) * (Self::HEIGHTS - 1) as f32;
        let r = pow(roughness.clamp(0.0, 1.0), 2.0 / 3.0) * (Self::ROUGHNESSES - 1) as f32;
        let (i, j) = (
            (x as usize).min(Self::HEIGHTS - 2),
            (r as usize).min(Self::ROUGHNESSES - 2),
        );
        let (fx, fr) = (x - i as f32, r - j as f32);
        let row = |j: usize| self.cells[j][i] * (1.0 - fx) + self.cells[j][i + 1] * fx;
        row(j) * (1.0 - fr) + row(j + 1) * fr
    }

    /// With every `NaN`, or number under 0, as 0, and none past
    /// [`BRIGHTEST`], infinity included. What a renderer keeps.
    pub fn finite(&self) -> SkyTable {
        let f = |v: f32| {
            if v.is_nan() {
                0.0
            } else {
                v.clamp(0.0, BRIGHTEST)
            }
        };
        SkyTable {
            cells: self
                .cells
                .map(|row| row.map(|c| Vec3::new(f(c.x), f(c.y), f(c.z)))),
        }
    }
}

/// Directions a cell averages.
const SAMPLES: u32 = 1024;

/// A sample as light: 0 to [`BRIGHTEST`]; `None` for one with a `NaN`.
fn lit(c: Vec3) -> Option<Vec3> {
    let f = |v: f32| v.clamp(0.0, BRIGHTEST);
    let nan = c.x.is_nan() || c.y.is_nan() || c.z.is_nan();
    (!nan).then(|| Vec3::new(f(c.x), f(c.y), f(c.z)))
}

/// `radiance` over the GGX lobe of `roughness` around a direction of height
/// `y`, weighed by the cosine. Samples of `NaN` don't count; black when all are.
fn gather(y: f32, roughness: f32, radiance: &dyn Fn(f32) -> Vec3) -> Vec3 {
    if roughness <= 0.0 {
        return lit(radiance(y)).unwrap_or(Vec3::ZERO);
    }
    let a = roughness * roughness;
    let across = sqrt((1.0 - y * y).max(0.0));
    let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
    let mut turn = 0.5;
    for i in 0..SAMPLES {
        // The half vector: its cosine by the distribution's inverse, its
        // turn by the golden ratio, over half a circle (the other mirrors
        // it).
        let u = (i as f32 + 0.5) / SAMPLES as f32;
        let c2 = (1.0 - u) / (1.0 + (a * a - 1.0) * u);
        turn += 0.618_034;
        if turn >= 1.0 {
            turn -= 1.0;
        }
        let along = 2.0 * c2 - 1.0;
        if along <= 0.0 {
            // From behind the surface; and so are the rest.
            break;
        }
        let c = sqrt(c2);
        let h = sqrt(1.0 - c2) * cos(core::f32::consts::PI * turn) * across + c * y;
        if let Some(light) = lit(radiance((2.0 * c * h - y).clamp(-1.0, 1.0))) {
            sum += light * along;
            weight += along;
        }
    }
    if weight > 0.0 {
        sum * (1.0 / weight)
    } else {
        Vec3::ZERO
    }
}

/// A table of this frame ([`crate::Renderer::push_sky`]), for
/// [`crate::lit::LinearLight::sky_table`]. Good until the next
/// [`crate::Renderer::begin_frame`]: one kept longer reads as
/// [`NONE`](Self::NONE).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct SkyId(u32);

impl SkyId {
    /// No table: the reflection's three colors.
    pub const NONE: SkyId = SkyId(0);
    /// The tables a frame may hold. Past them [`crate::Renderer::push_sky`]
    /// answers [`NONE`](Self::NONE).
    pub const MAX: usize = 8;

    /// Table `slot` (under [`MAX`](Self::MAX)) of frame `frame`: a
    /// renderer's to make.
    pub const fn new(slot: usize, frame: u32) -> SkyId {
        SkyId((frame << 4) | (slot as u32 + 1))
    }

    /// The table it names among its frame's; `None` for
    /// [`NONE`](Self::NONE).
    pub const fn slot(self) -> Option<usize> {
        match self.0 & 15 {
            0 => None,
            slot => Some(slot as usize - 1),
        }
    }

    /// Was it made in frame `frame`?
    pub const fn is_of(self, frame: u32) -> bool {
        self.is_some() && self.0 >> 4 == frame << 4 >> 4
    }

    pub const fn is_some(self) -> bool {
        self.0 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `y.powf(0.5)` below the horizon: the lobes that reach there keep the
    /// average of what is over it, where one `NaN` made them black.
    #[test]
    fn a_nan_sample_is_left_out() {
        let half = |y: f32| Vec3::ONE * if y < 0.0 { f32::NAN } else { 0.5 };
        for row in 1..SkyTable::ROUGHNESSES {
            let c = gather(0.3, SkyTable::roughness(row), &half);
            assert!((c.x - 0.5).abs() < 1e-4, "row {row}: {c:?}");
        }
        // Nothing but `NaN`: black.
        assert_eq!(gather(-1.0, 0.0, &half), Vec3::ZERO);
        assert_eq!(gather(-1.0, 0.1, &half), Vec3::ZERO);
        // One channel is enough, and it takes no other's light along.
        let red = |y: f32| Vec3::new(if y < 0.0 { f32::NAN } else { 0.5 }, 0.5, 0.5);
        let c = gather(0.0, 1.0, &red);
        for v in [c.x, c.y, c.z] {
            assert!((v - 0.5).abs() < 1e-4, "{c:?}");
        }
    }
}
