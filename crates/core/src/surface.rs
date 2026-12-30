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

use crate::caps::{Caps, Family};
use crate::math::Color;
use crate::render::ModelParams;
use crate::render3d::ScreenTri;
use crate::shadow::shadow_z;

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

/// `src` multiplied over `dst` on display-encoded values:
/// `dst · (src·a + 1 − a)` ([`crate::Blend::Multiply`] without
/// [`crate::lit::LinearBlend`], issue #222, ADR 0085). White or zero alpha
/// leaves `dst` unchanged; full-alpha black yields black.
pub fn multiply_encoded(dst: Color, src: Color) -> Color {
    let a = src.a as f32 / 255.0;
    let ch = |d: u8, s: u8| {
        let df = d as f32 / 255.0;
        let sf = s as f32 / 255.0;
        ((df * (sf * a + (1.0 - a))).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    Color::rgb(ch(dst.r, src.r), ch(dst.g, src.g), ch(dst.b, src.b))
}

/// Quantize a material's `alpha_cutoff` (0.0..=1.0) to the first alpha byte
/// (0..=255) that is kept (ADR 0085): `0.0` → 0 (keep everything), `1.0` → 255
/// (keep only 255), `NaN` → 128 (one half). Matches `render-wgpu`'s
/// `first_kept` so a baked cutoff draws identically to `set_alpha_cutoff`.
pub fn alpha_cutoff_byte(cutoff: f32) -> u8 {
    if cutoff.is_nan() {
        return 128;
    }
    let scaled = cutoff.clamp(0.0, 1.0) * 255.0 - 1e-3;
    if scaled <= 0.0 {
        return 0;
    }
    let whole = scaled as u8;
    whole.saturating_add(((whole as f32) < scaled) as u8)
}

/// The `f32` passed to [`crate::Renderer::set_alpha_cutoff`] for a byte
/// stored by [`alpha_cutoff_byte`]: round-trips every `0..=255` exactly.
pub const fn alpha_cutoff_f32(byte: u8) -> f32 {
    byte as f32 / 255.0
}

/// The color of the highlights of a surface of `albedo` (its unlit color
/// times its texture, 0..1): the light's own (white) without metal, times
/// the albedo for a full metal.
pub fn highlight(albedo: [f32; 3], metal: u8) -> [f32; 3] {
    let m = metal as f32 / 255.0;
    albedo.map(|a| 1.0 + (a - 1.0) * m)
}

// ------------------------------------------- scroll, decals and wrap ----

/// How fast a draw's texture coordinates move
/// ([`crate::ModelParams::uv_scroll`]): repeats per second along u and v, in
/// steps of 1/1024, up to ±32. The clock is the one the water runs on, the
/// `time` of [`crate::Renderer::set_water`]: without that call the texture
/// stands still. The picture moves toward −u and −v as the coordinates grow.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct UvScroll(pub [i16; 2]);

impl UvScroll {
    /// Standing still.
    pub const NONE: UvScroll = UvScroll([0, 0]);
    /// The fastest, repeats per second.
    pub const MAX: f32 = i16::MAX as f32 / 1024.0;

    /// The nearest steps to `u` and `v` repeats per second (clamped to
    /// ±[`MAX`](Self::MAX); NaN is 0).
    pub const fn new(u: f32, v: f32) -> Self {
        const fn q(r: f32) -> i16 {
            let s = r * 1024.0;
            // The cast truncates, saturates and maps NaN to 0.
            let c = (if s < 0.0 { s - 0.5 } else { s + 0.5 }) as i16;
            if c == i16::MIN { -i16::MAX } else { c }
        }
        UvScroll([q(u), q(v)])
    }

    /// Repeats per second along u and v.
    pub const fn get(self) -> [f32; 2] {
        [self.0[0] as f32 / 1024.0, self.0[1] as f32 / 1024.0]
    }

    pub const fn is_none(self) -> bool {
        self.0[0] == 0 && self.0[1] == 0
    }

    /// What the scroll has added to the coordinates at `time` seconds, in
    /// 1/65536 of a repeat, whole repeats dropped: the one place it is
    /// computed, so that every path and backend shifts by the same amount.
    /// Exact for a time in whole 1/65536 s; integers, so it does not drift
    /// as the clock grows. What the clock itself loses is the game's: an
    /// `f32` of seconds steps by 1 ms past 2.3 hours and by 2 ms past 4.6.
    ///
    /// Dropping whole repeats is invisible in a texture that repeats once a
    /// repeat. What samples the same coordinates at another scale or turned
    /// (the surface layers) adds its share of [`repeats`](Self::repeats).
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn offset(self, time: f32) -> [u16; 2] {
        // The low 26 bits of rate × time hold it, and those are the product
        // of the low bits: no 64-bit arithmetic, which the N64 calls out
        // for. (Whole seconds and the rest are exact in an `f32`.)
        let whole = time as i32;
        let rest = ((time - whole as f32) * 65536.0) as i32;
        let ticks = (whole << 16).wrapping_add(rest);
        let on = |s: i16| ((s as i32).wrapping_mul(ticks) as u32 >> 10) as u16;
        [on(self.0[0]), on(self.0[1])]
    }

    /// The whole repeats [`offset`](Self::offset) dropped at `time`: the
    /// two together are all the scroll has added.
    pub fn repeats(self, time: f32) -> [i64; 2] {
        let ticks = (time as f64 * 65536.0) as i64;
        self.0.map(|s| (s as i64).wrapping_mul(ticks) >> 26)
    }
}

/// [`UvScroll::offset`] in repeats, as a vertex adds it.
pub fn uv_shift(offset: [u16; 2]) -> [f32; 2] {
    [offset[0] as f32 / 65536.0, offset[1] as f32 / 65536.0]
}

/// Marks of a draw that are a yes or no ([`crate::ModelParams::flags`]), and
/// its place among the translucent ones ([`DrawFlags::order`]). One byte for
/// them all: every draw and entity carries it, and
/// [`crate::ModelParams`] has none to spare.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct DrawFlags(pub u8);

impl DrawFlags {
    pub const NONE: DrawFlags = DrawFlags(0);
    /// The draw lies on another surface (a skid mark, a poster, a painted
    /// line), in its very plane: it is moved a few steps of the target's
    /// depth buffer toward the camera ([`decal_z`]), so that it covers the
    /// surface instead of fighting it. What is really in front still hides
    /// it.
    pub const DECAL: DrawFlags = DrawFlags(1);
    /// The draw's texture stops at its edges: past 0..1 the edge texel goes
    /// on, instead of the texture repeating. No line of the opposite edge
    /// shows on a picture that fills its quad. The detail layer still tiles.
    pub const CLAMP: DrawFlags = DrawFlags(2);
    /// Keeps the sun's mapped shadow off this draw (issue #185, ADR 0067).
    /// Read by the linear-light tier alone
    /// ([`crate::Renderer::set_linear_light`]), where each draw looks its
    /// shadow up; elsewhere the map darkens the whole frame and nothing opts
    /// out. It still casts by [`crate::ModelParams::shadow`].
    pub const NO_SHADOW_RECEIVE: DrawFlags = DrawFlags(4);

    /// The draw blends whatever its alpha (issue #266, ADR 0082): it goes
    /// with the translucent draws, is depth tested, writes no depth and is
    /// sorted among them, at full alpha too. Without it a draw whose tint
    /// and vertices are at 255 is opaque. Where [`crate::Caps::draw_order`]
    /// says so (the PC's native profile and the Web); elsewhere the alpha
    /// alone decides, as always. Water ignores it.
    pub const BLEND: DrawFlags = DrawFlags(8);

    /// The bits of [`order`](Self::order).
    const ORDER: u8 = 0xF0;
    /// The lowest [`order`](Self::order): under every other.
    pub const ORDER_MIN: i8 = -8;
    /// The highest [`order`](Self::order): over every other.
    pub const ORDER_MAX: i8 = 7;

    /// These marks with the draw's place among the translucent and additive
    /// draws of its batch, from [`ORDER_MIN`](Self::ORDER_MIN) to
    /// [`ORDER_MAX`](Self::ORDER_MAX) (clamped): a lower one is drawn
    /// first, under the others, however near it is. Draws of one order (0
    /// unless set) go by distance (issue #222, ADR 0082).
    pub const fn with_order(self, order: i8) -> DrawFlags {
        let o = if order < Self::ORDER_MIN {
            Self::ORDER_MIN
        } else if order > Self::ORDER_MAX {
            Self::ORDER_MAX
        } else {
            order
        };
        DrawFlags(self.0 & !Self::ORDER | (o as u8) << 4)
    }

    /// The place [`with_order`](Self::with_order) set; 0 without one.
    pub const fn order(self) -> i8 {
        self.0 as i8 >> 4
    }

    /// The marks a material sets, which differ from a submesh to the next.
    pub const fn material(self) -> DrawFlags {
        DrawFlags(self.0 & (Self::DECAL.0 | Self::CLAMP.0 | Self::BLEND.0))
    }

    /// The marks of the draw itself: a [`crate::SubmeshSurface`] has none.
    pub const fn draw(self) -> DrawFlags {
        DrawFlags(self.0 & (Self::NO_SHADOW_RECEIVE.0 | Self::ORDER))
    }

    pub const fn blend(self) -> bool {
        self.has(Self::BLEND)
    }

    /// Both draws' marks. (Orders don't add up: give one of the two an
    /// order, or set it last with [`with_order`](Self::with_order).)
    pub const fn with(self, other: DrawFlags) -> DrawFlags {
        DrawFlags(self.0 | other.0)
    }

    /// `other`, when `on`.
    pub const fn when(self, on: bool, other: DrawFlags) -> DrawFlags {
        if on { self.with(other) } else { self }
    }

    pub const fn has(self, other: DrawFlags) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn decal(self) -> bool {
        self.has(Self::DECAL)
    }

    pub const fn clamp(self) -> bool {
        self.has(Self::CLAMP)
    }

    pub const fn no_shadow_receive(self) -> bool {
        self.has(Self::NO_SHADOW_RECEIVE)
    }
}

/// How far from a pixel's true position a rasterizer may put a vertex, in
/// pixels: the RDP rounds a triangle's edges to quarters of a line, the
/// PICA200 to a 1/16, the PC's GPUs to the 1/256 the graphics APIs ask for
/// (twice that here: a render scale below 1 draws bigger pixels than the
/// ones the T&L projects to).
const fn vertex_snap(caps: &Caps) -> f32 {
    match caps.family {
        Family::N64 => 0.25,
        Family::N3ds => 1.0 / 16.0,
        _ => 1.0 / 128.0,
    }
}

/// How coarse the depth of a vertex is before it is interpolated: the RDP
/// takes it in 1/32767 (eight steps of its buffer), so a surface and the mark
/// on it may be a unit apart, and one more is margin. The others take floats.
const fn vertex_depth(caps: &Caps) -> f32 {
    match caps.family {
        Family::N64 => 2.0 / 32767.0,
        _ => 0.0,
    }
}

/// `z` (a [`ScreenTri::z`]) of a decal's corner: [`shadow_z`]'s steps toward
/// the camera, what the target rounds a vertex's depth by, and `slope` more
/// (what the depth changes within the rasterizer's rounding of a vertex).
pub fn decal_z(caps: &Caps, z: f32, slope: f32) -> f32 {
    (shadow_z(caps, z) - vertex_depth(caps) - slope).max(0.0)
}

/// The most a triangle's slope moves it, in steps of the depth buffer: a
/// triangle seen on edge has no slope worth following.
const MAX_SLOPE_STEPS: f32 = 64.0;

/// The depth `t` changes over the rasterizer's rounding of a vertex.
fn snap_depth(caps: &Caps, t: &ScreenTri) -> f32 {
    let snap = vertex_snap(caps);
    let ([a, b, c], z) = (t.pts, t.z);
    let (e, f) = (b - a, c - a);
    let area = e.x * f.y - e.y * f.x;
    let abs = |v: f32| if v < 0.0 { -v } else { v };
    let most = MAX_SLOPE_STEPS * caps.depth_step(z[0].min(z[1]).min(z[2]));
    if abs(area) < 1e-3 {
        return most;
    }
    let (dz1, dz2) = (z[1] - z[0], z[2] - z[0]);
    let dx = (dz1 * f.y - dz2 * e.y) / area;
    let dy = (dz2 * e.x - dz1 * f.x) / area;
    // Both surfaces are rounded.
    (2.0 * snap * (abs(dx) + abs(dy))).min(most)
}

/// What a backend does to the triangles the software T&L gave it for one
/// draw: moves their coordinates by the scroll (`offset`) and a decal's
/// depth toward the camera. Nothing for a draw with neither, or for water,
/// which flows by itself.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn place(caps: &Caps, params: &ModelParams, offset: [u16; 2], tris: &mut [ScreenTri]) {
    if params.water.is_some() {
        return;
    }
    if offset != [0, 0] {
        let [u, v] = uv_shift(offset);
        for t in tris.iter_mut() {
            for uv in &mut t.uv {
                uv.x += u;
                uv.y += v;
            }
        }
    }
    if params.flags.decal() {
        for t in tris.iter_mut() {
            let slope = snap_depth(caps, t);
            // A loop, not `map`: that is another function in the image.
            for z in &mut t.z {
                *z = decal_z(caps, *z, slope);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_lives_beside_the_marks() {
        let marks = DrawFlags::BLEND.with(DrawFlags::CLAMP);
        for order in i8::MIN..=i8::MAX {
            let f = marks.with_order(-5).with_order(order);
            assert_eq!(
                f.order(),
                order.clamp(DrawFlags::ORDER_MIN, DrawFlags::ORDER_MAX)
            );
            assert!(f.blend() && f.clamp() && !f.decal() && !f.no_shadow_receive());
            assert_eq!(f.material(), marks);
            assert_eq!(f.draw(), DrawFlags::NONE.with_order(order));
        }
        assert_eq!(DrawFlags(0x0F).order(), 0);
        assert_eq!(DrawFlags::NONE.with_order(0), DrawFlags::NONE);
    }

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

    #[test]
    fn alpha_cutoff_quantizes_and_round_trips_every_byte() {
        assert_eq!(alpha_cutoff_byte(0.0), 0);
        assert_eq!(alpha_cutoff_byte(-1.0), 0);
        assert_eq!(alpha_cutoff_byte(0.5), 128);
        assert_eq!(alpha_cutoff_byte(f32::NAN), 128);
        assert_eq!(alpha_cutoff_byte(1.0), 255);
        assert_eq!(alpha_cutoff_byte(2.0), 255);
        for b in 0..=u8::MAX {
            assert_eq!(alpha_cutoff_byte(alpha_cutoff_f32(b)), b, "byte {b}");
        }
    }
}
