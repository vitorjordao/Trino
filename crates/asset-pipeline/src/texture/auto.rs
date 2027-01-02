//! `formats = { 3ds = "auto" }` and the PSNR guard: every format a platform
//! has is measured against the master, and `auto` takes the smallest one
//! that keeps the threshold. No content heuristics decide: an ETC1 of an
//! image with alpha, or an A8 of a colored one, simply measures low.
//!
//! - **Threshold:** `min_psnr` when the texture sets it, else its
//!   `quality` (`low` 30 dB, `normal` 35, `high` 40).
//! - **Ties:** among formats of the same size, the higher PSNR; on the N64
//!   a format that fits TMEM comes first.
//! - **Explicit formats** are the author's choice: only a texture that sets
//!   `min_psnr` (or a normal map's `max_angle`) checks them, and a miss fails
//!   the bake with the formats that would pass.
//! - **Data maps** (`kind`, [`TexKind`]) have formats of their own per
//!   platform, and measures of their own: a normal map keeps an angle (mean
//!   and the worst in a hundred), the others the PSNR of their worst
//!   channel, unweighted.
//! - **Not measured** (no PSNR): an N64 palette the master doesn't fit
//!   losslessly (mksprite's quantizer), a BCn texture whose sides are not
//!   multiples of 4. `auto` never picks those.

use trino_core::mip::MipAlpha;

use super::{
    AngleError, BcFormat, Ktx2Mode, N3dsFormat, N64Format, TexKind, angle_error, ktx2, n64, psnr,
    psnr_channels,
};
use crate::Platform;

/// A texture's quality preset (`quality = "high"` in the manifest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    Low,
    #[default]
    Normal,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Normal, Quality::High];

    pub fn name(self) -> &'static str {
        match self {
            Quality::Low => "low",
            Quality::Normal => "normal",
            Quality::High => "high",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|q| q.name() == name)
    }

    /// The PSNR `auto` keeps at this preset.
    pub fn min_psnr(self) -> f64 {
        match self {
            Quality::Low => 30.0,
            Quality::Normal => 35.0,
            Quality::High => 40.0,
        }
    }

    /// The same for a texture that holds `kind`. A data map is judged by its
    /// worst channel alone, where a color's error is the mean over four: the
    /// same loss in one channel reads up to 6 dB less.
    pub fn min_psnr_of(self, kind: TexKind) -> f64 {
        match kind {
            TexKind::Color => self.min_psnr(),
            _ => self.min_psnr() - 5.0,
        }
    }

    /// The angle `auto` keeps `kind`'s normals within at this preset: twice
    /// as far where the platform has no block for two channels alone (a
    /// browser's KTX2, a packed layer), since the next format up is four
    /// times the memory.
    pub fn max_angle(self, kind: TexKind, platform: Platform) -> AngleError {
        let mean = match self {
            Quality::Low => 2.0,
            Quality::Normal => 1.0,
            Quality::High => 0.5,
        };
        let pair = kind == TexKind::Normal && platform == Platform::Pc;
        max_angle(if pair { mean } else { mean * 2.0 })
    }
}

/// The limits a mean angle stands for: one texel in a hundred may be four
/// times as far.
fn max_angle(mean: f64) -> AngleError {
    AngleError {
        mean,
        p99: mean * 4.0,
    }
}

/// What a sprite or font declares about one platform's texture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextureSettings {
    /// The declared format (`"auto"` included); `None` takes `default`.
    pub format: Option<String>,
    pub quality: Quality,
    pub min_psnr: Option<f64>,
    /// What the texels are, and the mean angle in degrees a normal map may
    /// lose (else its quality's).
    pub kind: TexKind,
    pub max_angle: Option<f64>,
    /// Its mipmap chain on this platform: counted in the bytes.
    pub chain: Option<MipAlpha>,
    /// The asset kind's own default (fonts: CI4 on the N64), before the
    /// platform's.
    pub default: Option<&'static str>,
}

/// Where the pixels come from: a font atlas is staged differently for the
/// N64's intensity formats (`n64::stage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Sprite,
    FontAtlas,
}

/// What the master holds, for the report's reason line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Content {
    pub opaque: bool,
    /// Every alpha is 0 or 255.
    pub binary_alpha: bool,
    /// Every visible texel is gray.
    pub gray: bool,
    /// Every visible texel is white.
    pub white: bool,
}

impl Content {
    pub fn of(rgba: &[u8]) -> Self {
        let px = rgba.as_chunks::<4>().0;
        let visible = || px.iter().filter(|p| p[3] > 0);
        Content {
            opaque: px.iter().all(|p| p[3] == 255),
            binary_alpha: px.iter().all(|p| p[3] == 0 || p[3] == 255),
            gray: visible().all(|p| p[0] == p[1] && p[1] == p[2]),
            white: visible().all(|p| p[..3] == [255, 255, 255]),
        }
    }

    pub fn describe(self) -> &'static str {
        match (
            self.white && !self.opaque,
            self.gray,
            self.opaque,
            self.binary_alpha,
        ) {
            (true, _, _, _) => "white mask",
            (_, true, true, _) => "gray, opaque",
            (_, true, false, _) => "gray with alpha",
            (_, false, true, _) => "opaque color",
            (_, false, false, true) => "color with 1-bit alpha",
            _ => "color with alpha",
        }
    }
}

/// One format measured against the master.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub format: String,
    /// Bytes as the platform stores it (3DS: padded to a power of two;
    /// N64: texels plus palette).
    pub bytes: u64,
    /// PSNR in dB (`INFINITY` when lossless), `None` when not measured. A
    /// data map's is its worst channel's ([`psnr_channels`]).
    pub psnr: Option<f64>,
    /// How far a normal map's directions are from the master's.
    pub angle: Option<AngleError>,
    /// Fits the platform's texture memory as one load (N64 TMEM).
    pub fits: bool,
    /// Why it isn't measured, or why it doesn't fit.
    pub note: Option<String>,
}

/// The format a texture bakes to on one platform, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub format: String,
    /// Picked by `auto` (else declared or the platform default).
    pub auto: bool,
    /// Level 0's bytes, what the candidates were weighed by.
    pub bytes: u64,
    /// Its mipmap levels, and the bytes of them all.
    pub levels: u32,
    pub chain_bytes: u64,
    pub psnr: Option<f64>,
    /// The PSNR the choice had to keep, if any.
    pub threshold: Option<f64>,
    pub kind: TexKind,
    pub angle: Option<AngleError>,
    /// The angles the choice had to stay within, if any.
    pub max_angle: Option<AngleError>,
    pub content: Content,
    /// One line: what `auto` weighed, or "declared".
    pub reason: String,
    /// Every format measured (all of the platform's for `auto`, else the
    /// declared one).
    pub candidates: Vec<Candidate>,
}

/// The hardware formats of `platform` for a texture of `kind`, smallest
/// first. A data map has none on a console. On the PC a normal map's two
/// channels are BC5's and a height's one (or a red-only mask's) is BC4's; on the Web the
/// two-color blocks of ETC1S would break them, so only UASTC is offered.
pub fn formats(platform: Platform, kind: TexKind) -> Vec<&'static str> {
    match (platform, kind) {
        (_, TexKind::Color) => color_formats(platform),
        (Platform::N64 | Platform::N3ds, _) => Vec::new(),
        (Platform::Web, _) => vec!["KTX2-UASTC", "RGBA8"],
        (Platform::Pc, TexKind::Normal) => vec!["BC5", "BC7", "RGBA8"],
        (Platform::Pc, TexKind::Orm) => vec!["BC1", "BC7", "RGBA8"],
        (Platform::Pc, TexKind::Height | TexKind::Mask) => vec!["BC4", "BC7", "RGBA8"],
        (Platform::Pc, TexKind::Nrh) => vec!["BC7", "RGBA8"],
    }
}

fn color_formats(platform: Platform) -> Vec<&'static str> {
    match platform {
        Platform::Pc => vec!["BC1", "BC3", "BC7", "RGBA8"],
        Platform::N64 => N64Format::ALL.iter().map(|f| f.name()).collect(),
        Platform::N3ds => {
            let mut v = N3dsFormat::ALL.to_vec();
            v.sort_by_key(|f| f.bits_per_texel());
            v.into_iter().map(|f| f.name()).collect()
        }
        // Smallest download first.
        Platform::Web => vec!["KTX2-ETC1S", "KTX2-UASTC", "RGBA8"],
    }
}

/// Write what `got` keeps of `master` into `c`, by the texture's kind.
fn score(c: &mut Candidate, kind: TexKind, master: &[u8], got: &[u8]) {
    if kind == TexKind::Color {
        c.psnr = Some(psnr(master, got));
        return;
    }
    let mut used = kind.channels(master);
    if kind.has_normal() {
        c.angle = Some(angle_error(master, got));
    }
    if kind == TexKind::Normal {
        used = [true, true, false, false];
    }
    let worst = psnr_channels(master, got)
        .into_iter()
        .zip(used)
        .filter_map(|(db, used)| used.then_some(db))
        .fold(f64::INFINITY, f64::min);
    c.psnr = Some(worst);
}

/// Measure `format` on `platform` (a hardware format, not `auto`).
pub fn measure(
    platform: Platform,
    (source, kind): (Source, TexKind),
    format: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Candidate, String> {
    let unknown = || format!("`{format}` is not a {} texture format", platform.key());
    let mut c = Candidate {
        format: format.to_string(),
        bytes: 0,
        psnr: None,
        angle: None,
        fits: true,
        note: None,
    };
    match platform {
        Platform::Pc if format == "RGBA8" => {
            c.bytes = width as u64 * height as u64 * 4;
            score(&mut c, kind, rgba, rgba);
        }
        Platform::Pc => {
            let f = BcFormat::parse(format).ok_or_else(unknown)?;
            if BcFormat::fits(width, height) {
                c.bytes = f.texture_bytes(width, height);
                // The same encoder as the file's (`bc::encode_chain`): a data
                // map's goes through more of BC7 than a color's.
                let back = match kind.mip() {
                    Some(MipAlpha::Linear | MipAlpha::Normal) => {
                        f.preview_numbers(width, height, rgba)
                    }
                    _ => f.preview(width, height, rgba),
                };
                score(&mut c, kind, rgba, &back);
            } else {
                c.bytes = width as u64 * height as u64 * f.bits_per_texel() as u64 / 8;
                c.note = Some(format!(
                    "{width}x{height} is not whole 4x4 blocks: BCn needs sides that are multiples of 4"
                ));
            }
        }
        Platform::N3ds => {
            let f = N3dsFormat::parse(format).ok_or_else(unknown)?;
            c.bytes = f.texture_bytes(width, height);
            c.psnr = Some(psnr(rgba, &f.preview(width, height, rgba)));
        }
        // The Web's bytes are the download (the `.ktx2` file, or the raw
        // texels); its VRAM is `Ktx2Mode::gpu_bytes` (`texture::report`).
        Platform::Web if format == "RGBA8" => {
            c.bytes = width as u64 * height as u64 * 4;
            score(&mut c, kind, rgba, rgba);
        }
        Platform::Web => {
            let mode = Ktx2Mode::parse(format).ok_or_else(unknown)?;
            if BcFormat::fits(width, height) {
                // (A data map's file says that it is linear, so it is encoded
                // as it ships, chain and all.)
                let e = match kind.mip() {
                    Some(mean) => ktx2::encode_mipmapped(mode, width, height, rgba, mean)?,
                    None => ktx2::encode_cached(mode, width, height, rgba)?,
                };
                c.bytes = e.ktx2.len() as u64;
                score(&mut c, kind, rgba, &e.decoded);
            } else {
                c.bytes = mode.gpu_bytes(width, height, true);
                c.note = Some(format!(
                    "{width}x{height} is not whole 4x4 blocks: the GPU formats KTX2 transcodes to need sides that are multiples of 4"
                ));
            }
        }
        Platform::N64 => {
            let f = N64Format::parse(format).ok_or_else(unknown)?;
            c.bytes = f.bytes(width, height);
            match f.preview(width, height, &n64::stage(source, f, rgba)) {
                Ok(p) => c.psnr = Some(psnr(rgba, &p)),
                Err(e) => c.note = Some(e),
            }
            if !f.fits_tmem(width, height) {
                let (used, room) = f.tmem(width, height);
                c.fits = false;
                let overflow = format!("{used} TMEM bytes > {room}: 3D draws can't load it whole");
                c.note = Some(match c.note.take() {
                    Some(n) => format!("{n}; {overflow}"),
                    None => overflow,
                });
            }
        }
    }
    Ok(c)
}

/// A master's texels, as [`measured`] remembers them.
fn texels_hash(rgba: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    h.write(rgba);
    h.finish()
}

#[cfg(test)]
thread_local! {
    /// How many formats this thread's tests had measured, not remembered.
    static MEASURES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// [`measure`], once per picture and format in a process. The bake measures a
/// texture to pick its format; the editor's totals, its memory plans and its
/// texture page ask for the same numbers again each time an asset changes,
/// several at once (one asked while another measures waits for it).
fn measured(
    platform: Platform,
    (source, kind): (Source, TexKind),
    format: &str,
    (width, height, rgba): (u32, u32, &[u8]),
    texels: u64,
) -> Result<Candidate, String> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    type Key = (&'static str, Source, TexKind, String, u32, u32, u64);
    type Kept = Arc<OnceLock<Result<Candidate, String>>>;
    static KEPT: OnceLock<Mutex<HashMap<Key, Kept>>> = OnceLock::new();
    let key = (
        platform.key(),
        source,
        kind,
        format.to_string(),
        width,
        height,
        texels,
    );
    let kept = {
        let mut map = KEPT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // (Numbers, not pictures: a few hundred bytes each. A thousand
        // textures on four platforms, before it starts again.)
        if map.len() >= 32 * 1024 {
            map.clear();
        }
        map.entry(key).or_default().clone()
    };
    kept.get_or_init(|| {
        #[cfg(test)]
        MEASURES.with(|n| n.set(n.get() + 1));
        measure(platform, (source, kind), format, width, height, rgba)
    })
    .clone()
}

/// Every format of `platform` measured on the master, smallest first.
pub fn candidates(
    platform: Platform,
    of: (Source, TexKind),
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Vec<Candidate> {
    all_measured(platform, of, (width, height, rgba), texels_hash(rgba))
}

fn all_measured(
    platform: Platform,
    of: (Source, TexKind),
    picture: (u32, u32, &[u8]),
    texels: u64,
) -> Vec<Candidate> {
    formats(platform, of.1)
        .into_iter()
        .map(|f| measured(platform, of, f, picture, texels).expect("own format"))
        .collect()
}

/// What a format has to keep.
#[derive(Clone, Copy, Debug)]
struct Limits {
    psnr: Option<f64>,
    angle: Option<AngleError>,
}

impl Limits {
    /// Does `c` keep them? One that isn't measured doesn't.
    fn kept_by(&self, c: &Candidate) -> bool {
        self.psnr.is_none_or(|min| c.psnr.is_some_and(|p| p >= min))
            && self.angle.is_none_or(|max| {
                c.angle
                    .is_some_and(|a| a.mean <= max.mean && a.p99 <= max.p99)
            })
            && (c.psnr.is_some() || c.angle.is_some())
    }

    fn describe(&self) -> String {
        let angle = self
            .angle
            .map(|a| format!("{}° ({}° for 99 in 100)", a.mean, a.p99));
        let psnr = self.psnr.map(|p| format!("{p} dB"));
        [angle, psnr]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" and ")
    }
}

/// What `c` kept, as one cell.
pub fn kept(psnr: Option<f64>, angle: Option<AngleError>, kind: TexKind) -> String {
    match (angle, kind) {
        (Some(a), TexKind::Normal) => angle_text(a),
        (Some(a), _) => format!("{}, {}", angle_text(a), db(psnr)),
        (None, _) => db(psnr),
    }
}

pub fn angle_text(a: AngleError) -> String {
    if a == AngleError::default() {
        "lossless".into()
    } else {
        format!("{:.2}° ({:.2}°)", a.mean, a.p99)
    }
}

pub fn db(v: Option<f64>) -> String {
    match v {
        Some(v) if v.is_infinite() => "lossless".into(),
        Some(v) => format!("{v:.1} dB"),
        None => "not measured".into(),
    }
}

/// The format `logical` bakes to on `platform`: the declared one (checked
/// against `min_psnr` when set) or `auto`'s pick.
pub fn choose(
    platform: Platform,
    logical: &str,
    source: Source,
    settings: &TextureSettings,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Choice, String> {
    let content = Content::of(rgba);
    let kind = settings.kind;
    let of = (source, kind);
    let (picture, texels) = ((width, height, rgba), texels_hash(rgba));
    let what = match kind {
        TexKind::Color => content.describe(),
        _ => kind.describe(),
    };
    let requested = match &settings.format {
        Some(f) => f.clone(),
        None => settings
            .default
            .or(platform.default_texture_format())
            .map(String::from)
            .ok_or_else(|| {
                format!(
                    "`{logical}`: no format declared for {} and this platform has no safe default \
                     — add `formats = {{ {} = \"auto\" }}` (or CI4/CI8/RGBA5551/I4/I8)",
                    platform.key(),
                    platform.key()
                )
            })?,
    };
    if requested != "auto" {
        let supported = match kind {
            TexKind::Color => platform.supported_texture_formats().to_vec(),
            _ => formats(platform, kind),
        };
        if !supported.contains(&requested.as_str()) {
            return Err(format!(
                "`{logical}`: format `{requested}` is not supported on {}{} (supported: auto, {})",
                platform.key(),
                if kind.is_data() {
                    format!(" for `kind = \"{}\"`", kind.name())
                } else {
                    String::new()
                },
                supported.join(", ")
            ));
        }
        let c = measured(platform, of, &requested, picture, texels)?;
        if let (Platform::Pc | Platform::Web, Some(note)) = (platform, &c.note) {
            return Err(format!("`{logical}`: {requested}: {note}"));
        }
        let limits = Limits {
            psnr: settings.min_psnr,
            angle: settings.max_angle.map(max_angle),
        };
        if (c.psnr.is_some() || c.angle.is_some()) && !limits.kept_by(&c) {
            let all = all_measured(platform, of, picture, texels);
            let pass: Vec<&str> = all
                .iter()
                .filter(|o| limits.kept_by(o))
                .map(|o| o.format.as_str())
                .collect();
            let auto = pick(&all, limits).map_or(String::new(), |p| {
                format!(
                    "`auto` (picks {}, {}), ",
                    p.format,
                    kept(p.psnr, p.angle, kind)
                )
            });
            let pass = match &pass[..] {
                [] => "none".to_string(),
                some => some.join(", "),
            };
            if let Some(max) = limits.angle {
                return Err(format!(
                    "`{logical}`: {} {requested} keeps {} ({what}), and `max_angle` asks for {} — \
                     use {auto}a format that passes ({pass}), or raise `max_angle`",
                    platform.key(),
                    kept(c.psnr, c.angle, kind),
                    Limits {
                        psnr: limits.psnr,
                        angle: Some(max)
                    }
                    .describe(),
                ));
            }
            let (got, min) = (c.psnr, limits.psnr.unwrap_or_default());
            return Err(format!(
                "`{logical}`: {} {requested} keeps {} < min_psnr {min} ({what}) — use {auto}a \
                 format that passes ({pass}), or lower `min_psnr`",
                platform.key(),
                db(got),
            ));
        }
        let (levels, chain_bytes) = chain_bytes(platform, settings, &c, width, height, rgba)?;
        return Ok(Choice {
            format: requested,
            auto: false,
            bytes: c.bytes,
            levels,
            chain_bytes,
            psnr: c.psnr,
            threshold: settings.min_psnr,
            kind,
            angle: c.angle,
            max_angle: limits.angle,
            content,
            reason: if settings.format.is_some() {
                "declared".into()
            } else if settings.default.is_some() {
                format!("default for fonts on {}", platform.key())
            } else {
                format!("{}'s default", platform.key())
            },
            candidates: vec![c],
        });
    }
    let limits = Limits {
        // A normal map is judged by its angles; `min_psnr` is asked for.
        psnr: match kind {
            TexKind::Normal => settings.min_psnr,
            _ => Some(
                settings
                    .min_psnr
                    .unwrap_or(settings.quality.min_psnr_of(kind)),
            ),
        },
        angle: kind.has_normal().then(|| {
            settings
                .max_angle
                .map_or(settings.quality.max_angle(kind, platform), max_angle)
        }),
    };
    let all = all_measured(platform, of, picture, texels);
    let Some(best) = pick(&all, limits).cloned() else {
        let best = all
            .iter()
            .filter(|c| c.psnr.is_some())
            .max_by(|a, b| a.psnr.partial_cmp(&b.psnr).expect("no NaN"));
        return Err(format!(
            "`{logical}`: no {} format keeps {} ({what}; best {}) — lower `min_psnr` or \
             `quality`, or declare a format",
            platform.key(),
            limits.describe(),
            best.map_or("none measured".into(), |b| format!(
                "{} {}",
                b.format,
                kept(b.psnr, b.angle, kind)
            ))
        ));
    };
    let smaller: Vec<String> = all
        .iter()
        .filter(|c| c.bytes < best.bytes || (c.bytes == best.bytes && c.format != best.format))
        .map(|c| format!("{} {}", c.format, kept(c.psnr, c.angle, kind)))
        .collect();
    let reason = format!(
        "auto ({what}, keep {}): {} {}{}{}",
        limits.describe(),
        best.format,
        kept(best.psnr, best.angle, kind),
        if smaller.is_empty() {
            String::new()
        } else {
            format!("; not {}", smaller.join(", "))
        },
        if best.fits {
            ""
        } else {
            "; nothing that keeps it fits TMEM"
        }
    );
    let (levels, chain_bytes) = chain_bytes(platform, settings, &best, width, height, rgba)?;
    Ok(Choice {
        format: best.format.clone(),
        auto: true,
        bytes: best.bytes,
        levels,
        chain_bytes,
        psnr: best.psnr,
        threshold: limits.psnr,
        kind,
        angle: best.angle,
        max_angle: limits.angle,
        content,
        reason,
        candidates: all,
    })
}

/// The levels `c` ships on `platform` and their bytes: what the GPU stores
/// (the Web: the whole `.ktx2`).
fn chain_bytes(
    platform: Platform,
    settings: &TextureSettings,
    c: &Candidate,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(u32, u64), String> {
    let chain = settings
        .chain
        .filter(|_| matches!(platform, Platform::Pc | Platform::Web))
        .filter(|_| trino_core::mip::chainable(width, height));
    let Some(mean) = chain else {
        return Ok((1, c.bytes));
    };
    let bytes = match (BcFormat::parse(&c.format), Ktx2Mode::parse(&c.format)) {
        (Some(f), _) => f.chain_bytes(width, height),
        (_, Some(mode)) => match mode.chain_file_bytes(width, height, mean) {
            Some(bytes) => bytes,
            None => ktx2::encode_mipmapped(mode, width, height, rgba, mean)?
                .ktx2
                .len() as u64,
        },
        _ => trino_core::mip::rgba8_chain_bytes(width, height) as u64,
    };
    Ok((trino_core::mip::levels(width, height), bytes))
}

/// The smallest candidate that keeps `limits` (fitting memory first; the
/// closer one among equal sizes).
fn pick(all: &[Candidate], limits: Limits) -> Option<&Candidate> {
    let mean = |c: &Candidate| c.angle.map_or(0.0, |a| a.mean);
    all.iter().filter(|c| limits.kept_by(c)).min_by(|a, b| {
        (!a.fits, a.bytes)
            .cmp(&(!b.fits, b.bytes))
            .then(mean(a).total_cmp(&mean(b)))
            .then(b.psnr.partial_cmp(&a.psnr).expect("no NaN"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(format: Option<&str>) -> TextureSettings {
        TextureSettings {
            format: format.map(String::from),
            ..Default::default()
        }
    }

    /// A smooth opaque gradient, a white mask, a gray ramp, colored alpha.
    fn fixture(kind: &str) -> Vec<u8> {
        (0..32 * 32u32)
            .flat_map(|i| {
                let (x, y) = (i % 32, i / 32);
                match kind {
                    "opaque" => [(x * 4) as u8, (y * 2) as u8, 128, 255],
                    "mask" => {
                        let a = ((x as i32 - 16).abs() * 16).min(255) as u8;
                        [255, 255, 255, a]
                    }
                    "gray" => [(x * 8) as u8, (x * 8) as u8, (x * 8) as u8, 255],
                    // An N64 glow: intensity and coverage alike.
                    "glow" => [(x * 8) as u8; 4],
                    _ => [(x * 8) as u8, 40, (y * 8) as u8, (y * 8) as u8],
                }
            })
            .collect()
    }

    /// The editor asks for every texture's numbers after each change of an
    /// asset, from two threads: a picture is measured once.
    #[test]
    fn a_picture_is_measured_once_in_a_process() {
        // (A picture no other test has.)
        let rgba: Vec<u8> = (0..32 * 32u32)
            .flat_map(|i| [i as u8, (i / 7) as u8, 91, 255])
            .collect();
        let ask = |platform, rgba: &[u8]| {
            let before = MEASURES.get();
            let c = choose(
                platform,
                "sprites/once",
                Source::Sprite,
                &settings(Some("auto")),
                32,
                32,
                rgba,
            );
            (c.unwrap(), MEASURES.get() - before)
        };
        for platform in Platform::ALL {
            let formats = formats(platform, TexKind::Color).len() as u32;
            let (first, second) = std::thread::scope(|s| {
                let other = s.spawn(|| ask(platform, &rgba));
                (ask(platform, &rgba), other.join().unwrap())
            });
            assert_eq!(first.1 + second.1, formats, "{platform:?}");
            assert_eq!(first.0, second.0);
            let again = ask(platform, &rgba);
            assert_eq!((again.0, again.1), (first.0.clone(), 0), "{platform:?}");
            // What is remembered is what a measure says.
            for c in &first.0.candidates {
                let of = (Source::Sprite, TexKind::Color);
                assert_eq!(
                    Ok(c),
                    measure(platform, of, &c.format, 32, 32, &rgba).as_ref()
                );
            }
            // One texel is another picture.
            let mut other = rgba.clone();
            other[0] ^= 1;
            assert_eq!(ask(platform, &other).1, formats, "{platform:?}");
        }
    }

    /// A report adds up a chain's bytes; it has nothing of it encoded.
    #[test]
    fn measuring_a_mipmapped_texture_encodes_no_more_than_a_plain_one() {
        let encodes = |green: u8, chain| {
            let declared = TextureSettings {
                chain,
                ..settings(Some("KTX2-UASTC"))
            };
            // (Another picture each time: none is remembered.)
            let rgba = [10, green, 30, 255].repeat(64 * 64);
            let before = ktx2::ENCODES.get();
            let c = choose(
                Platform::Web,
                "sprites/x",
                Source::Sprite,
                &declared,
                64,
                64,
                &rgba,
            )
            .unwrap();
            (ktx2::ENCODES.get() - before, c)
        };
        let (plain, one) = encodes(201, None);
        let (mipmapped, all) = encodes(202, Some(MipAlpha::Opacity));
        assert!(plain > 0);
        assert_eq!(mipmapped, plain);
        assert_eq!((one.levels, all.levels), (1, 5));
        assert!(all.chain_bytes > one.chain_bytes);
    }

    fn auto(platform: Platform, kind: &str) -> Choice {
        choose(
            platform,
            "sprites/x",
            Source::Sprite,
            &settings(Some("auto")),
            32,
            32,
            &fixture(kind),
        )
        .unwrap()
    }

    #[test]
    fn auto_picks_by_content_without_being_told() {
        assert_eq!(auto(Platform::N3ds, "opaque").format, "ETC1");
        assert_eq!(auto(Platform::N3ds, "mask").format, "A8");
        assert_eq!(
            auto(Platform::N3ds, "gray").format,
            "ETC1",
            "a gray ramp is ETC1-friendly"
        );
        // A full alpha ramp in 4 bits keeps ~33 dB: RGBA8 at the default
        // 35, ETC1A4 at `low` (30).
        assert_eq!(auto(Platform::N3ds, "alpha").format, "RGBA8");
        let low = TextureSettings {
            format: Some("auto".into()),
            quality: Quality::Low,
            ..Default::default()
        };
        let c = choose(
            Platform::N3ds,
            "sprites/x",
            Source::Sprite,
            &low,
            32,
            32,
            &fixture("alpha"),
        );
        assert_eq!(c.unwrap().format, "ETC1A4");
        assert_eq!(auto(Platform::Pc, "opaque").format, "BC1");
        // BC3 and BC7 are the same size: the higher PSNR (BC7) wins.
        let mask = auto(Platform::Pc, "mask");
        assert_eq!(mask.format, "BC7", "{}", mask.reason);
        assert!(mask.reason.contains("BC3 "), "{}", mask.reason);
        // The RDP samples I4/I8 as (i, i, i, i): an opaque gray image would
        // turn translucent, so it takes a palette; a glow takes intensity.
        assert_eq!(auto(Platform::N64, "gray").format, "CI8");
        let glow = auto(Platform::N64, "glow");
        assert!(glow.format.starts_with('I'), "{}", glow.reason);
        // The reason names the content and what lost.
        let c = auto(Platform::N3ds, "mask");
        assert!(
            c.reason.contains("white mask") && c.reason.contains("ETC1 "),
            "{}",
            c.reason
        );
    }

    #[test]
    fn quality_and_min_psnr_move_the_pick() {
        let rgba = fixture("alpha");
        let at = |s: TextureSettings| {
            choose(
                Platform::N3ds,
                "sprites/x",
                Source::Sprite,
                &s,
                32,
                32,
                &rgba,
            )
            .unwrap()
            .format
        };
        let strict = at(TextureSettings {
            format: Some("auto".into()),
            min_psnr: Some(80.0),
            ..Default::default()
        });
        assert_eq!(strict, "RGBA8");
        let low = at(TextureSettings {
            format: Some("auto".into()),
            quality: Quality::Low,
            ..Default::default()
        });
        let high = at(TextureSettings {
            format: Some("auto".into()),
            quality: Quality::High,
            ..Default::default()
        });
        let size = |f: &str| N3dsFormat::parse(f).unwrap().bits_per_texel();
        assert!(size(&low) <= size(&high), "{low} vs {high}");
    }

    #[test]
    fn an_explicit_format_below_min_psnr_fails_with_the_way_out() {
        let s = TextureSettings {
            format: Some("ETC1".into()),
            min_psnr: Some(35.0),
            ..Default::default()
        };
        let err = choose(
            Platform::N3ds,
            "sprites/x",
            Source::Sprite,
            &s,
            32,
            32,
            &fixture("mask"),
        )
        .unwrap_err();
        assert!(
            err.contains("sprites/x") && err.contains("min_psnr 35"),
            "{err}"
        );
        assert!(
            err.contains("`auto` (picks A8, lossless)") && err.contains("RGBA8"),
            "{err}"
        );
        // Without min_psnr the declared format is the author's call.
        let c = choose(
            Platform::N3ds,
            "sprites/x",
            Source::Sprite,
            &settings(Some("ETC1")),
            32,
            32,
            &fixture("mask"),
        )
        .unwrap();
        assert!(!c.auto && c.reason == "declared" && c.psnr.unwrap() < 35.0);
    }

    #[test]
    fn bc_needs_whole_blocks_and_n64_needs_a_format() {
        let rgba = vec![255u8; 6 * 6 * 4];
        let c = choose(
            Platform::Pc,
            "sprites/x",
            Source::Sprite,
            &settings(None),
            6,
            6,
            &rgba,
        )
        .unwrap();
        assert_eq!(c.format, "RGBA8", "{}", c.reason);
        let err = choose(
            Platform::Pc,
            "sprites/x",
            Source::Sprite,
            &settings(Some("BC1")),
            6,
            6,
            &rgba,
        )
        .unwrap_err();
        assert!(err.contains("multiples of 4"), "{err}");
        let err = choose(
            Platform::N64,
            "sprites/x",
            Source::Sprite,
            &settings(None),
            6,
            6,
            &rgba,
        )
        .unwrap_err();
        assert!(err.contains("auto"), "{err}");
        let err = choose(
            Platform::N3ds,
            "sprites/x",
            Source::Sprite,
            &settings(Some("BC1")),
            6,
            6,
            &rgba,
        )
        .unwrap_err();
        assert!(err.contains("supported: auto, RGBA8"), "{err}");
    }

    #[test]
    fn a_font_atlas_is_staged_for_n64_intensity() {
        let rgba = fixture("mask");
        let font = measure(
            Platform::N64,
            (Source::FontAtlas, TexKind::Color),
            "I8",
            32,
            32,
            &rgba,
        )
        .unwrap();
        let sprite = measure(
            Platform::N64,
            (Source::Sprite, TexKind::Color),
            "I8",
            32,
            32,
            &rgba,
        )
        .unwrap();
        // A white-mask sprite is staged by its coverage too (`n64::stage`):
        // far closer than mksprite's solid white, though (i, i, i, i)
        // still attenuates twice.
        assert_eq!(font.psnr, sprite.psnr);
        let raw = psnr(&rgba, &N64Format::I8.preview(32, 32, &rgba).unwrap());
        assert!(font.psnr.unwrap() > raw + 10.0, "{font:?} vs {raw}");
    }
}
