//! The Web's textures (issue #47, ADR 0017 §6): KTX2 files holding Basis
//! Universal data, transcoded in the browser to whatever its GPU samples —
//! BC on desktops, ETC2 or ASTC on phones, RGBA8 where none is there.
//!
//! - **`KTX2-ETC1S`**: BasisLZ-supercompressed ETC1S, the smallest download
//!   (often under a bit a texel). Transcodes to BC1/BC3, ETC2 or ASTC.
//! - **`KTX2-UASTC`**: UASTC 4×4 blocks (one byte a texel), close to the
//!   master. Transcodes to BC7, ASTC or ETC2.
//!
//! Binomial's encoder (the `basis-universal` crate, a host tool only) makes
//! a `.basis` file; [`basis_to_ktx2`] moves its data into the KTX2
//! container the way the encoder's own `create_ktx2_file` does: the ETC1S
//! codebooks and Huffman tables become the BasisLZ global data, the slices
//! become level 0 (and, for a sprite with `mipmaps = true`, Bongo-Kart
//! #178, the chain [`trino_core::mip`] makes becomes levels 1..: the
//! encoder takes them as user mipmaps). The browser side is Binomial's transcoder compiled to
//! WebAssembly (`apps/web/vendor/basis`), the same code as
//! [`decode`]'s, so the PSNR the bake measures is what a browser shows.

use std::sync::Once;

use basis_universal::{
    BasisTextureFormat, ColorSpace, Compressor, CompressorParams, TranscodeParameters, Transcoder,
    TranscoderTextureFormat,
};
use trino_core::mip::MipAlpha;

/// The two Basis Universal modes a Web texture can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ktx2Mode {
    Etc1s,
    Uastc,
}

impl Ktx2Mode {
    pub const ALL: [Ktx2Mode; 2] = [Ktx2Mode::Etc1s, Ktx2Mode::Uastc];

    /// The manifest's name: `KTX2-ETC1S`, `KTX2-UASTC`.
    pub fn name(self) -> &'static str {
        match self {
            Ktx2Mode::Etc1s => "KTX2-ETC1S",
            Ktx2Mode::Uastc => "KTX2-UASTC",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }

    /// GPU bytes once transcoded: ETC1S opaque to BC1 / ETC2 RGB (half a
    /// byte a texel), with alpha to BC3 / ETC2 RGBA, UASTC to BC7 / ASTC
    /// (a byte).
    pub fn gpu_bytes(self, width: u32, height: u32, alpha: bool) -> u64 {
        let texels = width.div_ceil(4) as u64 * height.div_ceil(4) as u64 * 16;
        match (self, alpha) {
            (Ktx2Mode::Etc1s, false) => texels / 2,
            _ => texels,
        }
    }

    /// GPU bytes once transcoded across a full mipmap chain (`trino_core::mip::levels`).
    pub fn gpu_chain_bytes(self, width: u32, height: u32, alpha: bool) -> u64 {
        (0..trino_core::mip::levels(width, height))
            .map(|l| {
                let (lw, lh) = trino_core::mip::level_size(width, height, l);
                self.gpu_bytes(lw, lh, alpha)
            })
            .sum()
    }

    /// The bytes of the `.ktx2` with a chain averaged by `mean`, known without
    /// encoding it: UASTC blocks are all of one size. `None` for ETC1S, whose
    /// size is its content's. (A 1024 takes the encoder ten seconds and more.)
    pub fn chain_file_bytes(self, width: u32, height: u32, mean: MipAlpha) -> Option<u64> {
        if self != Ktx2Mode::Uastc {
            return None;
        }
        // (As `to_ktx2` lays it out.)
        let levels = trino_core::mip::levels(width, height);
        let head = 80 + 24 * levels as usize + DFD_UASTC.len() + mean.ktx2_entry().len();
        let blocks = (0..levels).map(|l| {
            let (w, h) = trino_core::mip::level_size(width, height, l);
            w.div_ceil(4) as u64 * h.div_ceil(4) as u64 * 16
        });
        Some(head.next_multiple_of(16) as u64 + blocks.sum::<u64>())
    }
}

/// A texture encoded for the Web.
#[derive(Clone, Debug, PartialEq)]
pub struct Encoded {
    /// The `.ktx2` file.
    pub ktx2: Vec<u8>,
    /// What every browser samples from it (RGBA8, the transcoder's
    /// reference decode).
    pub decoded: Vec<u8>,
    /// Some texel of the master is below full alpha (the file carries an
    /// alpha channel).
    pub alpha: bool,
}

static TRANSCODER: Once = Once::new();

#[cfg(test)]
thread_local! {
    /// How many textures this thread's tests had the encoder take.
    pub(super) static ENCODES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Encode `rgba` (`width`×`height`) in `mode`: the KTX2 file and its
/// decode. Deterministic (one encoder thread, fixed settings), so bakes
/// write the same bytes every time.
pub fn encode(mode: Ktx2Mode, width: u32, height: u32, rgba: &[u8]) -> Result<Encoded, String> {
    encode_levels(mode, width, height, rgba, None)
}

/// [`encode`] with a mipmap chain (Bongo-Kart #178): the levels
/// [`trino_core::mip`] makes from `rgba` (the PC's BC chain is the same
/// pixels), one KTX2 level each. `decoded` stays level 0. A size that
/// can't carry a chain encodes one level. A data map's chain
/// ([`MipAlpha::Linear`], [`MipAlpha::Normal`]) also says that the texels
/// are numbers: the encoder then weighs every channel alike and the file
/// says linear (issue #365).
pub fn encode_mipmapped(
    mode: Ktx2Mode,
    width: u32,
    height: u32,
    rgba: &[u8],
    alpha: MipAlpha,
) -> Result<Encoded, String> {
    cached(mode, width, height, rgba, Some(alpha))
}

fn encode_levels(
    mode: Ktx2Mode,
    width: u32,
    height: u32,
    rgba: &[u8],
    chain: Option<MipAlpha>,
) -> Result<Encoded, String> {
    #[cfg(test)]
    ENCODES.with(|n| n.set(n.get() + 1));
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut params = CompressorParams::new();
    params.set_basis_format(match mode {
        Ktx2Mode::Etc1s => BasisTextureFormat::ETC1S,
        Ktx2Mode::Uastc => BasisTextureFormat::UASTC4x4,
    });
    // The engine's colors are display-referred (sRGB values sampled as
    // they are): perceptual error metrics, and the KTX2 file says sRGB. A
    // data map's numbers take plain ones, and its file says linear.
    let mean = chain.unwrap_or_default();
    params.set_color_space(if mean.is_color() {
        ColorSpace::Srgb
    } else {
        ColorSpace::Linear
    });
    params.set_etc1s_quality_level(basis_universal::ETC1S_QUALITY_MAX);
    params.set_uastc_quality_level(basis_universal::UASTC_QUALITY_DEFAULT);
    params.set_generate_mipmaps(false);
    params.set_print_status_to_stdout(false);
    params.source_image_mut(0).init(rgba, width, height, 4);
    if chain.is_some() && trino_core::mip::chainable(width, height) {
        let mut chain = vec![0u8; trino_core::mip::rgba8_chain_bytes(width, height)];
        chain[..rgba.len()].copy_from_slice(rgba);
        trino_core::mip::fill_rgba8_chain_with(&mut chain, width, height, mean);
        // The encoder's user mipmaps are levels 1.. (level 0 is the source
        // image).
        for l in 1..trino_core::mip::levels(width, height) {
            let (lw, lh) = trino_core::mip::level_size(width, height, l);
            let at = trino_core::mip::rgba8_level_offset(width, height, l);
            params.source_mipmap_image_mut(0, l - 1).init(
                &chain[at..at + (lw * lh * 4) as usize],
                lw,
                lh,
                4,
            );
        }
    }
    let mut compressor = Compressor::new(1);
    // SAFETY: the parameters are the crate's own setters on one RGBA8
    // image of the size given; nothing else is configured.
    unsafe {
        if !compressor.init(&params) {
            return Err(format!(
                "{}: the Basis encoder refused the image",
                mode.name()
            ));
        }
        compressor
            .process()
            .map_err(|e| format!("{}: Basis encoder: {e:?}", mode.name()))?;
    }
    let basis = compressor.basis_file().to_vec();
    let alpha = rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
    let ktx2 = to_ktx2(&basis, mode, alpha, mean)?;
    let decoded = decode_basis(&basis, width, height)?;
    Ok(Encoded {
        ktx2,
        decoded,
        alpha,
    })
}

/// [`encode`], remembered: `auto` measures a texture and the bake then
/// writes the pick, `texture report` and the editor ask again — each a
/// full Basis encode. Keyed by mode, size and a hash of the pixels; a few
/// hundred entries at most (a project's textures).
pub fn encode_cached(
    mode: Ktx2Mode,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Encoded, String> {
    cached(mode, width, height, rgba, None)
}

fn cached(
    mode: Ktx2Mode,
    width: u32,
    height: u32,
    rgba: &[u8],
    chain: Option<MipAlpha>,
) -> Result<Encoded, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Key = (Ktx2Mode, u32, u32, u64, Option<MipAlpha>);
    static CACHE: OnceLock<Mutex<HashMap<Key, Encoded>>> = OnceLock::new();
    // FNV-1a over the pixels (and their length through the size).
    let hash = rgba.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let key = (mode, width, height, hash, chain);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(e) = cache.lock().unwrap().get(&key) {
        return Ok(e.clone());
    }
    let e = encode_levels(mode, width, height, rgba, chain)?;
    let mut map = cache.lock().unwrap();
    if map.len() > 512 {
        map.clear();
    }
    map.insert(key, e.clone());
    Ok(e)
}

/// The `.basis` file decoded to RGBA8 by Binomial's transcoder (the code
/// the browser runs).
fn decode_basis(basis: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    TRANSCODER.call_once(basis_universal::transcoder_init);
    let mut t = Transcoder::new();
    t.prepare_transcoding(basis)
        .map_err(|_| "Basis transcoder: bad file".to_string())?;
    let out = t
        .transcode_image_level(
            basis,
            TranscoderTextureFormat::RGBA32,
            TranscodeParameters {
                image_index: 0,
                level_index: 0,
                ..Default::default()
            },
        )
        .map_err(|e| format!("Basis transcoder: {e:?}"))?;
    if out.len() != (width * height * 4) as usize {
        return Err(format!(
            "Basis transcoder: {} bytes for {width}x{height}",
            out.len()
        ));
    }
    Ok(out)
}

/// Little-endian read of `n` bytes at `at` (`.basis` headers pack 2-, 3-
/// and 4-byte fields).
fn le(b: &[u8], at: usize, n: usize) -> Result<u64, String> {
    let bytes = b
        .get(at..at + n)
        .ok_or_else(|| "truncated .basis file".to_string())?;
    Ok(bytes
        .iter()
        .rev()
        .fold(0u64, |v, &byte| (v << 8) | byte as u64))
}

/// The 12-byte KTX2 identifier.
pub const KTX2_MAGIC: [u8; 12] = [
    0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, b'\r', b'\n', 0x1A, b'\n',
];

/// KTX2 supercompression schemes.
const SS_NONE: u32 = 0;
const SS_BASISLZ: u32 = 1;

/// The data format descriptors Binomial's encoder writes (`basisu_comp.cpp`,
/// `g_ktx2_*_dfd`), before the transfer function and channel fix-ups.
const DFD_ETC1S: [u8; 44] = [
    0x2C, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x2, 0x0, 0x28, 0x0, 0xA3, 0x1, 0x2, 0x0, 0x3, 0x3,
    0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x3F, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0,
    0x0, 0x0, 0x0, 0xFF, 0xFF, 0xFF, 0xFF,
];
const DFD_ETC1S_ALPHA: [u8; 60] = [
    0x3C, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x2, 0x0, 0x38, 0x0, 0xA3, 0x1, 0x2, 0x0, 0x3, 0x3,
    0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x3F, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0,
    0x0, 0x0, 0x0, 0xFF, 0xFF, 0xFF, 0xFF, 0x40, 0x0, 0x3F, 0xF, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0,
    0x0, 0xFF, 0xFF, 0xFF, 0xFF,
];
const DFD_UASTC: [u8; 44] = [
    0x2C, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x2, 0x0, 0x28, 0x0, 0xA6, 0x1, 0x2, 0x0, 0x3, 0x3,
    0x0, 0x0, 0x10, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x7F, 0x4, 0x0, 0x0, 0x0, 0x0,
    0x0, 0x0, 0x0, 0x0, 0xFF, 0xFF, 0xFF, 0xFF,
];
/// KHR_DF_TRANSFER_LINEAR and KHR_DF_TRANSFER_SRGB.
const TRANSFER_LINEAR: u32 = 1;
const TRANSFER_SRGB: u32 = 2;
/// The UASTC channel ids: RGB, RGBA.
const UASTC_RGB: u32 = 0;
const UASTC_RGBA: u32 = 3;

/// Move a one-image `.basis` file (one level, or a mipmap chain) into a
/// KTX2 container (`basis_compressor::create_ktx2_file`, without its
/// optional key/value data).
pub fn basis_to_ktx2(basis: &[u8], mode: Ktx2Mode, alpha: bool) -> Result<Vec<u8>, String> {
    to_ktx2(basis, mode, alpha, MipAlpha::Opacity)
}

/// [`basis_to_ktx2`], the file saying what its texels are: the DFD's
/// transfer function, and how the chain was averaged in the key/value data (a
/// browser that decodes to RGBA8 makes the chain again).
fn to_ktx2(basis: &[u8], mode: Ktx2Mode, alpha: bool, mean: MipAlpha) -> Result<Vec<u8>, String> {
    // basis_file_header (basisu_file_headers.h), packed little-endian.
    if le(basis, 0, 2)? != u64::from(u16::from_le_bytes(*b"sB")) {
        return Err("not a .basis file".into());
    }
    let total_slices = le(basis, 14, 3)? as usize;
    let endpoints = le(basis, 39, 2)? as u16;
    let (ep_at, ep_len) = (le(basis, 41, 4)? as usize, le(basis, 45, 3)? as usize);
    let selectors = le(basis, 48, 2)? as u16;
    let (sel_at, sel_len) = (le(basis, 50, 4)? as usize, le(basis, 54, 3)? as usize);
    let (tab_at, tab_len) = (le(basis, 57, 4)? as usize, le(basis, 61, 4)? as usize);
    let slices_at = le(basis, 65, 4)? as usize;
    let range = |at: usize, len: usize| {
        basis
            .get(at..at + len)
            .ok_or_else(|| "truncated .basis file".to_string())
    };

    // basis_slice_desc: 23 bytes each. One image: per level an RGB slice
    // and, with alpha (ETC1S), an alpha slice. Each level's data is its
    // slices one after the other; the ETC1S image descriptors point into
    // it.
    let mut levels: Vec<Vec<u8>> = Vec::new();
    // ktx2_etc1s_image_desc per level: flags, rgb offset/length, alpha
    // offset/length.
    let mut images: Vec<[u32; 5]> = Vec::new();
    let (mut width, mut height) = (0, 0);
    for s in 0..total_slices {
        let d = slices_at + s * 23;
        if le(basis, d, 3)? != 0 {
            return Err("only one image converts".into());
        }
        let l = le(basis, d + 3, 1)? as usize;
        if l > 15 {
            return Err(format!("level {l}: too many levels"));
        }
        if l >= levels.len() {
            levels.resize(l + 1, Vec::new());
            images.resize(l + 1, [0; 5]);
        }
        let flags = le(basis, d + 4, 1)?;
        if l == 0 {
            width = le(basis, d + 5, 2)? as u32;
            height = le(basis, d + 7, 2)? as u32;
        }
        let (at, len) = (
            le(basis, d + 13, 4)? as usize,
            le(basis, d + 17, 4)? as usize,
        );
        let offset = levels[l].len() as u32;
        levels[l].extend_from_slice(range(at, len)?);
        if flags & 1 != 0 {
            images[l][3] = offset;
            images[l][4] = len as u32;
        } else {
            images[l][1] = offset;
            images[l][2] = len as u32;
        }
    }
    if levels.is_empty() || levels.iter().any(|l| l.is_empty()) {
        return Err("a .basis file with a level missing".into());
    }

    let mut sgd = Vec::new();
    if mode == Ktx2Mode::Etc1s {
        sgd.extend_from_slice(&endpoints.to_le_bytes());
        sgd.extend_from_slice(&selectors.to_le_bytes());
        for v in [ep_len, sel_len, tab_len, 0] {
            sgd.extend_from_slice(&(v as u32).to_le_bytes());
        }
        for image in &images {
            for v in image {
                sgd.extend_from_slice(&v.to_le_bytes());
            }
        }
        sgd.extend_from_slice(range(ep_at, ep_len)?);
        sgd.extend_from_slice(range(sel_at, sel_len)?);
        sgd.extend_from_slice(range(tab_at, tab_len)?);
    }

    let mut dfd = match (mode, alpha) {
        (Ktx2Mode::Etc1s, false) => DFD_ETC1S.to_vec(),
        (Ktx2Mode::Etc1s, true) => DFD_ETC1S_ALPHA.to_vec(),
        (Ktx2Mode::Uastc, _) => DFD_UASTC.to_vec(),
    };
    let word = |dfd: &[u8], i: usize| u32::from_le_bytes(dfd[i * 4..i * 4 + 4].try_into().unwrap());
    let set = |dfd: &mut Vec<u8>, i: usize, v: u32| {
        dfd[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes())
    };
    // Transfer function (byte 2 of word 3).
    let transfer = if mean.is_color() {
        TRANSFER_SRGB
    } else {
        TRANSFER_LINEAR
    };
    let w3 = (word(&dfd, 3) & !(0xFF << 16)) | (transfer << 16);
    set(&mut dfd, 3, w3);
    if mode == Ktx2Mode::Etc1s {
        // Supercompressed: bytesPlane0 = 0.
        let w5 = word(&dfd, 5) & !0xFF;
        set(&mut dfd, 5, w5);
    } else {
        let channel = if alpha { UASTC_RGBA } else { UASTC_RGB };
        let w7 = (word(&dfd, 7) & !(0xF << 24)) | (channel << 24);
        set(&mut dfd, 7, w7);
    }

    // Header (80 bytes), a level index entry per level (24), the DFD, the
    // global data (8-aligned), the levels smallest first (16-aligned when
    // not supercompressed: UASTC levels are whole 16-byte blocks, so one
    // pad before the first keeps every one aligned).
    let index_len = 24 * levels.len();
    let mut out = vec![0u8; 80 + index_len];
    let dfd_at = out.len();
    out.extend_from_slice(&dfd);
    // The DFD is whole words, so the key/value data is 4-aligned.
    let kvd = mean.ktx2_entry();
    let kvd_at = if kvd.is_empty() { 0 } else { out.len() };
    out.extend_from_slice(kvd);
    let sgd_at = if sgd.is_empty() {
        0
    } else {
        out.resize(out.len().next_multiple_of(8), 0);
        let at = out.len();
        out.extend_from_slice(&sgd);
        at
    };
    if mode == Ktx2Mode::Uastc {
        out.resize(out.len().next_multiple_of(16), 0);
    }
    let mut level_at = vec![0usize; levels.len()];
    for l in (0..levels.len()).rev() {
        level_at[l] = out.len();
        out.extend_from_slice(&levels[l]);
    }

    let scheme = match mode {
        Ktx2Mode::Etc1s => SS_BASISLZ,
        Ktx2Mode::Uastc => SS_NONE,
    };
    let mut header = KTX2_MAGIC.to_vec();
    // vkFormat (undefined), typeSize, width, height, depth, layers, faces,
    // levels, supercompression, DFD offset/length, KVD offset/length.
    for v in [
        0u32,
        1,
        width,
        height,
        0,
        0,
        1,
        levels.len() as u32,
        scheme,
        dfd_at as u32,
        dfd.len() as u32,
        kvd_at as u32,
        kvd.len() as u32,
    ] {
        header.extend_from_slice(&v.to_le_bytes());
    }
    header.extend_from_slice(&(sgd_at as u64).to_le_bytes());
    header.extend_from_slice(&(sgd.len() as u64).to_le_bytes());
    debug_assert_eq!(header.len(), 80);
    out[..80].copy_from_slice(&header);
    // Each level: offset, length, uncompressed length (0 for BasisLZ).
    for (l, data) in levels.iter().enumerate() {
        let e = 80 + 24 * l;
        out[e..e + 8].copy_from_slice(&(level_at[l] as u64).to_le_bytes());
        out[e + 8..e + 16].copy_from_slice(&(data.len() as u64).to_le_bytes());
        let uncompressed = if scheme == SS_NONE { data.len() } else { 0 };
        out[e + 16..e + 24].copy_from_slice(&(uncompressed as u64).to_le_bytes());
    }
    Ok(out)
}

/// What a KTX2 file's header says (the parts a loader checks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ktx2Info {
    pub width: u32,
    pub height: u32,
    pub mode: Ktx2Mode,
    /// The DFD carries an alpha channel.
    pub alpha: bool,
    /// The DFD declares `KHR_DF_TRANSFER_LINEAR` (data map, issue #365).
    pub linear: bool,
    /// Mip levels: 1, or a sprite's chain (`mipmaps = true`, Bongo-Kart
    /// #178: [`trino_core::mip::levels`] of them).
    pub levels: u32,
}

/// Read a KTX2 file's header and DFD: a 2D Basis Universal texture of one
/// level or a whole mipmap chain, or an error naming what isn't.
pub fn parse(file: &[u8]) -> Result<Ktx2Info, String> {
    if file.len() < 104 || file[..12] != KTX2_MAGIC {
        return Err("not a KTX2 file".into());
    }
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let (width, height) = (u32_at(20), u32_at(24));
    let levels = u32_at(40);
    if u32_at(12) != 0 || u32_at(28) != 0 || u32_at(36) != 1 || levels == 0 {
        return Err("only 2D Basis Universal KTX2 textures load".into());
    }
    if levels != 1 && levels != trino_core::mip::levels(width, height) {
        return Err(format!(
            "{levels} levels are not the {width}x{height} mipmap chain"
        ));
    }
    if file.len() < 80 + 24 * levels as usize {
        return Err("truncated KTX2 level index".into());
    }
    let (dfd_at, dfd_len) = (u32_at(48) as usize, u32_at(52) as usize);
    let dfd = file
        .get(dfd_at..dfd_at + dfd_len)
        .filter(|d| d.len() >= 44)
        .ok_or("truncated KTX2 DFD")?;
    let model = dfd[12];
    let (mode, alpha) = match (u32_at(44), model) {
        // KHR_DF_MODEL_ETC1S = 163: a second sample is the alpha slice.
        (SS_BASISLZ, 0xA3) => (Ktx2Mode::Etc1s, dfd.len() >= 60),
        // KHR_DF_MODEL_UASTC = 166: the channel id says RGBA.
        (SS_NONE, 0xA6) => (Ktx2Mode::Uastc, (dfd[31] & 0xF) as u32 == UASTC_RGBA),
        (s, m) => return Err(format!("not Basis Universal (scheme {s}, model {m})")),
    };
    let linear = dfd[14] as u32 == TRANSFER_LINEAR;
    for l in 0..levels as usize {
        let e = 80 + 24 * l;
        let level_at = u64::from_le_bytes(file[e..e + 8].try_into().unwrap());
        let level_len = u64::from_le_bytes(file[e + 8..e + 16].try_into().unwrap());
        if level_at
            .checked_add(level_len)
            .is_none_or(|end| end > file.len() as u64)
        {
            return Err("truncated KTX2 level".into());
        }
    }
    Ok(Ktx2Info {
        width,
        height,
        mode,
        alpha,
        linear,
        levels,
    })
}

/// A KTX2 file of [`encode`]'s back to its `.basis` form, for the native
/// transcoder (tests and tools: the container round trip). One image, its
/// level 0 (a chain's other levels stay behind).
pub fn ktx2_to_basis(file: &[u8]) -> Result<Vec<u8>, String> {
    let info = parse(file)?;
    // Every offset and length comes from the file: a span outside it is an
    // error, not a panic (the `pc_renderer` fuzz target, issue #121).
    fn span(b: &[u8], at: usize, len: usize) -> Result<&[u8], String> {
        at.checked_add(len)
            .and_then(|end| b.get(at..end))
            .ok_or_else(|| "truncated KTX2 data".to_string())
    }
    let u64_at = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap()) as usize;
    let level = span(file, u64_at(80), u64_at(88))?;
    let sgd = span(file, u64_at(64), u64_at(72))?;
    let mut slices: Vec<(u8, &[u8])> = Vec::new();
    let mut codebooks: [&[u8]; 3] = [&[], &[], &[]];
    let (mut endpoints, mut selectors) = (0u16, 0u16);
    match info.mode {
        Ktx2Mode::Uastc => slices.push((0, level)),
        Ktx2Mode::Etc1s => {
            // The header, then an image descriptor per level (level 0's
            // first), then the codebooks.
            let desc = 20;
            let books = desc + 20 * info.levels as usize;
            if sgd.len() < books {
                return Err("truncated KTX2 supercompression data".into());
            }
            let r = |at: usize| u32::from_le_bytes(sgd[at..at + 4].try_into().unwrap()) as usize;
            endpoints = u16::from_le_bytes([sgd[0], sgd[1]]);
            selectors = u16::from_le_bytes([sgd[2], sgd[3]]);
            let (ep, sel, tab) = (r(4), r(8), r(12));
            let (rgb_at, rgb_len, a_at, a_len) =
                (r(desc + 4), r(desc + 8), r(desc + 12), r(desc + 16));
            codebooks = [
                span(sgd, books, ep)?,
                span(sgd, books + ep, sel)?,
                span(sgd, books + ep + sel, tab)?,
            ];
            slices.push((0, span(level, rgb_at, rgb_len)?));
            if a_len > 0 {
                slices.push((1, span(level, a_at, a_len)?));
            }
        }
    }
    // A .basis file: header (77 bytes), slice descs, codebooks, slices.
    let header_len = 77;
    let descs_at = header_len;
    let mut data_at = descs_at + 23 * slices.len();
    let mut book_at = [0usize; 3];
    for (i, b) in codebooks.iter().enumerate() {
        book_at[i] = data_at;
        data_at += b.len();
    }
    let mut out = vec![0u8; data_at];
    let put = |out: &mut Vec<u8>, at: usize, v: u64, n: usize| {
        for i in 0..n {
            out[at + i] = (v >> (8 * i)) as u8;
        }
    };
    put(&mut out, 0, u16::from_le_bytes(*b"sB") as u64, 2);
    put(&mut out, 2, 0x13, 2);
    put(&mut out, 4, header_len as u64, 2);
    put(&mut out, 14, slices.len() as u64, 3);
    put(&mut out, 17, 1, 3);
    put(
        &mut out,
        20,
        match info.mode {
            Ktx2Mode::Etc1s => 0,
            Ktx2Mode::Uastc => 1,
        },
        1,
    );
    // Header flags (basisu_file_headers.h): ETC1S = 1, HasAlphaSlices = 4,
    // SRGB = 16.
    let etc1s = if info.mode == Ktx2Mode::Etc1s { 1 } else { 0 };
    let srgb = if info.linear { 0 } else { 16 };
    let flags = etc1s | if info.alpha { 4 } else { 0 } | srgb;
    put(&mut out, 21, flags, 2);
    put(&mut out, 39, endpoints as u64, 2);
    put(&mut out, 41, book_at[0] as u64, 4);
    put(&mut out, 45, codebooks[0].len() as u64, 3);
    put(&mut out, 48, selectors as u64, 2);
    put(&mut out, 50, book_at[1] as u64, 4);
    put(&mut out, 54, codebooks[1].len() as u64, 3);
    put(&mut out, 57, book_at[2] as u64, 4);
    put(&mut out, 61, codebooks[2].len() as u64, 4);
    put(&mut out, 65, descs_at as u64, 4);
    for (i, b) in codebooks.iter().enumerate() {
        out[book_at[i]..book_at[i] + b.len()].copy_from_slice(b);
    }
    for (i, (slice_flags, bytes)) in slices.iter().enumerate() {
        let d = descs_at + 23 * i;
        let at = out.len();
        out.extend_from_slice(bytes);
        let alpha_flag = if *slice_flags == 1 { 1 } else { 0 };
        let iframe = 2;
        put(&mut out, d + 4, alpha_flag | iframe, 1);
        put(&mut out, d + 5, info.width as u64, 2);
        put(&mut out, d + 7, info.height as u64, 2);
        put(&mut out, d + 9, info.width.div_ceil(4) as u64, 2);
        put(&mut out, d + 11, info.height.div_ceil(4) as u64, 2);
        put(&mut out, d + 13, at as u64, 4);
        put(&mut out, d + 17, bytes.len() as u64, 4);
    }
    let data_size = out.len() - header_len;
    put(&mut out, 8, data_size as u64, 4);
    Ok(out)
}

/// A KTX2 file of [`encode`]'s decoded to RGBA8 natively (through
/// [`ktx2_to_basis`] and Binomial's transcoder).
pub fn decode(file: &[u8]) -> Result<Vec<u8>, String> {
    let info = parse(file)?;
    decode_basis(&ktx2_to_basis(file)?, info.width, info.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gradient with a checker of alpha (or opaque).
    fn image(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let a = if alpha && (x / 8 + y / 8) % 2 == 1 {
                    96
                } else {
                    255
                };
                [
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    ((x ^ y) * 4) as u8,
                    a,
                ]
            })
            .collect()
    }

    #[test]
    fn spans_past_the_file_are_errors_not_panics() {
        // Issue #121 (`pc_renderer`): an ETC1S codebook length past the
        // supercompression data, and a level past the file.
        let e = encode(Ktx2Mode::Etc1s, 8, 8, &image(8, 8, false)).unwrap();
        let sgd_at = u64::from_le_bytes(e.ktx2[64..72].try_into().unwrap()) as usize;
        let mut books = e.ktx2.clone();
        books[sgd_at + 4..sgd_at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&books).is_err());
        let mut level = e.ktx2.clone();
        level[88..96].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(ktx2_to_basis(&level).is_err());
        assert!(decode(&e.ktx2).is_ok());
    }

    #[test]
    fn both_modes_round_trip_through_the_container() {
        for mode in Ktx2Mode::ALL {
            for alpha in [false, true] {
                let rgba = image(64, 32, alpha);
                let e = encode(mode, 64, 32, &rgba).unwrap();
                let info = parse(&e.ktx2).unwrap();
                assert_eq!(
                    info,
                    Ktx2Info {
                        width: 64,
                        height: 32,
                        mode,
                        alpha,
                        linear: false,
                        levels: 1,
                    },
                    "{mode:?} alpha={alpha}"
                );
                // The container holds exactly the encoder's data: decoding
                // it gives the encoder's own decode.
                assert_eq!(decode(&e.ktx2).unwrap(), e.decoded, "{mode:?} {alpha}");
                let db = super::super::psnr(&rgba, &e.decoded);
                let floor = match mode {
                    Ktx2Mode::Etc1s => 30.0,
                    Ktx2Mode::Uastc => 38.0,
                };
                assert!(db > floor, "{mode:?} alpha={alpha}: {db:.1} dB");
            }
        }
    }

    #[test]
    fn a_mipmapped_texture_carries_its_chain_level_by_level() {
        // Bongo-Kart #178: the KTX2 holds every level of the chain, the
        // smallest first in the file, level 0 decoding as before.
        for mode in Ktx2Mode::ALL {
            for alpha in [false, true] {
                let rgba = image(64, 32, alpha);
                let m = encode_mipmapped(mode, 64, 32, &rgba, MipAlpha::Opacity).unwrap();
                let info = parse(&m.ktx2).unwrap();
                assert_eq!(info.levels, trino_core::mip::levels(64, 32), "{mode:?}");
                assert_eq!(info.levels, 4, "64x32 .. 8x4");
                let plain = encode(mode, 64, 32, &rgba).unwrap();
                assert_eq!(m.decoded, plain.decoded, "{mode:?} {alpha}: level 0");
                assert_eq!(decode(&m.ktx2).unwrap(), m.decoded, "{mode:?} {alpha}");
                let entry = |l: usize| {
                    let e = 80 + 24 * l;
                    let at = u64::from_le_bytes(m.ktx2[e..e + 8].try_into().unwrap());
                    let len = u64::from_le_bytes(m.ktx2[e + 8..e + 16].try_into().unwrap());
                    (at, len)
                };
                for l in 1..info.levels as usize {
                    let (at, len) = entry(l);
                    assert!(len > 0, "{mode:?} level {l}");
                    assert!(at < entry(l - 1).0, "{mode:?}: level {l} before {}", l - 1);
                }
                assert!(
                    m.ktx2.len() > plain.ktx2.len(),
                    "{mode:?}: the chain costs bytes"
                );
            }
        }
    }

    /// One after the other, so that the second finds the first remembered
    /// (a bake encodes its textures at once, and none finds another).
    #[test]
    fn a_remembered_texture_is_the_one_asked_for() {
        let rgba = image(32, 32, true);
        for mode in Ktx2Mode::ALL {
            for alpha in MipAlpha::ALL.into_iter().chain(MipAlpha::ALL) {
                let file = encode_mipmapped(mode, 32, 32, &rgba, alpha).unwrap();
                let anew = encode_levels(mode, 32, 32, &rgba, Some(alpha)).unwrap();
                assert!(file == anew, "{mode:?} {alpha:?}: another chain's file");
                assert_eq!(trino_core::mip::ktx2_mip_alpha(&file.ktx2), alpha);
            }
            let plain = encode_cached(mode, 32, 32, &rgba).unwrap();
            assert_eq!(parse(&plain.ktx2).unwrap().levels, 1, "{mode:?}");
        }
    }

    #[test]
    fn a_chains_file_has_the_bytes_told_before_it_is_made() {
        for (w, h) in [(32, 32), (64, 16), (20, 12)] {
            for mean in MipAlpha::ALL {
                let e = encode_mipmapped(Ktx2Mode::Uastc, w, h, &image(w, h, true), mean).unwrap();
                let told = Ktx2Mode::Uastc.chain_file_bytes(w, h, mean);
                assert_eq!(told, Some(e.ktx2.len() as u64), "{w}x{h} {mean:?}");
            }
        }
    }

    /// A data map's file says that its bytes are numbers, whatever its chain
    /// (one level where the sides can't carry one), and decodes again.
    #[test]
    fn a_data_map_is_linear_and_a_color_is_srgb() {
        for (w, h) in [(32, 32), (20, 12)] {
            let rgba = image(w, h, false);
            for mode in Ktx2Mode::ALL {
                for mean in MipAlpha::ALL {
                    let e = encode_mipmapped(mode, w, h, &rgba, mean).unwrap();
                    let info = parse(&e.ktx2).unwrap();
                    assert_eq!(info.linear, !mean.is_color(), "{mode:?} {mean:?}");
                    assert_eq!(info.levels, trino_core::mip::levels(w, h));
                    assert_eq!(decode(&e.ktx2).unwrap(), e.decoded);
                }
            }
        }
    }

    #[test]
    fn encoding_is_deterministic_and_etc1s_is_the_smaller_download() {
        let rgba = image(64, 64, false);
        let a = encode(Ktx2Mode::Etc1s, 64, 64, &rgba).unwrap();
        let b = encode(Ktx2Mode::Etc1s, 64, 64, &rgba).unwrap();
        assert_eq!(a.ktx2, b.ktx2);
        let u = encode(Ktx2Mode::Uastc, 64, 64, &rgba).unwrap();
        assert!(
            a.ktx2.len() < u.ktx2.len(),
            "{} vs {}",
            a.ktx2.len(),
            u.ktx2.len()
        );
        assert_eq!(Ktx2Mode::Etc1s.gpu_bytes(64, 64, false), 64 * 64 / 2);
        assert_eq!(Ktx2Mode::Uastc.gpu_bytes(64, 64, false), 64 * 64);
    }

    #[test]
    fn parse_rejects_other_files() {
        assert!(parse(b"\x89PNG....").is_err());
        let mut f = encode(Ktx2Mode::Uastc, 8, 8, &image(8, 8, false))
            .unwrap()
            .ktx2;
        f[40] = 3; // three levels: not an 8x8 chain (8, 4)
        assert!(parse(&f).is_err());
        let truncated = &encode(Ktx2Mode::Etc1s, 8, 8, &image(8, 8, false))
            .unwrap()
            .ktx2[..110];
        assert!(parse(truncated).is_err());
    }
}
