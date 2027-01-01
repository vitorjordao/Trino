//! `TSTO`: a story baked for the runtime (`stories/<name>` blobs on every
//! target). Zero-copy: [`Story::parse`] checks the header, every record and
//! the string pool once, then panels decode on demand.
//!
//! Layout (little-endian), version 1:
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 4 | magic `TSTO` |
//! | 4 | 2 | version (1) |
//! | 6 | 2 | flags: bit 0 skippable |
//! | 8 | 8 | counts: panels, layers, camera keys, voices (u16 each) |
//! | 16 | 4 | music (`MusicId`, 0 = none) |
//! | 20 | 4 | caption font (`FontId`) |
//! | 24 | 4 | string pool length |
//! | 28 | 4 | the default voices' language (`LangId`, 0 = no voice) |
//! | 32 | | panels ([`PANEL`] each), layers ([`LAYER`]), keys ([`KEY`]), voices ([`VOICE`]), pool |
//!
//! **Panel** (32 bytes): first layer u16, layer count u8, hold u8 (0 time,
//! 1 voice, 2 input), first key u16, key count u8, enter u8 (0 cut, 1
//! fade), seconds f32, fade seconds f32, default voice u32, first voice u16,
//! voice count u8, reserved u8, caption key (offset u16, length u16),
//! asset group u32 (0 = none).
//!
//! **Layer** (16 bytes): sprite u32, width u16, height u16 (as baked for this
//! platform), depth f32 (1 = far, 0 = near), stereo depth i8, 3 reserved.
//!
//! **Key** (20 bytes): time f32, x f32, y f32, zoom f32, ease u8 (0 smooth,
//! 1 linear), 3 reserved. **Voice** (8 bytes): language (`LangId`), sound id.

use crate::audio::{MusicId, SoundId};
use crate::group::GroupId;
use crate::i18n::LangId;
use crate::render::{FontId, SpriteId};

pub const TSTO_MAGIC: &[u8; 4] = b"TSTO";
pub const TSTO_VERSION: u16 = 1;
pub const HEADER: usize = 32;
pub const PANEL: usize = 32;
pub const LAYER: usize = 16;
pub const KEY: usize = 20;
pub const VOICE: usize = 8;
/// Panels in a story.
pub const MAX_PANELS: usize = 32;
/// Layers in a panel, far to near.
pub const MAX_LAYERS: usize = 4;
/// Camera keys in a panel.
pub const MAX_KEYS: usize = 8;
/// Languages with their own voice in a panel.
pub const MAX_VOICES: usize = 8;
/// The longest a panel lasts, seconds.
pub const MAX_SECONDS: f32 = 3600.0;
/// The longest an enter fade lasts, seconds.
pub const MAX_FADE: f32 = 10.0;

/// Why a baked story was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoryError {
    BadMagic,
    UnsupportedVersion(u16),
    Truncated,
    /// A count, range or number out of its limits.
    BadRecord,
    /// A string outside the pool, or not UTF-8.
    BadString,
}

/// When a panel ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hold {
    /// After its seconds.
    Time,
    /// After its seconds, which the bake took from its voice.
    Voice,
    /// When the player presses A.
    Input,
}

/// One camera key: at `t` seconds the camera is `(x, y)` screens right and
/// down of the panel's center and `zoom` times closer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StoryKey {
    pub t: f32,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    /// Straight from the previous key (else eased in and out).
    pub linear: bool,
}

/// One layer of a panel, far to near.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StoryLayer {
    pub sprite: SpriteId,
    pub width: u16,
    pub height: u16,
    /// 1 = at infinity (moves least), 0 = at the lens.
    pub depth: f32,
    /// The layer's parallax on the 3DS top screen.
    pub stereo: i8,
}

/// One panel.
#[derive(Clone, Copy, Debug)]
pub struct StoryPanel<'a> {
    pub hold: Hold,
    /// Whether it fades in from black (else a cut).
    pub fade_in: bool,
    pub fade: f32,
    /// How long it lasts (`hold: Time` and `Voice`), or how long its camera
    /// moves (`Input`).
    pub seconds: f32,
    /// The default voice (`SoundId(0)` = none).
    pub voice: SoundId,
    /// The caption's string key (empty = none).
    pub text: &'a str,
    /// The asset group its layers are in, if the story names one.
    pub group: Option<GroupId>,
    layer_first: u16,
    pub layers: u8,
    key_first: u16,
    pub keys: u8,
    voice_first: u16,
    pub voices: u8,
}

/// A parsed `TSTO` blob.
#[derive(Clone, Copy, Debug)]
pub struct Story<'a> {
    bytes: &'a [u8],
    pub panels: u8,
    pub skippable: bool,
    pub music: MusicId,
    pub font: FontId,
    /// The language the default voices speak.
    pub voice_lang: LangId,
    layers_at: usize,
    keys_at: usize,
    voices_at: usize,
    pool: &'a str,
}

impl<'a> Story<'a> {
    /// Check `bytes` and keep them. Every record is checked here, so the
    /// accessors cannot fail or panic.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn parse(bytes: &'a [u8]) -> Result<Story<'a>, StoryError> {
        if bytes.len() < HEADER {
            return Err(if bytes.starts_with(TSTO_MAGIC) {
                StoryError::Truncated
            } else {
                StoryError::BadMagic
            });
        }
        if &bytes[..4] != TSTO_MAGIC {
            return Err(StoryError::BadMagic);
        }
        let version = rd16(bytes, 4);
        if version != TSTO_VERSION {
            return Err(StoryError::UnsupportedVersion(version));
        }
        let panels = rd16(bytes, 8) as usize;
        let layers = rd16(bytes, 10) as usize;
        let keys = rd16(bytes, 12) as usize;
        let voices = rd16(bytes, 14) as usize;
        if panels == 0
            || panels > MAX_PANELS
            || layers > MAX_PANELS * MAX_LAYERS
            || keys > MAX_PANELS * MAX_KEYS
            || voices > MAX_PANELS * MAX_VOICES
        {
            return Err(StoryError::BadRecord);
        }
        let pool_len = rd32(bytes, 24) as usize;
        let layers_at = HEADER + panels * PANEL;
        let keys_at = layers_at + layers * LAYER;
        let voices_at = keys_at + keys * KEY;
        let pool_at = voices_at + voices * VOICE;
        // The pool is bounded by what 16-bit offsets and lengths can name,
        // so the sum cannot wrap.
        if pool_len > 0x2_0000 || bytes.len() < pool_at + pool_len {
            return Err(StoryError::Truncated);
        }
        let pool = core::str::from_utf8(&bytes[pool_at..pool_at + pool_len])
            .map_err(|_| StoryError::BadString)?;
        let story = Story {
            bytes,
            panels: panels as u8,
            skippable: rd16(bytes, 6) & 1 != 0,
            music: MusicId(rd32(bytes, 16)),
            font: FontId(rd32(bytes, 20)),
            voice_lang: LangId(rd32(bytes, 28)),
            layers_at,
            keys_at,
            voices_at,
            pool,
        };
        for i in 0..panels {
            let b = &bytes[HEADER + i * PANEL..HEADER + (i + 1) * PANEL];
            let layer_first = rd16(b, 0) as usize;
            let layer_count = b[2] as usize;
            let key_first = rd16(b, 4) as usize;
            let key_count = b[6] as usize;
            let voice_first = rd16(b, 20) as usize;
            let voice_count = b[22] as usize;
            let seconds = rdf(b, 8);
            let fade = rdf(b, 12);
            if layer_count > MAX_LAYERS
                || key_count > MAX_KEYS
                || voice_count > MAX_VOICES
                || layer_first + layer_count > layers
                || key_first + key_count > keys
                || voice_first + voice_count > voices
                || b[3] > 2
                || b[7] > 1
                || !(0.0..=MAX_SECONDS).contains(&seconds)
                || !(0.0..=MAX_FADE).contains(&fade)
            {
                return Err(StoryError::BadRecord);
            }
            let off = rd16(b, 24) as usize;
            let len = rd16(b, 26) as usize;
            if pool.get(off..off + len).is_none() {
                return Err(StoryError::BadString);
            }
        }
        for i in 0..layers {
            let b = &bytes[layers_at + i * LAYER..layers_at + (i + 1) * LAYER];
            if rd16(b, 4) == 0 || rd16(b, 6) == 0 || !(0.0..=1.0).contains(&rdf(b, 8)) {
                return Err(StoryError::BadRecord);
            }
        }
        for i in 0..keys {
            let b = &bytes[keys_at + i * KEY..keys_at + (i + 1) * KEY];
            if !(0.0..=MAX_SECONDS).contains(&rdf(b, 0))
                || !(-4.0..=4.0).contains(&rdf(b, 4))
                || !(-4.0..=4.0).contains(&rdf(b, 8))
                || !(0.25..=8.0).contains(&rdf(b, 12))
                || b[16] > 1
            {
                return Err(StoryError::BadRecord);
            }
        }
        Ok(story)
    }

    /// Panel `i`, clamped to the last one.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn panel(&self, i: usize) -> StoryPanel<'a> {
        let i = i.min(self.panels as usize - 1);
        let b = &self.bytes[HEADER + i * PANEL..HEADER + (i + 1) * PANEL];
        let off = rd16(b, 24) as usize;
        let group = rd32(b, 28);
        StoryPanel {
            hold: match b[3] {
                1 => Hold::Voice,
                2 => Hold::Input,
                _ => Hold::Time,
            },
            fade_in: b[7] != 0,
            seconds: rdf(b, 8),
            fade: rdf(b, 12),
            voice: SoundId(rd32(b, 16)),
            text: self.pool.get(off..off + rd16(b, 26) as usize).unwrap_or(""),
            group: (group != 0).then_some(GroupId(group)),
            layer_first: rd16(b, 0),
            layers: b[2],
            key_first: rd16(b, 4),
            keys: b[6],
            voice_first: rd16(b, 20),
            voices: b[22],
        }
    }

    /// Layer `j` of `panel` (`j < panel.layers`).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn layer(&self, panel: &StoryPanel<'_>, j: usize) -> StoryLayer {
        let j = j.min((panel.layers as usize).saturating_sub(1));
        let at = self.layers_at + (panel.layer_first as usize + j) * LAYER;
        let b = &self.bytes[at..at + LAYER];
        StoryLayer {
            sprite: SpriteId(rd32(b, 0)),
            width: rd16(b, 4),
            height: rd16(b, 6),
            depth: rdf(b, 8),
            stereo: b[12] as i8,
        }
    }

    /// Camera key `j` of `panel` (`j < panel.keys`).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn key(&self, panel: &StoryPanel<'_>, j: usize) -> StoryKey {
        let j = j.min((panel.keys as usize).saturating_sub(1));
        let at = self.keys_at + (panel.key_first as usize + j) * KEY;
        let b = &self.bytes[at..at + KEY];
        StoryKey {
            t: rdf(b, 0),
            x: rdf(b, 4),
            y: rdf(b, 8),
            zoom: rdf(b, 12),
            linear: b[16] == 1,
        }
    }

    /// The voice of `panel` in `lang`: its own recording, else the default.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn voice(&self, panel: &StoryPanel<'_>, lang: LangId) -> SoundId {
        for j in 0..panel.voices as usize {
            let at = self.voices_at + (panel.voice_first as usize + j) * VOICE;
            if rd32(self.bytes, at) == lang.0 {
                return SoundId(rd32(self.bytes, at + 4));
            }
        }
        panel.voice
    }

    /// Whether `panel` has a voice that speaks `lang`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn speaks(&self, panel: &StoryPanel<'_>, lang: LangId) -> bool {
        let voice = self.voice(panel, lang);
        voice.0 != 0 && (voice != panel.voice || lang == self.voice_lang)
    }

    /// The seconds of every `Time` and `Voice` panel added up (the length of
    /// a story with no `Input` panel and no waiting).
    pub fn seconds(&self) -> f32 {
        let mut total = 0.0;
        for i in 0..self.panels as usize {
            total += self.panel(i).seconds;
        }
        total
    }
}

fn rd16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn rdf(b: &[u8], at: usize) -> f32 {
    f32::from_bits(rd32(b, at))
}
