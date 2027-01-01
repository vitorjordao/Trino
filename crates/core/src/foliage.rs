//! Foliage patches: the `TFOL` blob a scene's bake writes (issue #374,
//! ADR 0130) and its reader, without allocation.
//!
//! A scatter places thousands of plants. The blob groups them into
//! [`PATCH_SIZE`] squares, each with its bounds (so a whole patch is culled at
//! once) and one run of plants per species, ordered by rank: drawing the
//! first `k` of a run keeps an even share of it at a distance.
//!
//! Little endian:
//!
//! ```text
//! 0   "TFOL"
//! 4   u16 version, u16 species count
//! 8   u32 patch count, u32 run count, u32 plant count
//! 20  f32 patch size, metres
//! 24  species  n × 8:  u32 model id, u8 wind (/255), 3 zero
//!     patches  p × 40: i32 x, i32 z, f32 min[3], f32 max[3], u32 first run, u32 run count
//!     runs     r × 12: u16 species, u16 zero, u32 first plant, u32 count
//!     plants   i × 16: u16 pos[3] within the patch bounds, i8 up[2]
//!                      (octahedral), u16 yaw (turns), u16 scale (1/4096),
//!                      u8 tint[3], u8 rank
//! ```

use crate::math::Color;
use crate::math3d::{Quat, to_i32};
use crate::render::ModelId;
use crate::{Mat34, Vec3};

pub const TFOL_MAGIC: &[u8; 4] = b"TFOL";
pub const TFOL_VERSION: u16 = 1;
/// Side of a patch on the XZ plane, metres.
pub const PATCH_SIZE: f32 = 8.0;
pub const HEADER_BYTES: usize = 24;
pub const SPECIES_BYTES: usize = 8;
pub const PATCH_BYTES: usize = 40;
pub const RUN_BYTES: usize = 12;
pub const PLANT_BYTES: usize = 16;
/// Most species a blob names.
pub const MAX_SPECIES: usize = 16;
/// Steps of a plant's scale per 1.0.
pub const SCALE_STEPS: f32 = 4096.0;

/// Why a blob is not a `TFOL`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FoliageError {
    /// Shorter than its header, or not the size its counts say.
    Size,
    Magic,
    Version,
    /// A run or a patch points past its table, or names no species.
    Range,
    /// A float that is not finite, or bounds the wrong way round.
    Value,
}

/// A parsed `TFOL`.
#[derive(Clone, Copy, Debug)]
pub struct Foliage<'a> {
    species: &'a [u8],
    patches: &'a [u8],
    runs: &'a [u8],
    plants: &'a [u8],
    patch_size: f32,
}

/// One species of a blob.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Species {
    pub model: ModelId,
    /// How much the wind moves it, 0..=255.
    pub wind: u8,
}

/// One patch.
#[derive(Clone, Copy, Debug)]
pub struct Patch<'a> {
    /// Its square on the XZ plane, in patches.
    pub x: i32,
    pub z: i32,
    /// The box of its plants' roots.
    pub min: Vec3,
    pub max: Vec3,
    runs: &'a [u8],
    plants: &'a [u8],
}

/// The plants of one species in one patch.
#[derive(Clone, Copy, Debug)]
pub struct Run<'a> {
    pub species: u16,
    plants: &'a [u8],
    min: Vec3,
    max: Vec3,
}

/// One plant.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plant {
    pub pos: Vec3,
    /// Its up axis, unit.
    pub up: Vec3,
    /// Turn about its up axis, 1/65536 of a turn.
    pub yaw: u16,
    pub scale: f32,
    /// Multiplies the model's colors.
    pub tint: Color,
    /// The top byte of its cell's hash: low ranks stay at a distance.
    pub rank: u8,
}

impl Plant {
    /// Its model matrix: turned about Y, then tipped to `up`, scaled, at
    /// `pos`.
    pub fn matrix(&self) -> Mat34 {
        let turn = self.yaw as f32 / 65536.0 * core::f32::consts::TAU;
        let q = Quat::from_to(Vec3::new(0.0, 1.0, 0.0), self.up)
            * Quat::angle_axis(turn, Vec3::new(0.0, 1.0, 0.0));
        Mat34::from_trs(self.pos, q, Vec3::new(self.scale, self.scale, self.scale))
    }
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

fn vec_at(b: &[u8], at: usize) -> Vec3 {
    Vec3::new(f32_at(b, at), f32_at(b, at + 4), f32_at(b, at + 8))
}

/// `1/127` steps of one octahedral component.
fn oct_byte(v: f32) -> u8 {
    let v = v.clamp(-1.0, 1.0);
    to_i32(v * 127.0 + if v < 0.0 { -0.5 } else { 0.5 }) as i8 as u8
}

fn sign(v: f32) -> f32 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

/// A unit vector as two bytes: an octahedron folded with +Y at the centre, so
/// straight up is `(0, 0)` exactly.
pub fn pack_up(up: Vec3) -> [u8; 2] {
    let l = up.x.abs() + up.y.abs() + up.z.abs();
    if l.is_nan() || l <= 0.0 {
        return [0, 0];
    }
    let (mut x, mut z) = (up.x / l, up.z / l);
    if up.y < 0.0 {
        (x, z) = ((1.0 - z.abs()) * sign(x), (1.0 - x.abs()) * sign(z));
    }
    [oct_byte(x), oct_byte(z)]
}

pub fn unpack_up(b: [u8; 2]) -> Vec3 {
    if b == [0, 0] {
        // Exact, where normalizing would not be.
        return Vec3::new(0.0, 1.0, 0.0);
    }
    let of = |b: u8| (b as i8 as f32 / 127.0).max(-1.0);
    let (mut x, mut z) = (of(b[0]), of(b[1]));
    let y = 1.0 - x.abs() - z.abs();
    if y < 0.0 {
        (x, z) = ((1.0 - z.abs()) * sign(x), (1.0 - x.abs()) * sign(z));
    }
    Vec3::new(x, y, z).normalized()
}

/// A position quantized within `lo..=hi`.
fn quantize(v: f32, lo: f32, hi: f32) -> u16 {
    let span = hi - lo;
    if span.is_nan() || span <= 0.0 {
        return 0;
    }
    let t = (v - lo) / span;
    let t = t.clamp(0.0, 1.0);
    to_i32(t * 65535.0 + 0.5) as u16
}

fn dequantize(q: u16, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * (q as f32 / 65535.0)
}

/// A scale in 1/4096 steps.
fn quantize_scale(s: f32) -> u16 {
    let v = to_i32(s * SCALE_STEPS + 0.5);
    v.clamp(0, u16::MAX as i32) as u16
}

/// The 16 bytes of a plant in a patch whose roots span `bounds`.
pub fn pack_plant(
    bounds: (Vec3, Vec3),
    pos: Vec3,
    up: Vec3,
    yaw: u16,
    scale: f32,
    tint: [u8; 3],
    rank: u8,
) -> [u8; PLANT_BYTES] {
    let (min, max) = bounds;
    let mut out = [0u8; PLANT_BYTES];
    out[0..2].copy_from_slice(&quantize(pos.x, min.x, max.x).to_le_bytes());
    out[2..4].copy_from_slice(&quantize(pos.y, min.y, max.y).to_le_bytes());
    out[4..6].copy_from_slice(&quantize(pos.z, min.z, max.z).to_le_bytes());
    out[6..8].copy_from_slice(&pack_up(up));
    out[8..10].copy_from_slice(&yaw.to_le_bytes());
    out[10..12].copy_from_slice(&quantize_scale(scale).to_le_bytes());
    out[12..15].copy_from_slice(&tint);
    out[15] = rank;
    out
}

fn unpack_plant(b: &[u8], min: Vec3, max: Vec3) -> Plant {
    Plant {
        pos: Vec3::new(
            dequantize(u16_at(b, 0), min.x, max.x),
            dequantize(u16_at(b, 2), min.y, max.y),
            dequantize(u16_at(b, 4), min.z, max.z),
        ),
        up: unpack_up([b[6], b[7]]),
        yaw: u16_at(b, 8),
        scale: u16_at(b, 10) as f32 / SCALE_STEPS,
        tint: Color::rgba(b[12], b[13], b[14], 255),
        rank: b[15],
    }
}

impl<'a> Foliage<'a> {
    /// Check a blob whole: counts, sizes, every range and every bound. What
    /// [`Foliage`] then reads cannot go out of it.
    pub fn parse(data: &'a [u8]) -> Result<Foliage<'a>, FoliageError> {
        if data.len() < HEADER_BYTES {
            return Err(FoliageError::Size);
        }
        if &data[..4] != TFOL_MAGIC {
            return Err(FoliageError::Magic);
        }
        if u16_at(data, 4) != TFOL_VERSION {
            return Err(FoliageError::Version);
        }
        let species = u16_at(data, 6) as usize;
        if species > MAX_SPECIES {
            return Err(FoliageError::Range);
        }
        let (patches, runs, plants) = (u32_at(data, 8), u32_at(data, 12), u32_at(data, 16));
        let patch_size = f32_at(data, 20);
        if !(patch_size > 0.0 && patch_size < f32::MAX) {
            return Err(FoliageError::Value);
        }
        // (u64: the counts come from the file, a u32 product can wrap.)
        let sizes = [
            species as u64 * SPECIES_BYTES as u64,
            patches as u64 * PATCH_BYTES as u64,
            runs as u64 * RUN_BYTES as u64,
            plants as u64 * PLANT_BYTES as u64,
        ];
        if HEADER_BYTES as u64 + sizes.iter().sum::<u64>() != data.len() as u64 {
            return Err(FoliageError::Size);
        }
        let mut rest = &data[HEADER_BYTES..];
        let mut table = |n: u64| {
            let (t, r) = rest.split_at(n as usize);
            rest = r;
            t
        };
        let out = Foliage {
            species: table(sizes[0]),
            patches: table(sizes[1]),
            runs: table(sizes[2]),
            plants: table(sizes[3]),
            patch_size,
        };
        for r in out.runs.as_chunks::<RUN_BYTES>().0 {
            let end = u32_at(r, 4) as u64 + u32_at(r, 8) as u64;
            if u16_at(r, 0) as usize >= species || end > plants as u64 {
                return Err(FoliageError::Range);
            }
        }
        for p in out.patches.as_chunks::<PATCH_BYTES>().0 {
            let (min, max) = (vec_at(p, 8), vec_at(p, 20));
            let ordered = min.x <= max.x && min.y <= max.y && min.z <= max.z;
            let finite = [min.x, min.y, min.z, max.x, max.y, max.z]
                .iter()
                .all(|v| v.is_finite());
            if !(ordered && finite) {
                return Err(FoliageError::Value);
            }
            if u32_at(p, 32) as u64 + u32_at(p, 36) as u64 > runs as u64 {
                return Err(FoliageError::Range);
            }
        }
        Ok(out)
    }

    pub fn patch_size(&self) -> f32 {
        self.patch_size
    }

    pub fn species_count(&self) -> usize {
        self.species.len() / SPECIES_BYTES
    }

    pub fn species(&self, i: usize) -> Option<Species> {
        let at = i.checked_mul(SPECIES_BYTES)?;
        let b = self.species.get(at..at + SPECIES_BYTES)?;
        Some(Species {
            model: ModelId(u32_at(b, 0)),
            wind: b[4],
        })
    }

    pub fn patch_count(&self) -> usize {
        self.patches.len() / PATCH_BYTES
    }

    /// The plants of every patch.
    pub fn plant_count(&self) -> usize {
        self.plants.len() / PLANT_BYTES
    }

    pub fn patches(&self) -> impl Iterator<Item = Patch<'a>> + 'a {
        let (runs, plants) = (self.runs, self.plants);
        self.patches
            .as_chunks::<PATCH_BYTES>()
            .0
            .iter()
            .map(move |p| {
                let first = u32_at(p, 32) as usize * RUN_BYTES;
                let end = first + u32_at(p, 36) as usize * RUN_BYTES;
                Patch {
                    x: u32_at(p, 0) as i32,
                    z: u32_at(p, 4) as i32,
                    min: vec_at(p, 8),
                    max: vec_at(p, 20),
                    runs: &runs[first..end],
                    plants,
                }
            })
    }
}

impl<'a> Patch<'a> {
    pub fn runs(&self) -> impl Iterator<Item = Run<'a>> + 'a {
        let (plants, min, max) = (self.plants, self.min, self.max);
        self.runs.as_chunks::<RUN_BYTES>().0.iter().map(move |r| {
            let first = u32_at(r, 4) as usize * PLANT_BYTES;
            let end = first + u32_at(r, 8) as usize * PLANT_BYTES;
            Run {
                species: u16_at(r, 0),
                plants: &plants[first..end],
                min,
                max,
            }
        })
    }
}

impl<'a> Run<'a> {
    pub fn len(&self) -> usize {
        self.plants.len() / PLANT_BYTES
    }

    pub fn is_empty(&self) -> bool {
        self.plants.is_empty()
    }

    pub fn plant(&self, i: usize) -> Option<Plant> {
        let at = i.checked_mul(PLANT_BYTES)?;
        let b = self.plants.get(at..at + PLANT_BYTES)?;
        Some(unpack_plant(b, self.min, self.max))
    }

    /// Lowest rank first.
    pub fn plants(&self) -> impl Iterator<Item = Plant> + 'a {
        let (min, max) = (self.min, self.max);
        self.plants
            .as_chunks::<PLANT_BYTES>()
            .0
            .iter()
            .map(move |b| unpack_plant(b, min, max))
    }
}
