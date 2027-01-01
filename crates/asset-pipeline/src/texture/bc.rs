//! PC block compression (BCn, `wgpu::Features::TEXTURE_COMPRESSION_BC`):
//! what the PC bake writes next to a sprite's master when its PC format is
//! one of these, and what the PC uploads when the GPU samples it
//! (`trino-runner-pc`; a GPU without BC gets [`BcFormat::decode`]).
//!
//! - **BC1** (4 bits a texel): color, 1-bit alpha (texpresso, cluster fit).
//! - **BC3** (8): BC1 color plus an 8-level alpha block (texpresso).
//! - **BC4** (4) and **BC5** (8): one and two channels of numbers, each block
//!   its own 8-step ramp; for data maps alone ([`super::Kind`], issue #365).
//! - **BC7** (8): mode 6 only (one subset, RGBA endpoints with p-bits,
//!   16-level indices), encoded here: deterministic, no native code. A data
//!   map takes modes 4 and 5 too ([`super::bc7_planes`]).
//!
//! Every format is decoded with `bcdec_rs`, which knows nothing of these
//! encoders, so a preview is what any BC GPU samples. Blocks are 4×4
//! texels in row-major block order (wgpu's layout); the side lengths must
//! be multiples of 4 (`auto` keeps RGBA8 otherwise).
//!
//! **Not for colors:** BC4 and BC5 sample as (r, 0, 0, 1) and (r, g, 0, 1),
//! and wgpu has no texture swizzle, so neither can mean "gray" or "gray
//! with alpha" without a shader per format. A white mask goes BC3 (its
//! color endpoints are exact), a gray image BC1. A shader that reads a
//! normal or a height map knows its channels, so those take them.

use trino_core::SpriteAlpha;
use trino_core::mip::MipAlpha;

/// The first bytes of a `.bc` file that sits beside its RGBA8 master (then
/// u32 width, u32 height, u32 [`BcFormat::code`], the blocks).
pub const BESIDE_MASTER: &[u8; 4] = b"TBCN";

/// The first bytes of a `.bc` file that is the whole sprite, as a package
/// ships it (issue #309): the same, with [`Traits`] in 4 bytes before the
/// blocks.
pub const BLOCKS: &[u8; 4] = b"TBCS";

/// What a sprite's master says of it and its blocks don't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Traits {
    /// The mipmap chain it asks for: the blocks then hold every level.
    pub chain: Option<MipAlpha>,
    /// The master's alpha. Compression moves alpha, and with it the class.
    pub alpha: SpriteAlpha,
}

const CHAINS: [Option<MipAlpha>; 5] = [
    None,
    Some(MipAlpha::Opacity),
    Some(MipAlpha::Data),
    Some(MipAlpha::Linear),
    Some(MipAlpha::Normal),
];
const ALPHAS: [SpriteAlpha; 3] = [SpriteAlpha::Opaque, SpriteAlpha::Cutout, SpriteAlpha::Blend];

/// A [`BLOCKS`] file.
pub struct BlockSprite<'a> {
    pub width: u32,
    pub height: u32,
    pub format: BcFormat,
    pub traits: Traits,
    pub blocks: &'a [u8],
}

impl<'a> BlockSprite<'a> {
    pub fn write(&self) -> Vec<u8> {
        let mut out = BLOCKS.to_vec();
        for v in [self.width, self.height, self.format.code()] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let chain = CHAINS.iter().position(|&c| c == self.traits.chain);
        let alpha = ALPHAS.iter().position(|&a| a == self.traits.alpha);
        let index = |i: Option<usize>| i.expect("every value is listed") as u8;
        out.extend_from_slice(&[index(chain), index(alpha), 0, 0]);
        out.extend_from_slice(self.blocks);
        out
    }

    /// `None` when `file` is not a whole one.
    pub fn parse(file: &'a [u8]) -> Option<BlockSprite<'a>> {
        let (head, blocks) = file.split_at_checked(20)?;
        let u32_at = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
        let (width, height) = (u32_at(4), u32_at(8));
        let traits = Traits {
            chain: *CHAINS.get(head[16] as usize)?,
            alpha: *ALPHAS.get(head[17] as usize)?,
        };
        let format = BcFormat::from_code(u32_at(12))?;
        let levels = match traits.chain {
            Some(_) => trino_core::mip::levels(width, height) as usize,
            None => 1,
        };
        let whole = head.starts_with(BLOCKS)
            && BcFormat::fits(width, height)
            && format.levels(width, height, blocks)?.len() == levels;
        whole.then_some(BlockSprite {
            width,
            height,
            format,
            traits,
            blocks,
        })
    }
}

/// A PC block-compressed format, as the manifest names it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum BcFormat {
    Bc1,
    Bc3,
    Bc4,
    Bc5,
    Bc7,
}

impl BcFormat {
    pub const ALL: [BcFormat; 5] = [
        BcFormat::Bc1,
        BcFormat::Bc3,
        BcFormat::Bc4,
        BcFormat::Bc5,
        BcFormat::Bc7,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BcFormat::Bc1 => "BC1",
            BcFormat::Bc3 => "BC3",
            BcFormat::Bc4 => "BC4",
            BcFormat::Bc5 => "BC5",
            BcFormat::Bc7 => "BC7",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// The tag in a baked `TBCN` file (`crate::bake`).
    pub fn code(self) -> u32 {
        match self {
            BcFormat::Bc1 => 1,
            BcFormat::Bc3 => 3,
            BcFormat::Bc4 => 4,
            BcFormat::Bc5 => 5,
            BcFormat::Bc7 => 7,
        }
    }

    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.code() == code)
    }

    pub fn block_bytes(self) -> usize {
        match self {
            BcFormat::Bc1 | BcFormat::Bc4 => 8,
            BcFormat::Bc3 | BcFormat::Bc5 | BcFormat::Bc7 => 16,
        }
    }

    pub fn bits_per_texel(self) -> u32 {
        self.block_bytes() as u32 / 2
    }

    /// Can a `width` × `height` texture be stored in BCn? (whole blocks)
    pub fn fits(width: u32, height: u32) -> bool {
        width > 0 && height > 0 && width.is_multiple_of(4) && height.is_multiple_of(4)
    }

    /// Bytes of a `width` × `height` texture in this format.
    pub fn texture_bytes(self, width: u32, height: u32) -> u64 {
        (width as u64 / 4) * (height as u64 / 4) * self.block_bytes() as u64
    }

    /// Bytes of a `width`×`height` mipmap chain's blocks, every level
    /// (`trino_core::mip::levels`; one level when it can't carry a chain).
    pub fn chain_bytes(self, width: u32, height: u32) -> u64 {
        (0..trino_core::mip::levels(width, height))
            .map(|l| {
                let (lw, lh) = trino_core::mip::level_size(width, height, l);
                self.texture_bytes(lw, lh)
            })
            .sum()
    }

    /// Encode `rgba` and its mipmap chain (Bongo-Kart #178): the chain
    /// `trino_core::mip` makes, each level's blocks after the one before.
    /// One level when the size can't carry a chain.
    pub fn encode_chain(self, width: u32, height: u32, rgba: &[u8], mean: MipAlpha) -> Vec<u8> {
        if !trino_core::mip::chainable(width, height) {
            return self.encode(width, height, rgba);
        }
        let mut chain = vec![0u8; trino_core::mip::rgba8_chain_bytes(width, height)];
        chain[..rgba.len()].copy_from_slice(rgba);
        trino_core::mip::fill_rgba8_chain_with(&mut chain, width, height, mean);
        let mut out = Vec::with_capacity(self.chain_bytes(width, height) as usize);
        for l in 0..trino_core::mip::levels(width, height) {
            let (lw, lh) = trino_core::mip::level_size(width, height, l);
            let at = trino_core::mip::rgba8_level_offset(width, height, l);
            let level = &chain[at..at + (lw * lh * 4) as usize];
            out.extend_from_slice(&match mean {
                MipAlpha::Opacity | MipAlpha::Data => self.encode(lw, lh, level),
                MipAlpha::Linear | MipAlpha::Normal => self.encode_numbers(lw, lh, level),
            });
        }
        out
    }

    /// Split a chain's blocks ([`BcFormat::encode_chain`]) into its levels;
    /// `None` when `data` is not one level or the whole chain.
    pub fn levels(self, width: u32, height: u32, data: &[u8]) -> Option<Vec<&[u8]>> {
        if data.len() as u64 == self.texture_bytes(width, height) {
            return Some(vec![data]);
        }
        if !trino_core::mip::chainable(width, height)
            || data.len() as u64 != self.chain_bytes(width, height)
        {
            return None;
        }
        let mut rest = data;
        let mut out = Vec::new();
        for l in 0..trino_core::mip::levels(width, height) {
            let (lw, lh) = trino_core::mip::level_size(width, height, l);
            let (level, tail) = rest.split_at(self.texture_bytes(lw, lh) as usize);
            out.push(level);
            rest = tail;
        }
        Some(out)
    }

    /// Encode row-major RGBA8 (`width`, `height` multiples of 4).
    pub fn encode(self, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        self.encode_with(width, height, rgba, bc7_encode_block)
    }

    /// [`BcFormat::encode`] for a data map, whose channels don't rise and fall
    /// together: its BC7 blocks may lay one of them apart. (A color keeps the
    /// bytes it has always had.)
    pub fn encode_numbers(self, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        self.encode_with(width, height, rgba, super::bc7_planes::encode_block)
    }

    fn encode_with(
        self,
        width: u32,
        height: u32,
        rgba: &[u8],
        bc7: fn(&[[u8; 4]; 16]) -> [u8; 16],
    ) -> Vec<u8> {
        assert!(
            Self::fits(width, height),
            "{width}x{height}: not whole 4x4 blocks"
        );
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let (w, h) = (width as usize, height as usize);
        match self {
            BcFormat::Bc1 | BcFormat::Bc3 => {
                let format = if self == BcFormat::Bc1 {
                    texpresso::Format::Bc1
                } else {
                    texpresso::Format::Bc3
                };
                let mut out = vec![0u8; format.compressed_size(w, h)];
                let params = texpresso::Params {
                    algorithm: texpresso::Algorithm::ClusterFit,
                    // PSNR weighs channels alike; colors under low alpha
                    // count less (`super::psnr` premultiplies).
                    weights: texpresso::COLOUR_WEIGHTS_UNIFORM,
                    weigh_colour_by_alpha: true,
                };
                format.compress(rgba, w, h, params, &mut out);
                out
            }
            BcFormat::Bc4 | BcFormat::Bc5 | BcFormat::Bc7 => {
                let mut out = Vec::with_capacity(w * h / 16 * self.block_bytes());
                for by in (0..h).step_by(4) {
                    for bx in (0..w).step_by(4) {
                        let block: [[u8; 4]; 16] = core::array::from_fn(|i| {
                            let o = ((by + i / 4) * w + bx + i % 4) * 4;
                            [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
                        });
                        let channel = |c: usize| bc4_encode_block(&block.map(|p| p[c]));
                        match self {
                            BcFormat::Bc4 => out.extend_from_slice(&channel(0)),
                            BcFormat::Bc5 => {
                                out.extend_from_slice(&channel(0));
                                out.extend_from_slice(&channel(1));
                            }
                            _ => out.extend_from_slice(&bc7(&block)),
                        }
                    }
                }
                out
            }
        }
    }

    /// Decode blocks to row-major RGBA8 (what a BC GPU samples). `None`
    /// when `data` is not `width` × `height` of this format.
    pub fn decode(self, width: u32, height: u32, data: &[u8]) -> Option<Vec<u8>> {
        if !Self::fits(width, height) || data.len() as u64 != self.texture_bytes(width, height) {
            return None;
        }
        let (w, h) = (width as usize, height as usize);
        let mut out = vec![0u8; w * h * 4];
        let pitch = w * 4;
        let mut blocks = data.chunks_exact(self.block_bytes());
        for by in (0..h).step_by(4) {
            for bx in (0..w).step_by(4) {
                let block = blocks.next()?;
                let dst = &mut out[by * pitch + bx * 4..];
                match self {
                    BcFormat::Bc1 => bcdec_rs::bc1(block, dst, pitch),
                    BcFormat::Bc3 => bcdec_rs::bc3(block, dst, pitch),
                    // The channels a format lacks are 0, and alpha 1, as the
                    // GPU samples them.
                    BcFormat::Bc4 | BcFormat::Bc5 => {
                        let mut texels = [[0u8, 0, 0, 255]; 16];
                        for (c, half) in block.as_chunks::<8>().0.iter().enumerate() {
                            let mut one = [0u8; 16];
                            bcdec_rs::bc4(half, &mut one, 4, false);
                            for (t, v) in texels.iter_mut().zip(one) {
                                t[c] = v;
                            }
                        }
                        for (y, row) in texels.as_chunks::<4>().0.iter().enumerate() {
                            dst[y * pitch..][..16].copy_from_slice(row.as_flattened());
                        }
                    }
                    BcFormat::Bc7 => bcdec_rs::bc7(block, dst, pitch),
                }
            }
        }
        Some(out)
    }

    /// What a BC GPU samples from `rgba` in this format.
    pub fn preview(self, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        self.decode(width, height, &self.encode(width, height, rgba))
            .expect("own encoding decodes")
    }

    /// [`BcFormat::preview`] of a data map.
    pub fn preview_numbers(self, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        self.decode(width, height, &self.encode_numbers(width, height, rgba))
            .expect("own encoding decodes")
    }
}

// ---------------------------------------------------------------------------
// BC4 (BC5 is two of them): 8 bytes for 16 values of one channel. With
// `e0 > e1` the six steps between them, else four steps plus 0 and 255.
// Whole numbers and a least-squares fit of the ends: the same bytes on every
// machine.

/// The eight values a block's indices name.
fn bc4_palette(e0: u8, e1: u8) -> [u8; 8] {
    let (a, b) = (e0 as u32, e1 as u32);
    // In thirds of the last step, rounded, as the decoders do.
    let step = |k: u32, n: u32| (((n - k) * a + k * b + n / 2) / n) as u8;
    if e0 > e1 {
        [
            e0,
            e1,
            step(1, 7),
            step(2, 7),
            step(3, 7),
            step(4, 7),
            step(5, 7),
            step(6, 7),
        ]
    } else {
        [
            e0,
            e1,
            step(1, 5),
            step(2, 5),
            step(3, 5),
            step(4, 5),
            0,
            255,
        ]
    }
}

/// The squared error and the nearest indices between two ends.
fn bc4_eval(block: &[u8; 16], e0: u8, e1: u8) -> (u32, [u8; 16]) {
    let pal = bc4_palette(e0, e1);
    let mut err = 0u32;
    let mut idx = [0u8; 16];
    for (i, &t) in block.iter().enumerate() {
        let mut best = (u32::MAX, 0u8);
        for (k, &p) in pal.iter().enumerate() {
            let d = p as i32 - t as i32;
            let e = (d * d) as u32;
            if e < best.0 {
                best = (e, k as u8);
            }
        }
        err += best.0;
        idx[i] = best.1;
    }
    (err, idx)
}

/// The ends that fit `block` best with the indices as they are.
fn bc4_refit(block: &[u8; 16], idx: &[u8; 16], eight: bool) -> Option<(f32, f32)> {
    let (mut aa, mut ab, mut bb, mut ax, mut bx) = (0f32, 0f32, 0f32, 0f32, 0f32);
    for (&t, &k) in block.iter().zip(idx) {
        // How far along from `e0` to `e1` the index is; the two constants
        // say nothing about the ends.
        let b = match (k, eight) {
            (0 | 1, _) => k as f32,
            (_, true) => (k - 1) as f32 / 7.0,
            (2..6, false) => (k - 1) as f32 / 5.0,
            _ => continue,
        };
        let a = 1.0 - b;
        aa += a * a;
        ab += a * b;
        bb += b * b;
        ax += a * t as f32;
        bx += b * t as f32;
    }
    let det = aa * bb - ab * ab;
    if det.abs() < 1e-6 {
        return None;
    }
    let e0 = ((ax * bb - bx * ab) / det).clamp(0.0, 255.0);
    let e1 = ((bx * aa - ax * ab) / det).clamp(0.0, 255.0);
    Some((e0, e1))
}

/// Encode one 4×4 block of one channel. Deterministic.
pub fn bc4_encode_block(block: &[u8; 16]) -> [u8; 8] {
    let ends = |values: &mut dyn Iterator<Item = u8>| {
        values.fold((255u8, 0u8), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let (lo, hi) = ends(&mut block.iter().copied());
    if lo == hi {
        return [lo, lo, 0, 0, 0, 0, 0, 0];
    }
    let mut best = bc4_search(block, (hi, lo), true);
    // With a 0 or a 255 in the block, the other kind has them for free and
    // spends its steps on what lies between.
    if lo == 0 || hi == 255 {
        let (lo, hi) = ends(&mut block.iter().copied().filter(|v| !matches!(v, 0 | 255)));
        let inner = if lo <= hi { (lo, hi) } else { (0, 255) };
        let other = bc4_search(block, inner, false);
        if other.0 < best.0 {
            best = other;
        }
    }
    let (_, (e0, e1), idx) = best;
    let bits = idx
        .iter()
        .enumerate()
        .fold(0u64, |b, (i, &k)| b | (k as u64) << (3 * i));
    let mut out = [0u8; 8];
    out[..2].copy_from_slice(&[e0, e1]);
    out[2..].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// The best (error, ends, indices) from `start`: refit and look one step
/// around, while it helps.
fn bc4_search(block: &[u8; 16], start: (u8, u8), eight: bool) -> (u32, (u8, u8), [u8; 16]) {
    let (err, idx) = bc4_eval(block, start.0, start.1);
    let mut best = (err, start, idx);
    for _ in 0..2 {
        let Some((f0, f1)) = bc4_refit(block, &best.2, eight) else {
            break;
        };
        let before = best.0;
        for d0 in -1..=1 {
            for d1 in -1..=1 {
                let e0 = (f0.round() as i32 + d0).clamp(0, 255) as u8;
                let e1 = (f1.round() as i32 + d1).clamp(0, 255) as u8;
                if (e0 > e1) != eight {
                    continue;
                }
                let (err, idx) = bc4_eval(block, e0, e1);
                if err < best.0 {
                    best = (err, (e0, e1), idx);
                }
            }
        }
        if best.0 == before {
            break;
        }
    }
    best
}

// ---------------------------------------------------------------------------
// BC7 mode 6: one subset, RGBA endpoints of 7 bits plus a p-bit each, 4-bit
// indices (the first one 3 bits, the "anchor").

const BC7_WEIGHTS: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

fn bc7_lerp(e0: [u32; 4], e1: [u32; 4], w: u32) -> [u32; 4] {
    core::array::from_fn(|c| ((64 - w) * e0[c] + w * e1[c] + 32) >> 6)
}

/// Endpoints quantized with their p-bits: the 8-bit values the GPU expands.
fn bc7_quantize(e: [f32; 4], p: u32) -> ([u32; 4], [u32; 4]) {
    let q: [u32; 4] =
        core::array::from_fn(|c| ((e[c] - p as f32) / 2.0).round().clamp(0.0, 127.0) as u32);
    (q, q.map(|v| (v << 1) | p))
}

/// The best index of every texel for two expanded endpoints, and the
/// squared error.
fn bc7_indices(block: &[[u8; 4]; 16], e0: [u32; 4], e1: [u32; 4]) -> (u32, [u8; 16]) {
    let palette: [[u32; 4]; 16] = core::array::from_fn(|k| bc7_lerp(e0, e1, BC7_WEIGHTS[k]));
    let mut err = 0;
    let mut idx = [0u8; 16];
    for (i, t) in block.iter().enumerate() {
        let mut best = (u32::MAX, 0u8);
        for (k, p) in palette.iter().enumerate() {
            let e: u32 = (0..4)
                .map(|c| {
                    let d = p[c] as i32 - t[c] as i32;
                    (d * d) as u32
                })
                .sum();
            if e < best.0 {
                best = (e, k as u8);
            }
        }
        err += best.0;
        idx[i] = best.1;
    }
    (err, idx)
}

/// An encoding: error, 7-bit endpoints, p-bits, indices.
type Bc7Choice = (u32, [[u32; 4]; 2], [u32; 2], [u8; 16]);

/// The best p-bits for two float endpoints.
fn bc7_fit(block: &[[u8; 4]; 16], e0: [f32; 4], e1: [f32; 4]) -> Bc7Choice {
    let mut best: Option<Bc7Choice> = None;
    for p0 in 0..2 {
        for p1 in 0..2 {
            let (q0, x0) = bc7_quantize(e0, p0);
            let (q1, x1) = bc7_quantize(e1, p1);
            let (err, idx) = bc7_indices(block, x0, x1);
            if best.as_ref().is_none_or(|b| err < b.0) {
                best = Some((err, [q0, q1], [p0, p1], idx));
            }
        }
    }
    best.expect("four candidates")
}

/// Least-squares endpoints for fixed indices (`None` when every texel has
/// the same weight).
fn bc7_refit(block: &[[u8; 4]; 16], idx: &[u8; 16]) -> Option<([f32; 4], [f32; 4])> {
    let (mut aa, mut ab, mut bb) = (0f32, 0f32, 0f32);
    let (mut ax, mut bx) = ([0f32; 4], [0f32; 4]);
    for (t, &k) in block.iter().zip(idx) {
        let b = BC7_WEIGHTS[k as usize] as f32 / 64.0;
        let a = 1.0 - b;
        aa += a * a;
        ab += a * b;
        bb += b * b;
        for c in 0..4 {
            ax[c] += a * t[c] as f32;
            bx[c] += b * t[c] as f32;
        }
    }
    let det = aa * bb - ab * ab;
    if det.abs() < 1e-6 {
        return None;
    }
    let e0 = core::array::from_fn(|c| ((ax[c] * bb - bx[c] * ab) / det).clamp(0.0, 255.0));
    let e1 = core::array::from_fn(|c| ((bx[c] * aa - ax[c] * ab) / det).clamp(0.0, 255.0));
    Some((e0, e1))
}

/// Encode one 4×4 block (row-major RGBA8) as BC7 mode 6: endpoints along
/// the principal axis of the block's colors, the best p-bits, then two
/// least-squares refits. Deterministic.
pub fn bc7_encode_block(block: &[[u8; 4]; 16]) -> [u8; 16] {
    bc7_mode6(block).1
}

/// [`bc7_encode_block`] and its squared error.
pub(super) fn bc7_mode6(block: &[[u8; 4]; 16]) -> (u32, [u8; 16]) {
    let px: [[f32; 4]; 16] = block.map(|t| t.map(|v| v as f32));
    let mean: [f32; 4] = core::array::from_fn(|c| px.iter().map(|p| p[c]).sum::<f32>() / 16.0);
    let mut cov = [[0f32; 4]; 4];
    for p in &px {
        for i in 0..4 {
            for j in 0..4 {
                cov[i][j] += (p[i] - mean[i]) * (p[j] - mean[j]);
            }
        }
    }
    // Power iteration from the widest channel's direction.
    let mut axis = [1f32; 4];
    for _ in 0..8 {
        let next: [f32; 4] = core::array::from_fn(|i| (0..4).map(|j| cov[i][j] * axis[j]).sum());
        let len = next.iter().map(|v| v * v).sum::<f32>().sqrt();
        if len < 1e-6 {
            break;
        }
        axis = next.map(|v| v / len);
    }
    let (mut lo, mut hi) = (0f32, 0f32);
    for p in &px {
        let t: f32 = (0..4).map(|c| (p[c] - mean[c]) * axis[c]).sum();
        lo = lo.min(t);
        hi = hi.max(t);
    }
    let e0 = core::array::from_fn(|c| (mean[c] + lo * axis[c]).clamp(0.0, 255.0));
    let e1 = core::array::from_fn(|c| (mean[c] + hi * axis[c]).clamp(0.0, 255.0));
    let mut best = bc7_fit(block, e0, e1);
    for _ in 0..2 {
        let Some((r0, r1)) = bc7_refit(block, &best.3) else {
            break;
        };
        let next = bc7_fit(block, r0, r1);
        if next.0 >= best.0 {
            break;
        }
        best = next;
    }
    let (err, mut q, mut p, mut idx) = best;
    // The anchor (texel 0) stores 3 bits: its index must be below 8.
    if idx[0] >= 8 {
        q.swap(0, 1);
        p.swap(0, 1);
        idx = idx.map(|k| 15 - k);
    }
    let mut bits = 1u128 << 6; // mode 6
    let mut at = 7;
    let mut put = |v: u128, n: u32| {
        bits |= v << at;
        at += n;
    };
    for (a, b) in q[0].iter().zip(&q[1]) {
        put(*a as u128, 7);
        put(*b as u128, 7);
    }
    put(p[0] as u128, 1);
    put(p[1] as u128, 1);
    put(idx[0] as u128, 3);
    for &k in &idx[1..] {
        put(k as u128, 4);
    }
    (err, bits.to_le_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let mut s = 0x9e37_79b9u32;
        (0..w * h)
            .flat_map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let (x, y) = (i % w, i / w);
                let n = s & 31;
                let a = if alpha {
                    (y * 255 / (h - 1)) as u8
                } else {
                    255
                };
                [
                    (x * 8 + n).min(255) as u8,
                    (y * 8 + n).min(255) as u8,
                    (255 - x * 4) as u8,
                    a,
                ]
            })
            .collect()
    }

    #[test]
    fn every_format_round_trips_through_an_independent_decoder() {
        for f in BcFormat::ALL {
            // BC1's alpha is one bit: give it an opaque image.
            let rgba = noise(32, 32, f != BcFormat::Bc1);
            let data = f.encode(32, 32, &rgba);
            assert_eq!(data.len() as u64, f.texture_bytes(32, 32), "{f:?}");
            let out = f.decode(32, 32, &data).unwrap();
            let channels = super::super::psnr_channels(&rgba, &out);
            let db = match f {
                BcFormat::Bc4 => channels[0],
                BcFormat::Bc5 => channels[0].min(channels[1]),
                _ => super::super::psnr(&rgba, &out),
            };
            assert!(db > 25.0, "{f:?}: {db:.1} dB");
            assert_eq!(BcFormat::parse(f.name()), Some(f));
            assert_eq!(BcFormat::from_code(f.code()), Some(f));
        }
        assert!(BcFormat::Bc1.decode(32, 32, &[0; 7]).is_none());
        assert!(!BcFormat::fits(30, 32) && BcFormat::fits(4, 8));
    }

    /// The encoder searches the values the decoder really has, for every pair
    /// of ends.
    #[test]
    fn bc4_steps_are_the_decoders() {
        for e0 in 0..=255u8 {
            for e1 in 0..=255u8 {
                let mut block = [e0, e1, 0, 0, 0, 0, 0, 0];
                let bits = (0..8u64).fold(0, |b, k| b | k << (3 * k));
                block[2..].copy_from_slice(&bits.to_le_bytes()[..6]);
                let mut dec = [0u8; 16];
                bcdec_rs::bc4(&block, &mut dec, 4, false);
                assert_eq!(dec[..8], bc4_palette(e0, e1), "{e0} {e1}");
            }
        }
    }

    #[test]
    fn bc4_keeps_flats_ramps_and_extremes() {
        let worst = |block: [u8; 16]| {
            let mut dec = [0u8; 16];
            bcdec_rs::bc4(&bc4_encode_block(&block), &mut dec, 4, false);
            block
                .iter()
                .zip(dec)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap()
        };
        for v in 0..=255 {
            assert_eq!(worst([v; 16]), 0, "flat {v}");
        }
        // Two values are two ends, 0 and 255 included.
        for pair in [[0, 255], [3, 4], [254, 255], [0, 1]] {
            assert_eq!(worst(core::array::from_fn(|i| pair[i % 2])), 0, "{pair:?}");
        }
        // Sixteen values over 30 steps, 8 of them kept: within half a step.
        assert!(worst(core::array::from_fn(|i| 100 + 2 * i as u8)) <= 3);
        // Holes in a narrow range: the other kind of block has 0 and 255 for
        // nothing. One ramp over all of it would be 18 off.
        let holes: [u8; 16] = core::array::from_fn(|i| match i {
            0 | 8 => 0,
            5 | 15 => 255,
            _ => 100 + i as u8,
        });
        assert!(worst(holes) <= 2);
    }

    #[test]
    fn bc4_and_bc5_hold_one_and_two_channels() {
        let rgba = noise(64, 64, false);
        for (format, kept) in [(BcFormat::Bc4, 1), (BcFormat::Bc5, 2)] {
            let blocks = format.encode(64, 64, &rgba);
            assert_eq!(blocks, format.encode(64, 64, &rgba), "the same bytes again");
            let dec = format.decode(64, 64, &blocks).unwrap();
            for (c, db) in super::super::psnr_channels(&rgba, &dec)
                .into_iter()
                .enumerate()
            {
                if c < kept {
                    assert!(db > 38.0, "{format:?} channel {c}: {db:.1} dB");
                }
            }
            let gone = |p: &[u8; 4]| p[kept..3].iter().all(|v| *v == 0) && p[3] == 255;
            assert!(dec.as_chunks::<4>().0.iter().all(gone), "{format:?}");
        }
    }

    #[test]
    fn bc7_keeps_flat_blocks_and_beats_bc1_on_a_gradient() {
        for c in [
            [0, 0, 0, 255],
            [255, 255, 255, 0],
            [200, 30, 90, 128],
            [17, 128, 250, 255],
        ] {
            let out = BcFormat::Bc7.preview(4, 4, &[c; 16].concat());
            for t in out.as_chunks::<4>().0 {
                for k in 0..4 {
                    assert!((t[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} -> {t:?}");
                }
            }
        }
        let rgba = noise(64, 64, false);
        let db = |f: BcFormat| super::super::psnr(&rgba, &f.preview(64, 64, &rgba));
        let (bc1, bc7) = (db(BcFormat::Bc1), db(BcFormat::Bc7));
        assert!(bc7 > bc1, "BC7 {bc7:.2} dB, BC1 {bc1:.2} dB");
    }

    #[test]
    fn a_white_mask_keeps_its_color_in_bc3() {
        let rgba: Vec<u8> = (0..64u32)
            .flat_map(|i| [255, 255, 255, (i * 4) as u8])
            .collect();
        let out = BcFormat::Bc3.preview(8, 8, &rgba);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|t| t[..3] == [255, 255, 255])
        );
        let db = super::super::psnr(&rgba, &out);
        // An alpha ramp of 4 a texel: BC3's 8 levels per block.
        assert!(db > 30.0, "{db:.1}");
    }
}
