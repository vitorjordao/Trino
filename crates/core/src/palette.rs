//! Surface palettes (issue #367, ADR 0123): one material holds up to 16
//! named surfaces, and each vertex of a model says which one it is (TMDL
//! `SURF`). The PC and the Web sample the surfaces from two texture arrays;
//! the consoles get each surface's mean color in the vertex colors, baked.
//!
//! This module reads the `TPAL` blob the bake writes for
//! `assets/surfaces/<name>.palette.ron` (logical `surfaces/<name>`): the
//! parameters, each entry's mean color and tint group, and the handles of
//! the arrays' layers. It never allocates.
//!
//! Layout (little endian):
//!
//! ```text
//!  0  "TPAL"
//!  4  u8 version (1), u8 slots (1..=16: the highest index + 1), u8 layers,
//!     u8 flags ([`DIRT_PROJECT`])
//!  8  u16 width, u16 height          of every layer
//! 12  f32 span_m, blend, dirt_scale, vary_scale_m, vary_brightness, vary_hue
//! 36  u32 dirt texture (0: none)
//! 40  4 tint colors, RGBA
//! 56  slots × 16: mean RGB, u8 tint group (0 none, 1..=4),
//!                 f32 uv_scale, f32 gloss,
//!                 u8 flags ([`ENTRY_USED`], [`ENTRY_UNTILE`],
//!                 [`ENTRY_PROJECT`]), u8 layer, u16 zero
//!                 (an index without a surface is all zero)
//!  .. layers × u32 color layer
//!  .. layers × u32 maps layer
//! ```
//!
//! A surface is named by its index, which the palette file gives: an index
//! may be left unused. The arrays hold one layer per surface, in index
//! order. Unknown flags and non-zero reserved bytes are refused, so a later
//! meaning is never ignored.

use crate::Color;
use crate::asset::asset_id;
use crate::render::SpriteId;
use crate::water::{cos_turns, sin_turns};

/// The blob's first four bytes.
pub const PALETTE_MAGIC: [u8; 4] = *b"TPAL";
/// The layout this module reads.
pub const PALETTE_VERSION: u8 = 1;
/// Surfaces one palette holds: a vertex names one in 4 bits.
pub const MAX_ENTRIES: usize = 16;
/// Tint groups one palette has: the draw's four color slots
/// (`ModelParams::palette`).
pub const MAX_TINTS: usize = 4;
/// Bytes before the entries.
pub const HEADER: usize = 56;
/// Bytes of one entry.
pub const ENTRY_BYTES: usize = 16;

/// Header flag: the dirt is read on the world plane the normal is nearest,
/// one repeat per `1 / dirt_scale` meters, not by the model's UVs.
pub const DIRT_PROJECT: u8 = 1;
/// Entry flag: the index has a surface.
pub const ENTRY_USED: u8 = 1;
/// Entry flag: tiles are offset by a hash so the repeat doesn't show.
pub const ENTRY_UNTILE: u8 = 2;
/// Entry flag: sampled on the world plane the normal is nearest (one repeat
/// per `span_m / uv_scale` meters), not by the model's UVs.
pub const ENTRY_PROJECT: u8 = 4;

/// Triangles a model with a palette may have: the CPU path gives each corner
/// a vertex of its own, named by a `u16`.
pub const MAX_PALETTE_TRIS: usize = u16::MAX as usize / 3;

pub use crate::surface_set::PaletteId;

impl PaletteId {
    pub const fn from_name(name: &str) -> PaletteId {
        PaletteId(asset_id(name))
    }
}

/// The layers a texture array of `entries` surfaces has.
///
/// A square array of six layers (or a multiple) reads as a cube map in the
/// OpenGL backend, and a one-layer array as a plain texture, so those get
/// one more layer: the last entry again (the rule of the lamps' cube maps,
/// ADR 0084). Every backend pads the same way.
pub const fn array_layers(entries: usize) -> usize {
    if entries == 1 || entries.is_multiple_of(6) {
        entries + 1
    } else {
        entries
    }
}

/// Bytes of the blob of a palette of `surfaces` surfaces whose highest index
/// is `slots - 1`.
pub const fn blob_len(slots: usize, surfaces: usize) -> usize {
    HEADER + slots * ENTRY_BYTES + array_layers(surfaces) * 8
}

/// Why a `TPAL` blob doesn't parse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteError {
    Magic,
    Version(u8),
    /// No surface, more than [`MAX_ENTRIES`] slots, or a last slot unused.
    Entries(u8),
    /// A header or entry flag this version does not know.
    Flags(u8),
    /// A reserved byte, an unused index's, or a layer number that is not the
    /// surface's place in index order.
    Slot(u8),
    Layers {
        want: usize,
        got: u8,
    },
    Length {
        want: usize,
        got: usize,
    },
    /// A number out of its range, or not finite.
    Value(&'static str),
    Tint {
        entry: u8,
        tint: u8,
    },
}

impl core::fmt::Display for PaletteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::Magic => f.write_str("not a TPAL blob"),
            Self::Version(v) => write!(f, "TPAL version {v} is not known"),
            Self::Entries(n) => write!(
                f,
                "{n} index slots: 1 to {MAX_ENTRIES}, the last one a surface"
            ),
            Self::Flags(v) => write!(f, "flags {v:#04x} are not known"),
            Self::Slot(i) => write!(f, "index {i}: a reserved byte or a layer out of place"),
            Self::Layers { want, got } => write!(f, "{got} layers where {want} are due"),
            Self::Length { want, got } => write!(f, "{got} bytes where {want} are due"),
            Self::Value(name) => write!(f, "`{name}` is out of its range"),
            Self::Tint { entry, tint } => write!(f, "index {entry}: tint slot {tint} (0 to 4)"),
        }
    }
}

/// One surface of a palette.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PaletteEntry {
    /// The mean of the color layer's largest level, in linear light,
    /// encoded back to sRGB: what a console draws.
    pub mean: Color,
    /// The color slot (1..=4) of `ModelParams::palette` that tints the
    /// surface; 0: none.
    pub tint: u8,
    /// Multiplies the model's UVs for this surface.
    pub uv_scale: f32,
    /// Multiplies the gloss the surface's maps give.
    pub gloss: f32,
    /// Its layer in both arrays.
    pub layer: u8,
    /// Tiles are offset by a hash ([`ENTRY_UNTILE`]).
    pub untile: bool,
    /// Sampled on a world plane, not by UVs ([`ENTRY_PROJECT`]).
    pub project: bool,
}

/// How the surfaces vary over the world, so a long wall doesn't repeat.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Vary {
    /// World meters one wave of the variation spans.
    pub scale_m: f32,
    /// How much brightness varies, 0..=1.
    pub brightness: f32,
    /// How far the hue turns, 0..=1 of a full turn.
    pub hue: f32,
}

/// A parsed `TPAL` blob.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePalette<'a> {
    bytes: &'a [u8],
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(b, at))
}

/// `v` is a number in `lo..=hi` (a NaN is not).
fn within(v: f32, lo: f32, hi: f32, what: &'static str) -> Result<(), PaletteError> {
    if v >= lo && v <= hi {
        Ok(())
    } else {
        Err(PaletteError::Value(what))
    }
}

/// The ranges of a palette's numbers, shared with the RON's validation.
pub mod range {
    /// `span_m` and `vary.scale_m`: world meters.
    pub const METERS: (f32, f32) = (0.001, 10_000.0);
    /// `blend`: how wide the height blend between two surfaces is.
    pub const BLEND: (f32, f32) = (0.001, 1.0);
    /// `dirt_scale` and `uv_scale`.
    pub const SCALE: (f32, f32) = (0.000_1, 1_000.0);
    /// `gloss`.
    pub const GLOSS: (f32, f32) = (0.0, 4.0);
    /// `vary.brightness` and `vary.hue`.
    pub const SHARE: (f32, f32) = (0.0, 1.0);
}

impl<'a> SurfacePalette<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<SurfacePalette<'a>, PaletteError> {
        if bytes.len() < HEADER || bytes[..4] != PALETTE_MAGIC {
            return Err(PaletteError::Magic);
        }
        if bytes[4] != PALETTE_VERSION {
            return Err(PaletteError::Version(bytes[4]));
        }
        let slots = bytes[5];
        if slots == 0 || slots as usize > MAX_ENTRIES {
            return Err(PaletteError::Entries(slots));
        }
        let n = slots as usize;
        if bytes[7] & !DIRT_PROJECT != 0 {
            return Err(PaletteError::Flags(bytes[7]));
        }
        if bytes.len() < HEADER + n * ENTRY_BYTES {
            return Err(PaletteError::Length {
                want: HEADER + n * ENTRY_BYTES,
                got: bytes.len(),
            });
        }
        let mut surfaces = 0;
        for i in 0..n {
            let e = &bytes[HEADER + i * ENTRY_BYTES..HEADER + (i + 1) * ENTRY_BYTES];
            let flags = e[12];
            if flags & !(ENTRY_USED | ENTRY_UNTILE | ENTRY_PROJECT) != 0 {
                return Err(PaletteError::Flags(flags));
            }
            let used = flags & ENTRY_USED != 0;
            let clean = if used {
                e[13] == surfaces as u8 && e[14] == 0 && e[15] == 0
            } else {
                e.iter().all(|&b| b == 0)
            };
            if !clean {
                return Err(PaletteError::Slot(i as u8));
            }
            surfaces += used as usize;
        }
        // The last slot is a surface: one way to write a palette.
        if bytes[HEADER + (n - 1) * ENTRY_BYTES + 12] & ENTRY_USED == 0 {
            return Err(PaletteError::Entries(slots));
        }
        if bytes[6] as usize != array_layers(surfaces) {
            return Err(PaletteError::Layers {
                want: array_layers(surfaces),
                got: bytes[6],
            });
        }
        if bytes.len() != blob_len(n, surfaces) {
            return Err(PaletteError::Length {
                want: blob_len(n, surfaces),
                got: bytes.len(),
            });
        }
        let (w, h) = (u16_at(bytes, 8), u16_at(bytes, 10));
        if !crate::mip::chainable(w as u32, h as u32) {
            return Err(PaletteError::Value("size"));
        }
        let p = SurfacePalette { bytes };
        use range::*;
        within(p.span_m(), METERS.0, METERS.1, "span_m")?;
        within(p.blend(), BLEND.0, BLEND.1, "blend")?;
        within(p.dirt_scale(), SCALE.0, SCALE.1, "dirt_scale")?;
        let v = p.vary();
        within(v.scale_m, METERS.0, METERS.1, "vary.scale_m")?;
        within(v.brightness, SHARE.0, SHARE.1, "vary.brightness")?;
        within(v.hue, SHARE.0, SHARE.1, "vary.hue")?;
        for i in 0..n {
            let Some(e) = p.entry(i) else {
                continue;
            };
            if e.tint as usize > MAX_TINTS {
                return Err(PaletteError::Tint {
                    entry: i as u8,
                    tint: e.tint,
                });
            }
            within(e.uv_scale, SCALE.0, SCALE.1, "uv_scale")?;
            within(e.gloss, GLOSS.0, GLOSS.1, "gloss")?;
        }
        Ok(p)
    }

    /// The indices a vertex may name: the highest surface index + 1. Some
    /// below it may be unused ([`SurfacePalette::entry`]).
    pub fn slots(&self) -> usize {
        self.bytes[5] as usize
    }

    /// Surfaces in the palette.
    pub fn len(&self) -> usize {
        (0..self.slots())
            .filter(|&i| self.entry(i).is_some())
            .count()
    }

    /// A parsed palette has at least one surface.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Is the dirt read on a world plane ([`DIRT_PROJECT`])?
    pub fn dirt_projected(&self) -> bool {
        self.bytes[7] & DIRT_PROJECT != 0
    }

    /// Layers of each of the two arrays ([`array_layers`]).
    pub fn layers(&self) -> usize {
        self.bytes[6] as usize
    }

    /// Width and height of every layer.
    pub fn size(&self) -> (u32, u32) {
        (u16_at(self.bytes, 8) as u32, u16_at(self.bytes, 10) as u32)
    }

    /// World meters one repeat of a surface covers where a projection
    /// (not the UVs) reads it.
    pub fn span_m(&self) -> f32 {
        f32_at(self.bytes, 12)
    }

    pub fn blend(&self) -> f32 {
        f32_at(self.bytes, 16)
    }

    pub fn dirt_scale(&self) -> f32 {
        f32_at(self.bytes, 20)
    }

    pub fn vary(&self) -> Vary {
        Vary {
            scale_m: f32_at(self.bytes, 24),
            brightness: f32_at(self.bytes, 28),
            hue: f32_at(self.bytes, 32),
        }
    }

    /// The dirt texture the vertex's dirt fades in.
    pub fn dirt(&self) -> Option<SpriteId> {
        match u32_at(self.bytes, 36) {
            0 => None,
            id => Some(SpriteId(id)),
        }
    }

    /// The palette's own tint colors, one per color slot (white where the
    /// palette names fewer than four groups).
    pub fn tints(&self) -> [Color; MAX_TINTS] {
        core::array::from_fn(|i| {
            let c = &self.bytes[40 + i * 4..44 + i * 4];
            Color::rgba(c[0], c[1], c[2], c[3])
        })
    }

    /// The surface of index `i`; `None` when no surface has it.
    pub fn entry(&self, i: usize) -> Option<PaletteEntry> {
        if i >= self.slots() {
            return None;
        }
        let b = &self.bytes[HEADER + i * ENTRY_BYTES..HEADER + (i + 1) * ENTRY_BYTES];
        (b[12] & ENTRY_USED != 0).then(|| PaletteEntry {
            mean: Color::rgb(b[0], b[1], b[2]),
            tint: b[3],
            uv_scale: f32_at(b, 4),
            gloss: f32_at(b, 8),
            layer: b[13],
            untile: b[12] & ENTRY_UNTILE != 0,
            project: b[12] & ENTRY_PROJECT != 0,
        })
    }

    fn layer_at(&self, array: usize, i: usize) -> Option<SpriteId> {
        let n = self.layers();
        (i < n).then(|| {
            let at = HEADER + self.slots() * ENTRY_BYTES + (array * n + i) * 4;
            SpriteId(u32_at(self.bytes, at))
        })
    }

    /// The texture of layer `i` of the color array.
    pub fn color_layer(&self, i: usize) -> Option<SpriteId> {
        self.layer_at(0, i)
    }

    /// The texture of layer `i` of the maps array (normal x and y,
    /// roughness, height).
    pub fn maps_layer(&self, i: usize) -> Option<SpriteId> {
        self.layer_at(1, i)
    }
}

/// What a surface's two layers give at a place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PaletteTexel {
    /// The color layer as it is stored (0..=1).
    pub color: [f32; 3],
    /// The maps layer as it is stored: normal x and y, roughness, height.
    pub maps: [f32; 4],
}

/// A place on a palette's model, before any light.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PalettePoint {
    /// The surfaces of the triangle's three corners.
    pub entries: [u8; 3],
    /// The corners' barycentric weights here.
    pub bary: [f32; 3],
    pub uv: [f32; 2],
    pub world: [f32; 3],
    /// The surface's direction, any length.
    pub normal: [f32; 3],
    /// The vertices' dirt and occlusion, interpolated (1.0: none hidden).
    pub dirt: f32,
    pub occlusion: f32,
}

/// What a pixel of a palette's model is made of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PaletteShade {
    pub color: [f32; 3],
    /// Normal x and y, as the maps store them.
    pub normal: [f32; 2],
    pub roughness: f32,
    pub height: f32,
    pub gloss: f32,
    pub occlusion: f32,
    /// What each corner's surface counts for after the height blend (equal
    /// surfaces are counted on the first corner that has them).
    pub weights: [f32; 3],
}

/// The coordinates of `world` on the axis plane nearest `normal`, in world
/// units: a floor reads x and z, a wall the axis along it and its height (up
/// the picture).
pub fn nearest_plane(world: [f32; 3], normal: [f32; 3]) -> [f32; 2] {
    let [x, y, z] = world;
    let a = normal.map(|v| if v < 0.0 { -v } else { v });
    if a[1] >= a[0] && a[1] >= a[2] {
        [x, z]
    } else if a[0] >= a[2] {
        [z, -y]
    } else {
        [x, -y]
    }
}

/// The two noises of the variation, each -1..=1, over the world's floor.
/// `palette.wgsl` has the same.
pub fn variation(vary: Vary, world: [f32; 3]) -> [f32; 2] {
    let (x, z) = (world[0] / vary.scale_m, world[2] / vary.scale_m);
    let p = sin_turns(x + 0.17) * sin_turns(z + 0.59);
    let q = sin_turns(0.437 * x - 0.9 * z + 0.11) * sin_turns(0.9 * x + 0.437 * z + 0.43);
    [p, q]
}

/// `color` with its hue turned by `turns` of a full turn about the gray axis.
fn turn_hue(color: [f32; 3], turns: f32) -> [f32; 3] {
    let (s, c) = (sin_turns(turns), cos_turns(turns));
    let [r, g, b] = color;
    // Rodrigues' rotation about (1, 1, 1) / sqrt(3).
    const K: f32 = 0.577_350_26;
    let along = (r + g + b) * (1.0 - c) / 3.0;
    [
        r * c + K * (b - g) * s + along,
        g * c + K * (r - b) * s + along,
        b * c + K * (g - r) * s + along,
    ]
    // (A strong color turns past black.)
    .map(|v| v.max(0.0))
}

impl SurfacePalette<'_> {
    /// The pixel at `at`, the reference of `palette.wgsl`.
    ///
    /// `tints`: the four color slots. `sample(entry, uv)` reads a surface's
    /// two layers, `dirt(uv)` the dirt texture (called only with one).
    ///
    /// Surfaces meet by height: each counts `b + h * blend * min(8b, 1)` past
    /// the highest less `blend`, times `min(8b, 1)`. The last factor takes a
    /// corner's surface to nothing on the edge across from it, so the two
    /// triangles of that edge agree.
    pub fn shade(
        &self,
        at: &PalettePoint,
        tints: [Color; MAX_TINTS],
        mut sample: impl FnMut(u8, [f32; 2]) -> PaletteTexel,
        mut dirt: impl FnMut([f32; 2]) -> [f32; 4],
    ) -> PaletteShade {
        let vary = self.vary();
        let noise = variation(vary, at.world);
        let planar = || {
            let p = nearest_plane(at.world, at.normal);
            [p[0] / self.span_m(), p[1] / self.span_m()]
        };
        // Equal surfaces are one: their weights add.
        let mut share = at.bary;
        for i in 1..3 {
            if let Some(first) = (0..i).find(|&k| at.entries[k] == at.entries[i]) {
                share[first] += share[i];
                share[i] = 0.0;
            }
        }
        let blend = self.blend();
        let mut texels = [None; 3];
        let mut score = [0.0f32; 3];
        let mut edge = [0.0f32; 3];
        for i in 0..3 {
            let merged = (0..i).any(|k| at.entries[k] == at.entries[i]);
            let Some(e) = self.entry(at.entries[i] as usize).filter(|_| !merged) else {
                continue;
            };
            let base = if e.project { planar() } else { at.uv };
            let uv = [base[0] * e.uv_scale, base[1] * e.uv_scale];
            let mut t = sample(at.entries[i], uv);
            if e.untile {
                // `SurfaceLayers::untile_uv`'s turn and scale.
                let (c, s) = (-0.689_540_5, 0.724_247_1);
                let k = crate::layers::UNTILE_SCALE;
                let turned = [
                    (c * uv[0] - s * uv[1]) * k + 0.5,
                    (s * uv[0] + c * uv[1]) * k + 0.25,
                ];
                let mut other = sample(at.entries[i], turned);
                // Its directions are the turned texture's: turn them back.
                // (Up the picture is against v, so the turn reads forward.)
                let [x, y] = [0, 1].map(|k| other.maps[k] * 255.0 - 128.0);
                other.maps[0] = (c * x - s * y + 128.0) / 255.0;
                other.maps[1] = (s * x + c * y + 128.0) / 255.0;
                let m = smooth(0.35, 0.65, 0.5 + 0.5 * noise[1]);
                for (a, b) in t.color.iter_mut().zip(other.color) {
                    *a += (b - *a) * m;
                }
                for (a, b) in t.maps.iter_mut().zip(other.maps) {
                    *a += (b - *a) * m;
                }
            }
            edge[i] = (share[i] * 8.0).clamp(0.0, 1.0);
            score[i] = share[i] + t.maps[3] * blend * edge[i];
            texels[i] = Some((t, e));
        }
        let floor = score[0].max(score[1]).max(score[2]) - blend;
        let mut weights: [f32; 3] = core::array::from_fn(|i| (score[i] - floor).max(0.0) * edge[i]);
        let sum = weights[0] + weights[1] + weights[2];
        if sum > 0.0 {
            weights = weights.map(|w| w / sum);
        }
        let mut out = PaletteShade {
            color: [0.0; 3],
            normal: [0.0; 2],
            roughness: 0.0,
            height: 0.0,
            gloss: 0.0,
            occlusion: at.occlusion,
            weights,
        };
        for (texel, w) in texels.iter().zip(weights) {
            let Some((t, e)) = texel else {
                continue;
            };
            let tint = match e.tint {
                0 => [1.0; 3],
                slot => {
                    let c = tints[slot as usize - 1];
                    [c.r, c.g, c.b].map(|v| v as f32 / 255.0)
                }
            };
            for k in 0..3 {
                out.color[k] += w * t.color[k] * tint[k];
            }
            out.normal[0] += w * t.maps[0];
            out.normal[1] += w * t.maps[1];
            out.roughness += w * t.maps[2];
            out.height += w * t.maps[3];
            // A multiplier past 1 sharpens a rough surface, never past a
            // mirror.
            out.gloss += w * ((1.0 - t.maps[2]) * e.gloss).min(1.0);
        }
        let bright = 1.0 + vary.brightness * 0.5 * (noise[0] + noise[1]);
        out.color = turn_hue(out.color, vary.hue * 0.5 * (noise[0] - noise[1])).map(|v| v * bright);
        if self.dirt().is_some() {
            let plane = if self.dirt_projected() {
                nearest_plane(at.world, at.normal)
            } else {
                at.uv
            };
            let d = dirt([plane[0] * self.dirt_scale(), plane[1] * self.dirt_scale()]);
            let a = ((at.dirt - (1.0 - d[3])) * 4.0).clamp(0.0, 1.0);
            for (c, d) in out.color.iter_mut().zip(d) {
                *c *= 1.0 + (d - 1.0) * a;
            }
        }
        out
    }
}

fn smooth(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
