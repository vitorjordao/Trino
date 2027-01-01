//! Texel density (issue #363, ADR 0120): how many pixels of a texture a
//! surface gets for each meter of it, and how that sits against a project's
//! target.
//!
//! Not [`crate::density`], which is the display's pixels per point.
//!
//! The tools (`model inspect`, `scene check`, `scene budget`,
//! `texture report`, the editor's Inspector) measure with [`triangle`]. The
//! `density` view of #362 is a shader of the same number: on a perspective
//! correct varying,
//!
//! ```text
//! px/m = sqrt(|cross(dpdx(uv * size), dpdy(uv * size))|   // texels² per pixel
//!           / |cross(dpdx(world), dpdy(world))|)          // m² per pixel
//! ```
//!
//! which is constant over a triangle and equals [`TexelDensity::px_per_m`].
//! [`view_color`] is what that view paints, and its reference.

use crate::Color;
use crate::math::{Vec2, Vec3};
use crate::math3d::sqrt;

/// One triangle's texel density.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexelDensity {
    /// Pixels per meter, over the surface: `sqrt(texels / m²)`, the geometric
    /// mean of every direction. 0 where the UVs are collapsed (one texel
    /// smeared over the triangle).
    pub px_per_m: f32,
    /// Pixels per meter along the texture's u axis: `width / |∂P/∂u|`.
    pub along_u: f32,
    /// Pixels per meter along the texture's v axis: `height / |∂P/∂v|`.
    pub along_v: f32,
    /// The triangle's area, m².
    pub area: f32,
}

impl TexelDensity {
    /// How much one texture axis is stretched against the other: the larger of
    /// [`along_u`](Self::along_u) and [`along_v`](Self::along_v) over the
    /// smaller, 1 when they match. 0 where the UVs are collapsed.
    pub fn stretch(&self) -> f32 {
        let (lo, hi) = if self.along_u < self.along_v {
            (self.along_u, self.along_v)
        } else {
            (self.along_v, self.along_u)
        };
        if lo > 0.0 { hi / lo } else { 0.0 }
    }
}

/// The triangle at `world` (meters, after the instance's matrix), with the
/// texture coordinates `uv` (repeats: 1.0 is the whole texture) of a texture
/// `size` texels big. A layer or a detail that tiles `k` times per repeat of
/// the base passes `uv * k`.
///
/// `None` for a triangle with no area.
pub fn triangle(world: [Vec3; 3], uv: [Vec2; 3], size: (u32, u32)) -> Option<TexelDensity> {
    let e1 = world[1] - world[0];
    let e2 = world[2] - world[0];
    let n = e1.cross(e2);
    let area = 0.5 * sqrt(n.dot(n));
    // (A NaN is never a number to report.)
    if area.is_nan() || area <= 1e-12 {
        return None;
    }
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (du1, dv1) = (uv[1].x - uv[0].x, uv[1].y - uv[0].y);
    let (du2, dv2) = (uv[2].x - uv[0].x, uv[2].y - uv[0].y);
    let det = du1 * dv2 - du2 * dv1;
    let texels = 0.5 * det.abs() * w * h;
    let px_per_m = sqrt(texels / area);
    // `∂P/∂u` and `∂P/∂v`: the two edges solved for the UV axes.
    let (along_u, along_v) = if det.abs() > 1e-12 {
        let du = (e1 * dv2 - e2 * dv1) * (1.0 / det);
        let dv = (e2 * du1 - e1 * du2) * (1.0 / det);
        let (lu, lv) = (sqrt(du.dot(du)), sqrt(dv.dot(dv)));
        let along = |side: f32, l: f32| if l > 0.0 { side / l } else { 0.0 };
        (along(w, lu), along(h, lv))
    } else {
        (0.0, 0.0)
    };
    Some(TexelDensity {
        px_per_m,
        along_u,
        along_v,
        area,
    })
}

/// Where a density sits against a target with a tolerance (0.25 = a quarter
/// over or under).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Below the band: the surface looks soft next to its neighbors.
    Under,
    /// Within `target * (1 ± tolerance)`.
    Ok,
    /// Above the band: texels and memory nobody sees.
    Over,
}

impl Verdict {
    pub const fn label(self) -> &'static str {
        match self {
            Verdict::Under => "under",
            Verdict::Ok => "ok",
            Verdict::Over => "over",
        }
    }
}

/// How `px_per_m` sits against `target`.
pub fn verdict(px_per_m: f32, target: f32, tolerance: f32) -> Verdict {
    if px_per_m < target * (1.0 - tolerance) {
        Verdict::Under
    } else if px_per_m > target * (1.0 + tolerance) {
        Verdict::Over
    } else {
        Verdict::Ok
    }
}

/// The grey of a surface on target in [`view_color`].
pub const VIEW_ON_TARGET: Color = Color::rgb(128, 128, 128);
/// The blue of a surface at a quarter of the target or less.
pub const VIEW_UNDER: Color = Color::rgb(32, 80, 255);
/// The red of a surface at four times the target or more.
pub const VIEW_OVER: Color = Color::rgb(255, 48, 32);

/// The color of the `density` view: [`VIEW_ON_TARGET`] within the tolerance,
/// then toward [`VIEW_UNDER`] or [`VIEW_OVER`], all the way there at a
/// quarter of (or four times) the target. The ramp is linear in the density
/// outside the band, so a shader needs no logarithm.
pub fn view_color(px_per_m: f32, target: f32, tolerance: f32) -> Color {
    if target.is_nan() || target <= 0.0 {
        return VIEW_ON_TARGET;
    }
    let (end, t) = match verdict(px_per_m, target, tolerance) {
        Verdict::Ok => return VIEW_ON_TARGET,
        Verdict::Under => {
            let edge = target * (1.0 - tolerance);
            let far = target * 0.25;
            (VIEW_UNDER, ramp(edge - px_per_m, edge - far))
        }
        Verdict::Over => {
            let edge = target * (1.0 + tolerance);
            let far = target * 4.0;
            (VIEW_OVER, ramp(px_per_m - edge, far - edge))
        }
    };
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t + 0.5) as u8;
    let g = VIEW_ON_TARGET;
    Color::rgb(mix(g.r, end.r), mix(g.g, end.g), mix(g.b, end.b))
}

/// `d / span` within 0..=1 (1 for an empty span: a tolerance past the end of
/// the ramp).
fn ramp(d: f32, span: f32) -> f32 {
    if span > 0.0 {
        crate::math::clamp_or(d / span, 0.0, 1.0)
    } else {
        1.0
    }
}
