//! Stylized toon shading: bands of light ([`Ramp`]) and inverted-hull outlines
//! along smooth normals ([`HullOutline`]), on the PC and the Web (issue #400,
//! ADR 0115).
//!
//! **A draw names its toon surface by a [`LayersId`]** in
//! [`crate::ModelParams::layers`], the same two-byte field surface layers and
//! liquids share: [`crate::Renderer::toon`] interns a [`ToonSurface`] by value
//! ([`ToonSurface::pack`]) and hands back an id tagged with
//! [`LayersId::of_toon`]. Neither `ModelParams` nor `AnimRef` grows, and a
//! draw without one runs the exact code it ran before.
//!
//! **Where [`crate::Caps::toon`] is false** (the N64, the 3DS and the PC's
//! console profiles), `Renderer::toon` returns [`LayersId::NONE`] and the draw
//! stays plain. Consoles can bake a static inverted hull into the model via
//! `[models.*] outline_hull`.
//!
//! [`Ramp::mix`], [`Ramp::mix_biased`], [`Ramp::shade`], [`Ramp::shade_linear`]
//! and [`HullOutline::offset`] are the `no_std` CPU references the GPU shaders
//! are held to.

use crate::layers::smoothstep;
use crate::lit::linear;
use crate::math::{Color, Vec2, Vec3};
use crate::math3d::sqrt;
use crate::render::{ModelParams, Renderer};

/// How a [`Ramp`]'s threshold reacts to per-vertex `_RAMP` data (TMDL `TOON`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum RampBias {
    /// Same threshold across the whole mesh.
    #[default]
    None,
    /// Per-vertex bias from TMDL `TOON` (byte 128 = no shift, 0 = always
    /// shaded, 255 = always lit) moves the threshold per vertex.
    Vertex,
}

/// Two-band cel shading: the combined diffuse term (`n · l` from the sun with
/// its shadow plus local lamps) chooses between the surface color and
/// `color * shade` with a smoothstep of half-width `soft` around `at`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ramp {
    /// Shadow tint multiplied onto the base color below the threshold.
    pub shade: Color,
    /// Diffuse threshold in `0..=1` (default `0.45`).
    pub at: f32,
    /// Half-width of the transition around `at` (`0` = hard step; default `0.03`).
    pub soft: f32,
    /// Whether per-vertex `_RAMP` data shifts the threshold.
    pub bias: RampBias,
}

impl Ramp {
    /// A warm-shadow two-band ramp without per-vertex bias.
    pub const DEFAULT: Ramp = Ramp {
        shade: Color::rgb(185, 138, 143),
        at: 0.45,
        soft: 0.03,
        bias: RampBias::None,
    };

    /// Convert a TMDL `TOON` bias byte (`128` = neutral, `0` = `-1.0`,
    /// `255` = `+127/128`) into a signed threshold shift.
    #[inline]
    pub fn bias_from_byte(byte: u8) -> f32 {
        (byte as f32 - 128.0) / 128.0
    }

    /// Encode a `0..=1` glTF `_RAMP` float into a `TOON` byte (`0.5` -> `128`).
    #[inline]
    pub fn byte_from_unit(v: f32) -> u8 {
        if !v.is_finite() {
            return 128;
        }
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    }

    /// Lit factor `0..=1` (`0` = full shade, `1` = full lit) at `diffuse`
    /// with no per-vertex bias.
    #[inline]
    pub fn mix(&self, diffuse: f32) -> f32 {
        self.mix_biased(diffuse, 0.0)
    }

    /// Lit factor `0..=1` at `diffuse` with signed per-vertex `bias`
    /// (`[-1, 1]`, ignored when [`RampBias::None`]). Positive bias lowers the
    /// threshold (easier to light); negative bias raises it (stays in shade,
    /// e.g. under a chin or neck).
    #[inline]
    pub fn mix_biased(&self, diffuse: f32, bias: f32) -> f32 {
        let d = if diffuse.is_finite() { diffuse } else { 0.0 };
        let b = if self.bias == RampBias::Vertex && bias.is_finite() {
            bias
        } else {
            0.0
        };
        let at = self.at.clamp(0.0, 1.0) - b;
        let soft = if self.soft.is_finite() {
            self.soft.max(0.0)
        } else {
            0.0
        };
        if soft <= 0.0 {
            if d >= at { 1.0 } else { 0.0 }
        } else {
            smoothstep(at - soft, at + soft, d)
        }
    }

    /// Shade an encoded `base` color (`0..=1` RGB) at `diffuse` (no bias).
    #[inline]
    pub fn shade(&self, base: [f32; 3], diffuse: f32) -> [f32; 3] {
        self.shade_biased(base, diffuse, 0.0)
    }

    /// Shade an encoded `base` color (`0..=1` RGB) at `diffuse` and signed
    /// `bias` (base tier reference).
    #[inline]
    pub fn shade_biased(&self, base: [f32; 3], diffuse: f32, bias: f32) -> [f32; 3] {
        let k = self.mix_biased(diffuse, bias);
        let s = [
            self.shade.r as f32 / 255.0,
            self.shade.g as f32 / 255.0,
            self.shade.b as f32 / 255.0,
        ];
        core::array::from_fn(|i| base[i] * (s[i] + (1.0 - s[i]) * k))
    }

    /// Shade a linear `base` color at `diffuse` and signed `bias` (linear-light
    /// tier reference: `shade` is decoded to linear light before mixing).
    #[inline]
    pub fn shade_linear(&self, base: [f32; 3], diffuse: f32, bias: f32) -> [f32; 3] {
        let k = self.mix_biased(diffuse, bias);
        let s = linear(self.shade);
        let s = [s.x, s.y, s.z];
        core::array::from_fn(|i| base[i] * (s[i] + (1.0 - s[i]) * k))
    }
}

impl Default for Ramp {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Whether a [`HullOutline`]'s width is uniform or modulated per vertex.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum OutlineWidth {
    /// Same width across the whole mesh.
    #[default]
    Even,
    /// Multiplied by per-vertex `_LINE` (`0` = none at eyes/mouth, `255` = full).
    Vertex,
}

/// Inverted-hull outline pushed along smooth normals in clip space.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HullOutline {
    /// Unlit color of the outline (fog still applies).
    pub color: Color,
    /// Nominal line width in pixels on a 1080-line picture (default `1.5`).
    pub px: f32,
    /// Uniform across the mesh or multiplied by per-vertex `_LINE`.
    pub width: OutlineWidth,
    /// Far / low-resolution floor in screen pixels when non-zero (prevents
    /// sub-pixel shimmer; default `0.75`).
    pub min_px: f32,
    /// Near ceiling in pixels at 1080p (prevents close-up bloat; default `4.0`).
    pub max_px: f32,
}

impl HullOutline {
    /// Reference picture height for [`px`](Self::px) and [`max_px`](Self::max_px).
    pub const REF_HEIGHT: f32 = 1080.0;

    /// A dark 1.5 px outline at 1080p, uniform across the mesh.
    pub const DEFAULT: HullOutline = HullOutline {
        color: Color::rgb(42, 28, 32),
        px: 1.5,
        width: OutlineWidth::Even,
        min_px: 0.75,
        max_px: 4.0,
    };

    /// Effective screen-space pixel width at view depth `view_z` on a picture
    /// `screen_h` pixels tall, with per-vertex `vertex_width` in `0..=1`
    /// (ignored when [`OutlineWidth::Even`]).
    ///
    /// - Scales linearly with `screen_h / 1080.0`.
    /// - Applies a gentle perspective factor (`1.0` at 4 m, ~1.06 at 2 m, ~0.95
    ///   at 20 m: ~11 % spread across 2..20 m) clamped between `min_px` (far
    ///   floor against shimmer) and `max_px * max(screen_h / 1080, 1)` (near
    ///   ceiling against blobs).
    /// - Multiplies by `vertex_width` last so `0` at eyes and mouth always
    ///   yields exact `0.0`.
    #[inline]
    pub fn px_at(&self, view_z: f32, screen_h: f32, vertex_width: f32) -> f32 {
        if !(self.px > 0.0 && self.px.is_finite() && screen_h > 0.0 && screen_h.is_finite()) {
            return 0.0;
        }
        let vw = match self.width {
            OutlineWidth::Even => 1.0,
            OutlineWidth::Vertex => {
                if vertex_width.is_finite() {
                    vertex_width.clamp(0.0, 1.0)
                } else {
                    1.0
                }
            }
        };
        if vw <= 0.0 {
            return 0.0;
        }
        let scale = screen_h / Self::REF_HEIGHT;
        let z = if view_z.is_finite() {
            view_z.max(0.05)
        } else {
            4.0
        };
        let dist = 1.0 + 0.12 * (2.0 / z - 0.5);
        let lo = if self.min_px.is_finite() {
            self.min_px.max(0.0)
        } else {
            0.0
        };
        let max_px = if self.max_px.is_finite() {
            self.max_px.max(lo)
        } else {
            lo
        };
        let hi = max_px * scale.max(1.0);
        (self.px * scale * dist).clamp(lo, hi) * vw
    }

    /// Clip-space XY offset `(dx, dy)` for a vertex with view-space smooth
    /// normal `n_view` at view depth `view_z` on a picture of size `screen`.
    /// Adding this to `clip.xy` pushes silhouette vertices outward by
    /// [`px_at`](Self::px_at) screen pixels in every direction.
    #[inline]
    pub fn offset(&self, n_view: Vec3, view_z: f32, screen: Vec2, vertex_width: f32) -> Vec2 {
        let len2 = n_view.dot(n_view);
        if len2 <= 1e-12 || screen.x <= 0.0 || screen.y <= 0.0 || view_z <= 0.0 {
            return Vec2::ZERO;
        }
        let w = self.px_at(view_z, screen.y, vertex_width);
        if w <= 0.0 {
            return Vec2::ZERO;
        }
        let inv = 1.0 / sqrt(len2);
        let nx = n_view.x * inv;
        let ny = n_view.y * inv;
        Vec2::new(
            nx * w * (2.0 / screen.x) * view_z,
            ny * w * (2.0 / screen.y) * view_z,
        )
    }
}

impl Default for HullOutline {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Combined stylized look of a draw: optional two-band light [`Ramp`] and
/// optional normal-extruded [`HullOutline`]. Interned through
/// [`Renderer::toon`] so [`ModelParams`] does not grow.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct ToonSurface {
    pub ramp: Option<Ramp>,
    pub outline: Option<HullOutline>,
}

/// Packed size of [`ToonSurface::pack`], in bytes.
pub const TOON_BYTES: usize = 17;

const FLAG_RAMP: u8 = 1;
const FLAG_OUTLINE: u8 = 2;
const FLAG_RAMP_VERTEX: u8 = 4;
const FLAG_OUTLINE_VERTEX: u8 = 8;

const fn put_u16(b: &mut [u8; TOON_BYTES], at: usize, v: u16) {
    let [lo, hi] = v.to_le_bytes();
    b[at] = lo;
    b[at + 1] = hi;
}

const fn quant_milli(v: f32) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    let s = v * 1000.0 + 0.5;
    if s >= 1000.0 { 1000 } else { s as u16 }
}

const fn quant_centi(v: f32) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    let s = v * 100.0 + 0.5;
    if s >= u16::MAX as f32 {
        u16::MAX
    } else {
        s as u16
    }
}

impl ToonSurface {
    /// Neither ramp nor outline (a plain draw).
    pub const NONE: ToonSurface = ToonSurface {
        ramp: None,
        outline: None,
    };

    /// A surface with only a [`Ramp`].
    pub const fn with_ramp(ramp: Ramp) -> Self {
        ToonSurface {
            ramp: Some(ramp),
            outline: None,
        }
    }

    /// A surface with only a [`HullOutline`].
    pub const fn with_outline(outline: HullOutline) -> Self {
        ToonSurface {
            ramp: None,
            outline: Some(outline),
        }
    }

    /// True when neither ramp nor outline is enabled.
    pub const fn is_empty(&self) -> bool {
        self.ramp.is_none() && self.outline.is_none()
    }

    /// Quantized byte key for interning and TSCN storage. Two surfaces that
    /// pack identically draw identically.
    pub const fn pack(&self) -> [u8; TOON_BYTES] {
        let mut b = [0u8; TOON_BYTES];
        let mut flags = 0u8;
        if let Some(r) = self.ramp {
            flags |= FLAG_RAMP;
            if matches!(r.bias, RampBias::Vertex) {
                flags |= FLAG_RAMP_VERTEX;
            }
            b[1] = r.shade.r;
            b[2] = r.shade.g;
            b[3] = r.shade.b;
            put_u16(&mut b, 4, quant_milli(r.at));
            put_u16(&mut b, 6, quant_milli(r.soft));
        }
        if let Some(o) = self.outline {
            flags |= FLAG_OUTLINE;
            if matches!(o.width, OutlineWidth::Vertex) {
                flags |= FLAG_OUTLINE_VERTEX;
            }
            b[8] = o.color.r;
            b[9] = o.color.g;
            b[10] = o.color.b;
            put_u16(&mut b, 11, quant_centi(o.px));
            put_u16(&mut b, 13, quant_centi(o.min_px));
            put_u16(&mut b, 15, quant_centi(o.max_px));
        }
        b[0] = flags;
        b
    }

    /// Unpack what [`pack`](Self::pack) wrote. Any byte array unpacks safely.
    pub fn unpack(b: &[u8; TOON_BYTES]) -> ToonSurface {
        let rd_u16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let flags = b[0];
        let ramp = (flags & FLAG_RAMP != 0).then(|| Ramp {
            shade: Color::rgb(b[1], b[2], b[3]),
            at: (rd_u16(4).min(1000)) as f32 / 1000.0,
            soft: (rd_u16(6).min(1000)) as f32 / 1000.0,
            bias: if flags & FLAG_RAMP_VERTEX != 0 {
                RampBias::Vertex
            } else {
                RampBias::None
            },
        });
        let outline = (flags & FLAG_OUTLINE != 0).then(|| {
            let min_px = rd_u16(13) as f32 / 100.0;
            let max_px = (rd_u16(15) as f32 / 100.0).max(min_px);
            HullOutline {
                color: Color::rgb(b[8], b[9], b[10]),
                px: rd_u16(11) as f32 / 100.0,
                width: if flags & FLAG_OUTLINE_VERTEX != 0 {
                    OutlineWidth::Vertex
                } else {
                    OutlineWidth::Even
                },
                min_px,
                max_px,
            }
        });
        ToonSurface { ramp, outline }
    }

    /// Quantized form the renderer actually draws.
    pub fn quantized(&self) -> ToonSurface {
        Self::unpack(&self.pack())
    }

    /// Apply this toon surface onto `base` for `renderer`: returns `base` with
    /// `layers` set to the interned [`LayersId`] on targets with `Caps::toon`,
    /// or `base` unchanged elsewhere.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn over(&self, renderer: &mut dyn Renderer, base: &ModelParams) -> ModelParams {
        let id = renderer.toon(self);
        if id.is_none() {
            *base
        } else {
            ModelParams {
                layers: id,
                ..*base
            }
        }
    }
}

/// Bit in a TMDL `TOON` section's flags word meaning welded smooth normals
/// (`3 * i8` per vertex) follow the `[ramp_bias, line_width]` table.
pub const TOON_FLAG_NORMALS: u32 = 1;

/// Decode a snorm `[i8; 3]` smooth normal from a TMDL `TOON` section into a
/// unit [`Vec3`] (returns `fallback` when the stored normal is zero).
#[inline]
pub fn decode_smooth_normal(raw: [i8; 3], fallback: Vec3) -> Vec3 {
    let v = Vec3::new(
        raw[0] as f32 / 127.0,
        raw[1] as f32 / 127.0,
        raw[2] as f32 / 127.0,
    );
    let len2 = v.dot(v);
    if len2 > 1e-12 {
        v * (1.0 / sqrt(len2))
    } else {
        fallback
    }
}

/// Encode a unit normal into a snorm `[i8; 3]` for TMDL `TOON`.
#[inline]
pub fn encode_smooth_normal(n: Vec3) -> [i8; 3] {
    let len2 = n.dot(n);
    if !(len2 > 1e-12 && len2.is_finite()) {
        return [0, 0, 0];
    }
    let inv = 1.0 / sqrt(len2);
    let q = |c: f32| {
        let s = c * inv * 127.0;
        let r = if s < 0.0 { s - 0.5 } else { s + 0.5 };
        r.clamp(-127.0, 127.0) as i8
    };
    [q(n.x), q(n.y), q(n.z)]
}
