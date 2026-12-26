//! The audio contract. Backends: cpal (PC), libdragon mixer (N64), ndsp
//! (3DS).
//!
//! Beyond fire-and-forget sounds and one music track, games get:
//!
//! - **Volume and pan** per playback ([`SoundParams`]); [`spatialize`]
//!   turns a world position into them for a [`Listener`] (the camera):
//!   distance attenuation + stereo pan — positional audio that costs a
//!   dot product, on every target.
//! - **Voices**: playbacks you keep a handle to and steer every frame
//!   (ambient loops, engines). Scene sound sources use them through
//!   [`Ambience`].
//! - **Stingers**: a short musical phrase over the music (coin fanfare,
//!   discovery); the music ducks while it plays and comes back by itself.
//! - **Buses** ([`Bus`]): every playback belongs to one (music, effects,
//!   voice, ambience, UI); each has a user volume and a mute, and
//!   [`DuckRule`]s lower one bus while another sounds (dialogue over music).
//!   [`BusMixer`] is the arithmetic every backend runs; [`MixerConfig`] is
//!   the baked `assets/audio.toml` (bus defaults and duck rules), and
//!   [`BusSettings`] packs a player's volumes for a console save.
//!
//! - **Pitch** per playback ([`SoundParams::pitch`], Bongo-Kart #175): an
//!   engine's revs, wind, a doppler shift; [`crate::voices::VoicePool`] places
//!   sounds in the world with a voice budget, priorities and doppler (#179).
//! - **Music control** (Bongo-Kart #177): pause and resume, the position,
//!   a crossfade to another track, layered tracks (stems) mixed live, and a
//!   filter on a bus (underwater, a muffled pause menu).
//!   [`Audio::audio_features`] says what a backend does: the PC and the Web
//!   do all of it; the consoles pitch, pause and report the position, and
//!   fall back to a cut for a crossfade and to the first layer.
//! - **Follow-ups** (#198): high-pass and band-pass bus filters, holding a
//!   bus with [`Audio::pause_bus`] (a pause menu freezes the gameplay's
//!   sounds while the UI and the music play on), the music's pan
//!   ([`Audio::set_music_pan`]) and a wider pitch range where the backend
//!   allows it ([`AudioFeatures::pitch_min`]).
//!
//! Every method beyond the original four has a default, so backends and
//! test doubles that only implement the basics keep working (silently).

use crate::math::Vec3;
use crate::render3d::Camera3;

/// Handle to a baked sound effect (`.wav64` on N64, PCM elsewhere).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SoundId(pub u32);

impl SoundId {
    /// Handle from a logical asset path, e.g. `SoundId::from_path("sounds/beep")`.
    pub const fn from_path(logical_path: &str) -> Self {
        SoundId(crate::asset::asset_id(logical_path))
    }
}

/// Handle to a baked music track (`.xm64` on N64, streamed elsewhere).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct MusicId(pub u32);

impl MusicId {
    pub const fn from_path(logical_path: &str) -> Self {
        MusicId(crate::asset::asset_id(logical_path))
    }
}

/// Volume and stereo position of one playback.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SoundParams {
    /// 0 = silent, 1 = as baked.
    pub volume: f32,
    /// -1 = left, 0 = center, 1 = right.
    pub pan: f32,
    /// The bus it plays on; `None` = the asset's (`bus` in the manifest,
    /// else [`Bus::Sfx`] for sounds and [`Bus::Music`] for music). Read when
    /// the playback starts: `set_voice` doesn't move a voice.
    pub bus: Option<Bus>,
    /// Playback rate (Bongo-Kart #175): 1 = as baked, 2 = an octave up in
    /// half the time, 0.5 = an octave down in twice the time; kept within
    /// [`PITCH_MIN`]..=[`PITCH_MAX`] on every backend ([`SoundParams::rate`]),
    /// and within [`PITCH_WIDE_MIN`]..=[`PITCH_WIDE_MAX`] where
    /// [`AudioFeatures::pitch_min`] and [`AudioFeatures::pitch_max`] say so
    /// ([`SoundParams::rate_in`]: the PC and the Web). Per playback: it never
    /// changes another's. `set_voice` applies it too. Sounds streamed from
    /// storage (`stream = true`) and music ignore it.
    pub pitch: f32,
}

/// The lowest and highest [`SoundParams::pitch`] every backend plays.
pub const PITCH_MIN: f32 = 0.5;
pub const PITCH_MAX: f32 = 2.0;

/// The wider range the PC and the Web play ([`AudioFeatures::pitch_min`] and
/// [`AudioFeatures::pitch_max`]): two octaves each way. The consoles keep
/// [`PITCH_MIN`]..=[`PITCH_MAX`].
pub const PITCH_WIDE_MIN: f32 = 0.25;
pub const PITCH_WIDE_MAX: f32 = 4.0;

/// A pitch within [`PITCH_MIN`]..=[`PITCH_MAX`] (NaN plays at 1).
pub fn clamp_pitch(pitch: f32) -> f32 {
    clamp_pitch_within(pitch, PITCH_MIN, PITCH_MAX)
}

/// A pitch within `min..=max` (NaN plays at 1): a backend's own range
/// ([`AudioFeatures::clamp_pitch`]).
pub fn clamp_pitch_within(pitch: f32, min: f32, max: f32) -> f32 {
    if pitch.is_nan() {
        1.0
    } else {
        pitch.clamp(min, max)
    }
}

impl SoundParams {
    pub const DEFAULT: SoundParams = SoundParams {
        volume: 1.0,
        pan: 0.0,
        bus: None,
        pitch: 1.0,
    };

    /// The pitch every backend plays ([`clamp_pitch`]).
    pub fn rate(&self) -> f32 {
        clamp_pitch(self.pitch)
    }

    /// The pitch a backend with `features` plays: within its own range
    /// ([`AudioFeatures::pitch_min`], [`AudioFeatures::pitch_max`]).
    pub fn rate_in(&self, features: &AudioFeatures) -> f32 {
        features.clamp_pitch(self.pitch)
    }

    /// These params on `bus`.
    pub const fn on(self, bus: Bus) -> Self {
        SoundParams {
            bus: Some(bus),
            ..self
        }
    }

    /// Left/right gains (constant-sum pan, clamped): what backends feed
    /// their per-channel volumes.
    pub fn gains(&self) -> (f32, f32) {
        let v = self.volume.max(0.0);
        let p = self.pan.clamp(-1.0, 1.0);
        (v * (1.0 - p).min(1.0), v * (1.0 + p).min(1.0))
    }
}

impl Default for SoundParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A playing sound that can be steered or stopped (see [`Audio::play_voice`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct VoiceId(pub u32);

/// A mixer bus. Every playback belongs to one; each has a volume (the
/// player's setting), a mute and [`DuckRule`]s. A playback's gain is
/// master × its bus × the bus's ducking (× its own volume and pan).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
#[repr(u8)]
pub enum Bus {
    /// Scales every other bus; nothing plays on it directly.
    Master = 0,
    Music = 1,
    Sfx = 2,
    /// Dialogue, barks.
    Voice = 3,
    /// Positional loops (scene `sound` components).
    Ambience = 4,
    /// Menu clicks.
    Ui = 5,
}

impl Bus {
    pub const COUNT: usize = 6;
    pub const ALL: [Bus; Bus::COUNT] = [
        Bus::Master,
        Bus::Music,
        Bus::Sfx,
        Bus::Voice,
        Bus::Ambience,
        Bus::Ui,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(i: usize) -> Option<Bus> {
        if i < Bus::COUNT {
            Some(Bus::ALL[i])
        } else {
            None
        }
    }

    /// The name in `assets/audio.toml` and the manifest's `bus`.
    pub const fn label(self) -> &'static str {
        match self {
            Bus::Master => "master",
            Bus::Music => "music",
            Bus::Sfx => "sfx",
            Bus::Voice => "voice",
            Bus::Ambience => "ambience",
            Bus::Ui => "ui",
        }
    }

    pub fn from_label(label: &str) -> Option<Bus> {
        Bus::ALL.into_iter().find(|b| b.label() == label)
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A set of buses (one bit per [`Bus::index`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct BusSet(pub u8);

impl BusSet {
    pub const EMPTY: BusSet = BusSet(0);

    pub const fn contains(self, bus: Bus) -> bool {
        self.0 & bus.bit() != 0
    }

    pub fn insert(&mut self, bus: Bus) {
        self.0 |= bus.bit();
    }

    pub fn set(&mut self, bus: Bus, on: bool) {
        if on {
            self.0 |= bus.bit();
        } else {
            self.0 &= !bus.bit();
        }
    }
}

/// While anything plays on `trigger`, `target` falls to `level` over
/// `attack_ms`, and comes back over `release_ms` once `trigger` is quiet
/// (linear ramps; 0 ms = at once). Two rules on one target: the deeper
/// duck wins.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DuckRule {
    pub trigger: Bus,
    pub target: Bus,
    /// Target gain while ducked, 0..1 (1 removes the rule).
    pub level: f32,
    pub attack_ms: u16,
    pub release_ms: u16,
}

impl DuckRule {
    /// The issue's example: voice ducks music to 0.4 over 150 ms, back in 300 ms.
    pub const fn new(
        trigger: Bus,
        target: Bus,
        level: f32,
        attack_ms: u16,
        release_ms: u16,
    ) -> Self {
        DuckRule {
            trigger,
            target,
            level,
            attack_ms,
            release_ms,
        }
    }
}

/// Most duck rules a mixer keeps.
pub const MAX_DUCK_RULES: usize = 8;

/// Bus volumes, mutes and ducking: the arithmetic of every backend's mixer
/// (PC per output buffer, N64/3DS per frame, Web per frame). No allocation,
/// deterministic.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BusMixer {
    volumes: [f32; Bus::COUNT],
    muted: BusSet,
    /// Buses held by [`Audio::pause_bus`] (not part of [`BusSettings`]: a
    /// pause is a moment of the game, never a player's setting).
    paused: BusSet,
    rules: [Option<DuckRule>; MAX_DUCK_RULES],
    /// Current gain of each rule's ramp (1 = not ducking).
    ramps: [f32; MAX_DUCK_RULES],
}

impl Default for BusMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl BusMixer {
    pub const fn new() -> Self {
        BusMixer {
            volumes: [1.0; Bus::COUNT],
            muted: BusSet::EMPTY,
            paused: BusSet::EMPTY,
            rules: [None; MAX_DUCK_RULES],
            ramps: [1.0; MAX_DUCK_RULES],
        }
    }

    pub fn set_volume(&mut self, bus: Bus, volume: f32) {
        self.volumes[bus.index()] = volume.clamp(0.0, 1.0);
    }

    pub fn volume(&self, bus: Bus) -> f32 {
        self.volumes[bus.index()]
    }

    pub fn set_muted(&mut self, bus: Bus, muted: bool) {
        self.muted.set(bus, muted);
    }

    pub fn muted(&self, bus: Bus) -> bool {
        self.muted.contains(bus)
    }

    /// Hold (or release) `bus` ([`Audio::pause_bus`]).
    pub fn set_paused(&mut self, bus: Bus, paused: bool) {
        self.paused.set(bus, paused);
    }

    /// `bus` was paused itself (the master's pause isn't counted: see
    /// [`BusMixer::held`]).
    pub fn paused(&self, bus: Bus) -> bool {
        self.paused.contains(bus)
    }

    /// What plays on `bus` stands still now: `bus` is paused, or the master is.
    pub fn held(&self, bus: Bus) -> bool {
        self.paused.contains(bus) || self.paused.contains(Bus::Master)
    }

    /// Add or replace the rule for `rule.trigger` → `rule.target`; a level
    /// of 1 or more removes it. False when the rule is invalid (a bus ducking
    /// itself, the master on either side) or the table is full.
    pub fn set_duck(&mut self, rule: DuckRule) -> bool {
        if rule.trigger == rule.target || rule.trigger == Bus::Master || rule.target == Bus::Master
        {
            return false;
        }
        let same = |r: &Option<DuckRule>| {
            r.is_some_and(|r| r.trigger == rule.trigger && r.target == rule.target)
        };
        let existing = self.rules.iter().position(same);
        if rule.level >= 1.0 {
            if let Some(i) = existing {
                self.rules[i] = None;
                self.ramps[i] = 1.0;
            }
            return true;
        }
        let rule = DuckRule {
            level: rule.level.max(0.0),
            ..rule
        };
        match existing.or_else(|| self.rules.iter().position(Option::is_none)) {
            Some(i) => {
                self.rules[i] = Some(rule);
                self.ramps[i] = self.ramps[i].max(rule.level);
                true
            }
            None => false,
        }
    }

    pub fn clear_ducks(&mut self) {
        self.rules = [None; MAX_DUCK_RULES];
        self.ramps = [1.0; MAX_DUCK_RULES];
    }

    /// The rules, in table order.
    pub fn ducks(&self) -> impl Iterator<Item = DuckRule> + '_ {
        self.rules.iter().flatten().copied()
    }

    /// Advance the duck ramps by `dt` seconds; `sounding` = the buses with
    /// something playing on them.
    pub fn update(&mut self, dt: f32, sounding: BusSet) {
        let ms = dt.max(0.0) * 1000.0;
        for (rule, ramp) in self.rules.iter().zip(self.ramps.iter_mut()) {
            let Some(rule) = rule else { continue };
            let depth = 1.0 - rule.level;
            let (goal, ms_total) = if sounding.contains(rule.trigger) {
                (rule.level, rule.attack_ms)
            } else {
                (1.0, rule.release_ms)
            };
            if ms_total == 0 || depth <= 0.0 {
                *ramp = goal;
                continue;
            }
            let step = depth * ms / ms_total as f32;
            *ramp = if *ramp > goal {
                (*ramp - step).max(goal)
            } else {
                (*ramp + step).min(goal)
            };
        }
    }

    /// Ducking of `bus` right now (1 = none).
    pub fn duck(&self, bus: Bus) -> f32 {
        self.rules
            .iter()
            .zip(self.ramps)
            .filter(|(r, _)| r.is_some_and(|r| r.target == bus))
            .fold(1.0, |g, (_, ramp)| g.min(ramp))
    }

    /// Gain of a playback on `bus`: master × bus volume × ducking, 0 when
    /// the bus or the master is muted. `gain(Master)` is the master alone.
    pub fn gain(&self, bus: Bus) -> f32 {
        let master = if self.muted(Bus::Master) {
            0.0
        } else {
            self.volume(Bus::Master)
        };
        if bus == Bus::Master {
            return master;
        }
        if self.muted(bus) {
            return 0.0;
        }
        master * self.volume(bus) * self.duck(bus)
    }

    /// [`BusMixer::gain`] of every bus, by index.
    pub fn gains(&self) -> [f32; Bus::COUNT] {
        Bus::ALL.map(|b| self.gain(b))
    }

    /// Volumes and mutes (what a player sets).
    pub fn settings(&self) -> BusSettings {
        BusSettings {
            volumes: self.volumes,
            muted: self.muted,
        }
    }

    pub fn apply_settings(&mut self, s: &BusSettings) {
        for b in Bus::ALL {
            self.set_volume(b, s.volumes[b.index()]);
        }
        self.muted = s.muted;
    }
}

/// A player's bus volumes and mutes. The PC runner keeps them in
/// `<save_name>.audio`; a console game that wants them in its save stores
/// [`BusSettings::to_bytes`] (4 bits per bus volume, 6 mute bits).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BusSettings {
    pub volumes: [f32; Bus::COUNT],
    pub muted: BusSet,
}

impl Default for BusSettings {
    fn default() -> Self {
        BusSettings {
            volumes: [1.0; Bus::COUNT],
            muted: BusSet::EMPTY,
        }
    }
}

impl BusSettings {
    /// What `audio` plays with now.
    pub fn read(audio: &dyn Audio) -> Self {
        let mut s = BusSettings::default();
        for b in Bus::ALL {
            s.volumes[b.index()] = audio.bus_volume(b);
            s.muted.set(b, audio.bus_muted(b));
        }
        s
    }

    pub fn apply(&self, audio: &mut dyn Audio) {
        for b in Bus::ALL {
            audio.set_bus_volume(b, self.volumes[b.index()]);
            audio.set_bus_muted(b, self.muted.contains(b));
        }
    }

    /// Bits 0..24: a 4-bit volume per bus (0..=15 of 1.0) by index; bits
    /// 24..30: the mutes.
    pub fn pack(&self) -> u32 {
        let mut v = 0u32;
        for (i, vol) in self.volumes.iter().enumerate() {
            let q = (vol.clamp(0.0, 1.0) * 15.0 + 0.5) as u32;
            v |= q.min(15) << (i * 4);
        }
        v | (self.muted.0 as u32 & 0x3F) << 24
    }

    pub fn unpack(v: u32) -> Self {
        let mut s = BusSettings::default();
        for (i, vol) in s.volumes.iter_mut().enumerate() {
            *vol = ((v >> (i * 4)) & 15) as f32 / 15.0;
        }
        s.muted = BusSet((v >> 24) as u8 & 0x3F);
        s
    }

    pub fn to_bytes(&self) -> [u8; 4] {
        self.pack().to_le_bytes()
    }

    pub fn from_bytes(b: [u8; 4]) -> Self {
        Self::unpack(u32::from_le_bytes(b))
    }
}

/// The project's mix, baked from `assets/audio.toml` (the `audio/mixer`
/// asset, `TMIX`): each bus's starting volume and the duck rules. Backends
/// apply it at load; a player's [`BusSettings`] go on top.
///
/// `TMIX` v1, little-endian: `"TMIX"`, u16 version, u8 bus count (6), u8
/// rule count (≤ [`MAX_DUCK_RULES`]), a u16 volume per bus in thousandths,
/// then per rule u8 trigger, u8 target, u16 level in thousandths, u16
/// attack ms, u16 release ms.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MixerConfig {
    pub volumes: [f32; Bus::COUNT],
    pub ducks: [Option<DuckRule>; MAX_DUCK_RULES],
}

impl Default for MixerConfig {
    fn default() -> Self {
        MixerConfig {
            volumes: [1.0; Bus::COUNT],
            ducks: [None; MAX_DUCK_RULES],
        }
    }
}

impl MixerConfig {
    pub const MAGIC: [u8; 4] = *b"TMIX";
    pub const VERSION: u16 = 1;
    /// The logical path of the baked asset.
    pub const LOGICAL: &'static str = "audio/mixer";

    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < 8 || bytes[..4] != Self::MAGIC {
            return Err("TMIX: bad magic");
        }
        if u16::from_le_bytes([bytes[4], bytes[5]]) != Self::VERSION {
            return Err("TMIX: unsupported version");
        }
        let (buses, rules) = (bytes[6] as usize, bytes[7] as usize);
        if buses != Bus::COUNT || rules > MAX_DUCK_RULES {
            return Err("TMIX: bad counts");
        }
        if bytes.len() != 8 + buses * 2 + rules * 8 {
            return Err("TMIX: bad length");
        }
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let mut cfg = MixerConfig::default();
        for (i, v) in cfg.volumes.iter_mut().enumerate() {
            *v = (u16_at(8 + i * 2).min(1000)) as f32 / 1000.0;
        }
        let base = 8 + buses * 2;
        for (i, slot) in cfg.ducks.iter_mut().take(rules).enumerate() {
            let r = &bytes[base + i * 8..base + i * 8 + 8];
            let (Some(trigger), Some(target)) = (
                Bus::from_index(r[0] as usize),
                Bus::from_index(r[1] as usize),
            ) else {
                return Err("TMIX: bad bus");
            };
            *slot = Some(DuckRule {
                trigger,
                target,
                level: u16_at(base + i * 8 + 2).min(1000) as f32 / 1000.0,
                attack_ms: u16_at(base + i * 8 + 4),
                release_ms: u16_at(base + i * 8 + 6),
            });
        }
        Ok(cfg)
    }

    /// Bytes [`MixerConfig::encode`] writes.
    pub fn encoded_len(&self) -> usize {
        8 + Bus::COUNT * 2 + self.ducks.iter().flatten().count() * 8
    }

    /// Write the `TMIX` blob into `out` (at least [`MixerConfig::encoded_len`]
    /// bytes); returns the length.
    pub fn encode(&self, out: &mut [u8]) -> usize {
        let per_mille = |v: f32| ((v.clamp(0.0, 1.0) * 1000.0 + 0.5) as u16).to_le_bytes();
        out[..4].copy_from_slice(&Self::MAGIC);
        out[4..6].copy_from_slice(&Self::VERSION.to_le_bytes());
        out[6] = Bus::COUNT as u8;
        out[7] = self.ducks.iter().flatten().count() as u8;
        let mut at = 8;
        for v in self.volumes {
            out[at..at + 2].copy_from_slice(&per_mille(v));
            at += 2;
        }
        for r in self.ducks.iter().flatten() {
            out[at] = r.trigger as u8;
            out[at + 1] = r.target as u8;
            out[at + 2..at + 4].copy_from_slice(&per_mille(r.level));
            out[at + 4..at + 6].copy_from_slice(&r.attack_ms.to_le_bytes());
            out[at + 6..at + 8].copy_from_slice(&r.release_ms.to_le_bytes());
            at += 8;
        }
        at
    }

    /// Set every bus volume and replace the duck rules.
    pub fn apply(&self, audio: &mut dyn Audio) {
        for b in Bus::ALL {
            audio.set_bus_volume(b, self.volumes[b.index()]);
        }
        audio.clear_ducks();
        for r in self.ducks.iter().flatten() {
            audio.set_duck(*r);
        }
    }
}

/// Bytes before a [`SoundBlob`]'s payload.
pub const SOUND_HEADER_LEN: usize = 20;

/// Codec of a baked PC/Web sound ([`SoundBlob`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SoundCodec {
    /// 16-bit signed little-endian, interleaved when stereo.
    Pcm16 = 0,
    /// An Ogg Vorbis file.
    Vorbis = 1,
}

/// A baked sound or track for the PC and the Web (`TSN2`, issue #53): the
/// codec, the bus it plays on by default, loop and stream flags, and the
/// encoded payload. The consoles have their own containers (wav64 on the
/// N64, the 3DS shim's header).
///
/// Little-endian: `"TSN2"`, u8 codec, u8 bus, u8 flags (bit 0 loop, bit 1
/// stream), u8 channels (1, or 2 for a stereo track, ADR 0074), u32 sample
/// rate, u32 frames (per channel), u32 payload bytes, payload. `TSND` (v1:
/// f32 mono, no flags) is still read by the PC loader.
///
/// `channels` is what plays: a stereo Ogg file under a mono header is
/// averaged as it decodes (a sound effect whose source is such a file).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SoundBlob<'a> {
    pub codec: SoundCodec,
    pub bus: Bus,
    pub looped: bool,
    pub stream: bool,
    /// Channels it plays: 1, or 2 (left, right).
    pub channels: u8,
    pub sample_rate: u32,
    /// Samples per channel.
    pub frames: u32,
    pub payload: &'a [u8],
}

impl<'a> SoundBlob<'a> {
    pub const MAGIC: [u8; 4] = *b"TSN2";
    pub const HEADER_LEN: usize = SOUND_HEADER_LEN;

    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < Self::HEADER_LEN || bytes[..4] != Self::MAGIC {
            return Err("TSN2: bad magic");
        }
        let codec = match bytes[4] {
            0 => SoundCodec::Pcm16,
            1 => SoundCodec::Vorbis,
            _ => return Err("TSN2: unknown codec"),
        };
        let bus = Bus::from_index(bytes[5] as usize).ok_or("TSN2: bad bus")?;
        let channels = bytes[7];
        if !(1..=2).contains(&channels) {
            return Err("TSN2: only mono and stereo");
        }
        let u32_at = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let payload = &bytes[Self::HEADER_LEN..];
        if payload.len() != u32_at(16) as usize {
            return Err("TSN2: bad payload length");
        }
        let frames = u32_at(12);
        if codec == SoundCodec::Pcm16 && payload.len() as u64 != frames as u64 * 2 * channels as u64
        {
            return Err("TSN2: PCM length disagrees with the frame count");
        }
        Ok(SoundBlob {
            codec,
            bus,
            looped: bytes[6] & 1 != 0,
            stream: bytes[6] & 2 != 0,
            channels,
            sample_rate: u32_at(8),
            frames,
            payload,
        })
    }

    /// The header for this blob (the payload follows it).
    pub fn header(&self) -> [u8; SOUND_HEADER_LEN] {
        let mut h = [0u8; SOUND_HEADER_LEN];
        h[..4].copy_from_slice(&Self::MAGIC);
        h[4] = self.codec as u8;
        h[5] = self.bus as u8;
        h[6] = self.looped as u8 | (self.stream as u8) << 1;
        h[7] = self.channels;
        h[8..12].copy_from_slice(&self.sample_rate.to_le_bytes());
        h[12..16].copy_from_slice(&self.frames.to_le_bytes());
        h[16..20].copy_from_slice(&(self.payload.len() as u32).to_le_bytes());
        h
    }
}

/// What a backend's audio holds and does, for budgets and self-tests.
/// Counters since the backend started; zeros on backends that don't count.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct AudioStats {
    /// Playbacks sounding now (one-shots, voices, music, stingers).
    pub voices: u16,
    /// Of those, the ones streaming from storage.
    pub streams: u16,
    /// Memory held by loaded sounds (decoded or compressed, as resident).
    pub resident_bytes: u32,
    /// Memory held by streaming buffers.
    pub stream_bytes: u32,
    /// Stream buffers the output found empty (a decoder fell behind).
    pub underruns: u32,
    /// Sample frames the streams have delivered (progress).
    pub streamed_frames: u32,
}

/// A filter on a bus ([`Audio::set_bus_filter`]): the low-pass came with
/// #177, the high-pass and the band-pass with #198.
///
/// Every edge is a 12 dB/octave Butterworth biquad. A band-pass is a
/// high-pass at its lower edge followed by a low-pass at its upper one: both
/// ends cut, 12 dB/octave each (a small radio, a telephone), the same on the
/// PC's mixer and the Web's `BiquadFilterNode`s.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BusFilter {
    /// Cuts above `cutoff_hz`: what is under water, behind a wall or under a
    /// pause menu. Kept within 20..=20 000 Hz.
    LowPass { cutoff_hz: f32 },
    /// Cuts below `cutoff_hz`: thin, tinny, far away. Kept within
    /// 20..=20 000 Hz.
    HighPass { cutoff_hz: f32 },
    /// Keeps `low_hz..high_hz` and cuts both sides. The edges may come in
    /// either order; each is kept within 20..=20 000 Hz.
    BandPass { low_hz: f32, high_hz: f32 },
}

impl BusFilter {
    /// The corner of a single-edge filter, kept within 20..=20 000 Hz (a
    /// band-pass reads its lower edge; NaN reads the end where the filter
    /// does nothing you'd hear: 20 kHz for a low-pass, 20 Hz otherwise).
    pub fn cutoff(&self) -> f32 {
        match *self {
            BusFilter::LowPass { cutoff_hz } => Self::edge(cutoff_hz, 20_000.0),
            BusFilter::HighPass { cutoff_hz } => Self::edge(cutoff_hz, 20.0),
            BusFilter::BandPass { low_hz, high_hz } => {
                let (low, high) = (Self::edge(low_hz, 20.0), Self::edge(high_hz, 20_000.0));
                low.min(high)
            }
        }
    }

    /// Where the high-pass stage cuts (below it), `None` without one.
    pub fn high_pass_hz(&self) -> Option<f32> {
        match *self {
            BusFilter::LowPass { .. } => None,
            BusFilter::HighPass { .. } => Some(self.cutoff()),
            BusFilter::BandPass { .. } => Some(self.cutoff()),
        }
    }

    /// Where the low-pass stage cuts (above it), `None` without one.
    pub fn low_pass_hz(&self) -> Option<f32> {
        match *self {
            BusFilter::LowPass { .. } => Some(self.cutoff()),
            BusFilter::HighPass { .. } => None,
            BusFilter::BandPass { low_hz, high_hz } => {
                let (low, high) = (Self::edge(low_hz, 20.0), Self::edge(high_hz, 20_000.0));
                Some(low.max(high))
            }
        }
    }

    /// `hz` within the audible range; NaN reads `open`.
    fn edge(hz: f32, open: f32) -> f32 {
        if hz.is_nan() {
            open
        } else {
            hz.clamp(20.0, 20_000.0)
        }
    }
}

/// Most layers [`Audio::play_music_layers`] plays together.
pub const MAX_MUSIC_LAYERS: usize = 4;

/// What a backend's audio does beyond the basics ([`Audio::audio_features`]):
/// a game asks before it leans on one, and a test knows what to expect.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AudioFeatures {
    /// [`SoundParams::pitch`] and [`Audio::set_voice_pitch`] change the rate.
    pub pitch: bool,
    /// The pitch range the backend plays ([`AudioFeatures::clamp_pitch`]):
    /// [`PITCH_MIN`]..=[`PITCH_MAX`] on every target, wider on the PC and the
    /// Web ([`PITCH_WIDE_MIN`]..=[`PITCH_WIDE_MAX`]).
    pub pitch_min: f32,
    pub pitch_max: f32,
    /// [`Audio::pause_music`] / [`Audio::resume_music`] hold the track where
    /// it is.
    pub music_pause: bool,
    /// [`Audio::music_position`] reports the track's time.
    pub music_position: bool,
    /// [`Audio::crossfade_music`] and [`Audio::crossfade_music_layers`] fade
    /// (else they cut to the new music).
    pub crossfade: bool,
    /// Tracks [`Audio::play_music_layers`] plays together (1: the first
    /// only).
    pub music_layers: u8,
    /// [`Audio::set_music_pan`] places the music in the stereo field.
    pub music_pan: bool,
    /// A stereo music track or stinger plays both its channels (ADR 0074);
    /// else the bake averaged it to mono.
    pub stereo_music: bool,
    /// [`Audio::set_music_width`] narrows a stereo track.
    pub music_width: bool,
    /// [`Audio::play_music_voice`] plays a music asset as a voice.
    pub music_voice: bool,
    /// [`Audio::set_bus_filter`] runs [`BusFilter::LowPass`].
    pub bus_filter: bool,
    /// [`Audio::set_bus_filter`] also runs [`BusFilter::HighPass`] and
    /// [`BusFilter::BandPass`] (needs `bus_filter`).
    pub bus_filter_high_pass: bool,
    /// [`Audio::pause_bus`] holds what plays on a bus where it is.
    pub bus_pause: bool,
    /// [`Audio::voice_position`] and [`Audio::set_voice_position`].
    pub voice_position: bool,
    /// [`Audio::audio_clock`] reads, and [`Audio::schedule_voice`] and
    /// [`Audio::schedule_music_layers`] start on its samples (else at once).
    pub schedule: bool,
}

impl AudioFeatures {
    pub const NONE: AudioFeatures = AudioFeatures {
        pitch: false,
        pitch_min: PITCH_MIN,
        pitch_max: PITCH_MAX,
        music_pause: false,
        music_position: false,
        crossfade: false,
        music_layers: 1,
        music_pan: false,
        stereo_music: false,
        music_width: false,
        music_voice: false,
        bus_filter: false,
        bus_filter_high_pass: false,
        bus_pause: false,
        voice_position: false,
        schedule: false,
    };
    /// The PC's and the Web's.
    pub const ALL: AudioFeatures = AudioFeatures {
        pitch: true,
        pitch_min: PITCH_WIDE_MIN,
        pitch_max: PITCH_WIDE_MAX,
        music_pause: true,
        music_position: true,
        crossfade: true,
        music_layers: MAX_MUSIC_LAYERS as u8,
        music_pan: true,
        stereo_music: true,
        music_width: true,
        music_voice: true,
        bus_filter: true,
        bus_filter_high_pass: true,
        bus_pause: true,
        voice_position: true,
        schedule: true,
    };

    /// `pitch` within what this backend plays (NaN plays at 1).
    pub fn clamp_pitch(&self, pitch: f32) -> f32 {
        clamp_pitch_within(pitch, self.pitch_min, self.pitch_max)
    }

    /// The backend runs `filter`.
    pub fn filters(&self, filter: &BusFilter) -> bool {
        match filter {
            BusFilter::LowPass { .. } => self.bus_filter,
            _ => self.bus_filter && self.bus_filter_high_pass,
        }
    }
}

pub trait Audio {
    /// Fire-and-forget playback of a sound effect.
    fn play_sound(&mut self, sound: SoundId);

    /// Start a music track, replacing the current one.
    fn play_music(&mut self, music: MusicId, looped: bool);

    fn stop_music(&mut self);

    /// Master volume, 0.0..=1.0.
    fn set_master_volume(&mut self, volume: f32);

    /// Fire-and-forget with volume and pan (positional one-shots).
    fn play_sound_with(&mut self, sound: SoundId, params: &SoundParams) {
        let _ = params;
        self.play_sound(sound);
    }

    /// Start a sound you can steer; `looped` repeats it (on the N64 the
    /// loop lives in the baked file: declare `loop = true` on the sound in
    /// the manifest). `None` when no voice is free or the sound is unknown.
    fn play_voice(
        &mut self,
        sound: SoundId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        let _ = (sound, params, looped);
        None
    }

    /// The mixer's clock in seconds: how much sound this backend has made,
    /// to the sample. It stands still while no sound is made (a lost device,
    /// a page before its first click). What it says now is heard a device
    /// buffer later. `None` where [`AudioFeatures::schedule`] is false: the
    /// consoles, and a PC that has no output device at all.
    fn audio_clock(&self) -> Option<f64> {
        None
    }

    /// [`Audio::play_voice`] at `at` on [`Audio::audio_clock`]: two sounds
    /// given the same time start on the same sample, whatever frame each was
    /// asked for in. A time that has passed (or NaN) is now; an infinite one
    /// is refused (`None`). The voice counts as playing, at position 0, from
    /// the call. The default plays at once.
    fn schedule_voice(
        &mut self,
        sound: SoundId,
        params: &SoundParams,
        looped: bool,
        at: f64,
    ) -> Option<VoiceId> {
        let _ = at;
        self.play_voice(sound, params, looped)
    }

    fn set_voice(&mut self, voice: VoiceId, params: &SoundParams) {
        let _ = (voice, params);
    }

    fn stop_voice(&mut self, voice: VoiceId) {
        let _ = voice;
    }

    /// Is the voice still playing (false once a one-shot ended or after
    /// `stop_voice`)?
    fn voice_playing(&self, voice: VoiceId) -> bool {
        let _ = voice;
        false
    }

    /// Seconds into the voice's sound: the sound's own time, so a voice at
    /// pitch 2 passes two of them a second, and a loop starts again at 0.
    /// `None` once it ended, and where [`AudioFeatures::voice_position`] is
    /// false. `f64`: a sample is still a sample hours in.
    fn voice_position(&self, voice: VoiceId) -> Option<f64> {
        let _ = voice;
        None
    }

    /// Go to `seconds` of the voice's sound (the nearest sample). A loop
    /// wraps; a one-shot past its end is over. The sound jumps there: fade
    /// the voice down first where that would click. False when the voice
    /// isn't playing, `seconds` is infinite or the backend can't.
    fn set_voice_position(&mut self, voice: VoiceId, seconds: f64) -> bool {
        let _ = (voice, seconds);
        false
    }

    /// [`Audio::play_voice`] of a music asset: a stereo stinger at a volume of
    /// the game's, which ducks nothing by itself (a [`DuckRule`] of its bus
    /// still applies). It plays on the bus it was baked for unless `params`
    /// names one, and it is a voice like any other: `set_voice`, `stop_voice`,
    /// `pause_bus` and the rest steer it, the music's own controls
    /// (`pause_music`, `stop_music`, the pan and the width) don't. A pan is a
    /// balance on a stereo asset, and one that streams ignores the pitch.
    /// `None` when no voice is free, the asset is unknown, or
    /// [`AudioFeatures::music_voice`] is false: nothing plays there, and a
    /// game falls back to [`Audio::play_stinger`].
    fn play_music_voice(
        &mut self,
        music: MusicId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        let _ = (music, params, looped);
        None
    }

    /// Play `music` once over the current track; the track ducks while the
    /// stinger plays and restores itself after ([`Audio::play_music_voice`]
    /// has a volume and no duck).
    fn play_stinger(&mut self, music: MusicId) {
        let _ = music;
    }

    fn stinger_playing(&self) -> bool {
        false
    }

    /// Music volume, 0.0..=1.0 (stingers duck relative to it). The same as
    /// `set_bus_volume(Bus::Music, ..)` on a backend with buses.
    fn set_music_volume(&mut self, volume: f32) {
        let _ = volume;
    }

    /// A bus's volume, 0.0..=1.0. The default maps the master and the music
    /// onto the original two volumes and ignores the rest.
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        match bus {
            Bus::Master => self.set_master_volume(volume),
            Bus::Music => self.set_music_volume(volume),
            _ => {}
        }
    }

    fn bus_volume(&self, bus: Bus) -> f32 {
        let _ = bus;
        1.0
    }

    fn set_bus_muted(&mut self, bus: Bus, muted: bool) {
        let _ = (bus, muted);
    }

    fn bus_muted(&self, bus: Bus) -> bool {
        let _ = bus;
        false
    }

    /// Add or replace a duck rule (see [`DuckRule`]; level 1 removes it).
    fn set_duck(&mut self, rule: DuckRule) {
        let _ = rule;
    }

    fn clear_ducks(&mut self) {}

    /// Current ducking gain of `bus` (1 = none): what the duck rules apply
    /// right now, for tests and meters.
    fn bus_duck(&self, bus: Bus) -> f32 {
        let _ = bus;
        1.0
    }

    /// Memory, streams and underruns (see [`AudioStats`]).
    fn audio_stats(&self) -> AudioStats {
        AudioStats::default()
    }

    /// What this backend does of the calls below ([`AudioFeatures`]).
    fn audio_features(&self) -> AudioFeatures {
        AudioFeatures::NONE
    }

    /// A voice's pitch alone ([`SoundParams::pitch`]), keeping its volume
    /// and pan.
    fn set_voice_pitch(&mut self, voice: VoiceId, pitch: f32) {
        let _ = (voice, pitch);
    }

    /// Hold the music (every layer) where it is; [`Audio::resume_music`]
    /// goes on from there. A stinger plays on.
    fn pause_music(&mut self) {}

    fn resume_music(&mut self) {}

    fn music_paused(&self) -> bool {
        false
    }

    /// Seconds into the music (the first layer; within the track: a loop
    /// starts again at 0). `None` with no music or where a backend can't
    /// tell.
    fn music_position(&self) -> Option<f32> {
        None
    }

    /// Fade the music out over `fade_ms` while `music` fades in; with
    /// `sync`, `music` starts at the old track's position (versions of the
    /// same piece: a calmer mix, the last lap's). The default cuts.
    fn crossfade_music(&mut self, music: MusicId, looped: bool, fade_ms: u32, sync: bool) {
        let _ = (fade_ms, sync);
        self.play_music(music, looped);
    }

    /// Start up to [`MAX_MUSIC_LAYERS`] tracks together, sample-aligned,
    /// replacing the music: stems of one piece. Layer 0 plays at full gain,
    /// the others silent until [`Audio::set_music_layer`] brings them in.
    /// Where [`AudioFeatures::music_layers`] is 1, the first plays alone.
    fn play_music_layers(&mut self, layers: &[MusicId], looped: bool) {
        if let Some(&first) = layers.first() {
            self.play_music(first, looped);
        }
    }

    /// [`Audio::play_music_layers`] without the cut: the set that plays fades
    /// out over `fade_ms`, each layer from the gain it had, while the new
    /// set's layer 0 fades in. With nothing playing (or the music paused)
    /// layer 0 starts at full gain. The default cuts.
    fn crossfade_music_layers(&mut self, layers: &[MusicId], looped: bool, fade_ms: u32) {
        let _ = fade_ms;
        self.play_music_layers(layers, looped);
    }

    /// [`Audio::play_music_layers`] at `at` on [`Audio::audio_clock`]: the set
    /// that plays goes on until that sample and the new one starts on it.
    /// From the call on, the music's controls are the new set's. One change
    /// waits at a time: another change, scheduled or not, replaces the one
    /// that waits, and the music goes on until the new one's time. The default
    /// changes at once.
    fn schedule_music_layers(&mut self, layers: &[MusicId], looped: bool, at: f64) {
        self.schedule_music_crossfade(layers, looped, at, 0, false);
    }

    /// [`Audio::schedule_music_layers`] fading over `fade_ms` from `at` on;
    /// with `sync` the new set starts where the old one will be then, taken at
    /// the call. An infinite `at` is refused: nothing changes. The default
    /// changes at once.
    fn schedule_music_crossfade(
        &mut self,
        layers: &[MusicId],
        looped: bool,
        at: f64,
        fade_ms: u32,
        sync: bool,
    ) {
        let _ = (at, sync);
        self.crossfade_music_layers(layers, looped, fade_ms);
    }

    /// Call off the scheduled music change that still waits for its time: the
    /// music that plays goes on, and its controls are its own again (paused
    /// music stays paused until it is let go). Without one, nothing.
    fn cancel_music_change(&mut self) {}

    /// Ramp layer `layer`'s gain (0..=1) over `fade_ms`.
    fn set_music_layer(&mut self, layer: usize, gain: f32, fade_ms: u32) {
        let _ = (layer, gain, fade_ms);
    }

    /// Layer `layer`'s gain now (mid-ramp included); `None` without it.
    fn music_layer(&self, layer: usize) -> Option<f32> {
        let _ = layer;
        None
    }

    /// Place the music in the stereo field (-1 left, 0 center, 1 right; kept
    /// within that): a track that comes from an object in the scene. Every
    /// layer and a crossfade's tracks follow it, and a track started later
    /// starts there. A stinger stays centered. Where
    /// [`AudioFeatures::music_pan`] is false it does nothing.
    fn set_music_pan(&mut self, pan: f32) {
        let _ = pan;
    }

    /// The pan [`Audio::set_music_pan`] set (0 where the backend has none).
    fn music_pan(&self) -> f32 {
        0.0
    }

    /// How far apart a stereo track's sides are: 1 (the default) plays the
    /// file, 0 its average on both sides, between them the difference of the
    /// two is turned down by as much. Kept within 0..=1 (NaN reads 1). It
    /// glides there, comes before the pan, and like the pan holds for every
    /// layer, a crossfade's tracks and what starts later. A mono track and a
    /// stinger don't change. Where [`AudioFeatures::music_width`] is false
    /// (the consoles, whose music is mono) it does nothing.
    fn set_music_width(&mut self, width: f32) {
        let _ = width;
    }

    /// The width [`Audio::set_music_width`] set (1 where the backend has
    /// none).
    fn music_width(&self) -> f32 {
        1.0
    }

    /// Hold everything on `bus` where it is: one-shots, voices and loops stop
    /// advancing (a stream's decoder waits too), and
    /// [`Audio::resume_bus`] goes on from the same sample. `Bus::Master`
    /// holds every bus. A pause menu: gameplay sounds freeze while the UI's
    /// bus and the music keep playing. A sound started on a held bus starts
    /// held. [`Audio::voice_playing`] stays true for a held voice. Separate
    /// from [`Audio::pause_music`], and a bus that is paused sounds nothing,
    /// so it doesn't duck the others. Where [`AudioFeatures::bus_pause`] is
    /// false it does nothing.
    fn pause_bus(&mut self, bus: Bus) {
        let _ = bus;
    }

    fn resume_bus(&mut self, bus: Bus) {
        let _ = bus;
    }

    /// `bus` itself was paused ([`Audio::pause_bus`]; not counting the
    /// master's pause).
    fn bus_paused(&self, bus: Bus) -> bool {
        let _ = bus;
        false
    }

    /// Filter everything on `bus` (`None` takes the filter off: the bus
    /// sounds as before, sample for sample). One filter per bus; setting
    /// another retunes or replaces it without a click. A backend that can't
    /// run the kind ([`AudioFeatures::filters`]) ignores the call and reads
    /// back `None`.
    fn set_bus_filter(&mut self, bus: Bus, filter: Option<BusFilter>) {
        let _ = (bus, filter);
    }

    fn bus_filter(&self, bus: Bus) -> Option<BusFilter> {
        let _ = bus;
        None
    }
}

/// Who hears positional sounds: usually the camera.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Listener {
    pub pos: Vec3,
    /// Unit vector pointing to the listener's right.
    pub right: Vec3,
}

impl Listener {
    /// The camera's eye, its right as seen on screen.
    pub fn from_camera(camera: &Camera3) -> Self {
        // The view matrix's right row: up x forward, as Mat34::look_at
        // makes it (a rolled camera hears its right as it sees it).
        let r = camera.view().m[0];
        let right = Vec3::new(r[0], r[1], r[2]);
        Listener {
            pos: camera.eye,
            right,
        }
    }
}

/// Volume and pan of a sound at `source` heard by `listener`: full volume
/// up close, fading (quadratically, like real falloff but reaching 0) to
/// silence at `radius`; pan from the source's side (kept within ±0.85 so
/// nothing is fully one-eared).
pub fn spatialize(listener: &Listener, source: Vec3, radius: f32, volume: f32) -> SoundParams {
    let d = source - listener.pos;
    let dist_sq = d.dot(d);
    let r = radius.max(1e-3);
    if dist_sq >= r * r {
        return SoundParams {
            volume: 0.0,
            ..SoundParams::DEFAULT
        };
    }
    let dist = crate::math3d::sqrt(dist_sq);
    let t = 1.0 - dist / r;
    let pan = if dist > 1e-3 {
        (d.dot(listener.right) / dist).clamp(-1.0, 1.0) * 0.85
    } else {
        0.0
    };
    SoundParams {
        volume: volume * t * t,
        pan,
        ..SoundParams::DEFAULT
    }
}

/// A positional sound source (scene `sound` components): a looping sound
/// heard within `radius` world units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SoundSource {
    pub sound: SoundId,
    pub radius: f32,
    pub volume: f32,
}

/// Keeps up to `N` looping voices for the sound sources nearest the
/// listener — start when one comes in range, steer while audible, stop
/// when it leaves. No allocation; call [`Ambience::update`] once a frame.
pub struct Ambience<const N: usize> {
    /// (source key, voice) per active slot.
    slots: [Option<(u32, VoiceId)>; N],
}

impl<const N: usize> Default for Ambience<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Ambience<N> {
    pub const fn new() -> Self {
        Ambience { slots: [None; N] }
    }

    /// Voices currently playing.
    pub fn active(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// `sources`: (stable key — e.g. the node index — world position,
    /// source). Sources out of range are stopped; in-range ones get a voice
    /// (while slots last) with spatialized params.
    pub fn update(
        &mut self,
        audio: &mut dyn Audio,
        listener: &Listener,
        sources: impl IntoIterator<Item = (u32, Vec3, SoundSource)>,
    ) {
        let mut seen = [false; N];
        for (key, pos, src) in sources {
            let params = spatialize(listener, pos, src.radius, src.volume);
            let slot = self
                .slots
                .iter()
                .position(|s| s.is_some_and(|(k, _)| k == key));
            if params.volume <= 0.0 {
                if let Some((_, v)) = slot.and_then(|i| self.slots[i].take()) {
                    audio.stop_voice(v);
                }
                continue;
            }
            match slot {
                Some(i) => {
                    let (_, v) = self.slots[i].expect("occupied");
                    audio.set_voice(v, &params);
                    seen[i] = true;
                }
                None => {
                    let Some(i) = self.slots.iter().position(Option::is_none) else {
                        continue; // all voices busy: the farthest stay silent
                    };
                    if let Some(v) = audio.play_voice(src.sound, &params, true) {
                        self.slots[i] = Some((key, v));
                        seen[i] = true;
                    }
                }
            }
        }
        // Sources that vanished (despawned) stop too.
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if !seen[i]
                && let Some((_, v)) = slot.take()
            {
                audio.stop_voice(v);
            }
        }
    }

    /// Stop everything (scene change).
    pub fn stop_all(&mut self, audio: &mut dyn Audio) {
        for slot in &mut self.slots {
            if let Some((_, v)) = slot.take() {
                audio.stop_voice(v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_falloff_and_pan() {
        let cam = Camera3 {
            eye: Vec3::ZERO,
            target: Vec3::new(0.0, 0.0, 1.0),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let l = Listener::from_camera(&cam);
        assert!((l.right.x - 1.0).abs() < 1e-5, "looking +Z, right is +X");
        let near = spatialize(&l, Vec3::new(0.0, 0.0, 1.0), 10.0, 1.0);
        let far = spatialize(&l, Vec3::new(0.0, 0.0, 8.0), 10.0, 1.0);
        assert!(near.volume > far.volume && far.volume > 0.0);
        assert_eq!(
            spatialize(&l, Vec3::new(0.0, 0.0, 12.0), 10.0, 1.0).volume,
            0.0
        );
        let right = spatialize(&l, Vec3::new(3.0, 0.0, 0.0), 10.0, 1.0);
        assert!(right.pan > 0.8);
        let (gl, gr) = right.gains();
        assert!(gr > gl);
        assert_eq!(SoundParams::DEFAULT.gains(), (1.0, 1.0));
    }

    /// Records voice traffic.
    #[derive(Default)]
    struct Recorder {
        next: u32,
        playing: std::vec::Vec<(u32, f32)>,
        stopped: u32,
    }

    impl Audio for Recorder {
        fn play_sound(&mut self, _: SoundId) {}
        fn play_music(&mut self, _: MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
        fn play_voice(&mut self, _: SoundId, p: &SoundParams, _: bool) -> Option<VoiceId> {
            self.next += 1;
            self.playing.push((self.next, p.volume));
            Some(VoiceId(self.next))
        }
        fn set_voice(&mut self, v: VoiceId, p: &SoundParams) {
            for e in &mut self.playing {
                if e.0 == v.0 {
                    e.1 = p.volume;
                }
            }
        }
        fn stop_voice(&mut self, v: VoiceId) {
            self.playing.retain(|e| e.0 != v.0);
            self.stopped += 1;
        }
    }

    #[test]
    fn bus_gain_is_master_times_bus_times_duck() {
        let mut m = BusMixer::new();
        assert_eq!(m.gains(), [1.0; Bus::COUNT]);
        m.set_volume(Bus::Master, 0.5);
        m.set_volume(Bus::Music, 0.8);
        assert!((m.gain(Bus::Music) - 0.4).abs() < 1e-6);
        assert_eq!(m.gain(Bus::Master), 0.5);
        assert_eq!(m.gain(Bus::Sfx), 0.5);
        m.set_muted(Bus::Music, true);
        assert_eq!(m.gain(Bus::Music), 0.0);
        assert_eq!(m.gain(Bus::Sfx), 0.5, "a mute is per bus");
        m.set_muted(Bus::Master, true);
        assert_eq!(m.gains(), [0.0; Bus::COUNT], "the master mutes all");
        m.set_volume(Bus::Ui, 7.0);
        assert_eq!(m.volume(Bus::Ui), 1.0, "volumes clamp");
    }

    #[test]
    fn ducking_ramps_down_and_back() {
        let mut m = BusMixer::new();
        assert!(m.set_duck(DuckRule::new(Bus::Voice, Bus::Music, 0.4, 150, 300)));
        let voice = {
            let mut s = BusSet::EMPTY;
            s.insert(Bus::Voice);
            s
        };
        // 75 ms in: halfway down (1 → 0.4 over 150 ms).
        m.update(0.075, voice);
        assert!(
            (m.duck(Bus::Music) - 0.7).abs() < 1e-5,
            "{}",
            m.duck(Bus::Music)
        );
        assert_eq!(m.duck(Bus::Sfx), 1.0, "only the target ducks");
        m.update(1.0, voice);
        assert!(
            (m.gain(Bus::Music) - 0.4).abs() < 1e-6,
            "holds at the level"
        );
        // Voice ends: back up over 300 ms.
        m.update(0.15, BusSet::EMPTY);
        assert!((m.duck(Bus::Music) - 0.7).abs() < 1e-5);
        m.update(0.2, BusSet::EMPTY);
        assert_eq!(m.duck(Bus::Music), 1.0);
        // Instant rules and the deeper of two ducks.
        assert!(m.set_duck(DuckRule::new(Bus::Ui, Bus::Music, 0.2, 0, 0)));
        let mut both = voice;
        both.insert(Bus::Ui);
        m.update(0.001, both);
        assert!((m.duck(Bus::Music) - 0.2).abs() < 1e-6, "the deeper wins");
        // Level 1 removes a rule; invalid rules are refused.
        assert!(m.set_duck(DuckRule::new(Bus::Ui, Bus::Music, 1.0, 0, 0)));
        assert_eq!(m.ducks().count(), 1);
        assert!(!m.set_duck(DuckRule::new(Bus::Music, Bus::Music, 0.5, 0, 0)));
        assert!(!m.set_duck(DuckRule::new(Bus::Master, Bus::Music, 0.5, 0, 0)));
        assert!(!m.set_duck(DuckRule::new(Bus::Voice, Bus::Master, 0.5, 0, 0)));
        m.clear_ducks();
        assert_eq!(m.duck(Bus::Music), 1.0);
    }

    #[test]
    fn duck_table_fills_and_replaces_in_place() {
        let mut m = BusMixer::new();
        let pairs = [
            (Bus::Voice, Bus::Music),
            (Bus::Voice, Bus::Sfx),
            (Bus::Voice, Bus::Ambience),
            (Bus::Voice, Bus::Ui),
            (Bus::Ui, Bus::Music),
            (Bus::Ui, Bus::Sfx),
            (Bus::Ui, Bus::Ambience),
            (Bus::Sfx, Bus::Ambience),
        ];
        for (t, g) in pairs {
            assert!(m.set_duck(DuckRule::new(t, g, 0.5, 10, 10)));
        }
        assert!(
            !m.set_duck(DuckRule::new(Bus::Sfx, Bus::Music, 0.5, 10, 10)),
            "full"
        );
        assert!(
            m.set_duck(DuckRule::new(Bus::Voice, Bus::Music, 0.3, 10, 10)),
            "replace"
        );
        assert_eq!(m.ducks().count(), MAX_DUCK_RULES);
        assert_eq!(m.ducks().next().unwrap().level, 0.3);
    }

    #[test]
    fn settings_pack_into_four_bytes() {
        let mut s = BusSettings {
            volumes: [1.0, 0.8, 0.0, 0.4, 1.0 / 15.0, 0.5],
            ..BusSettings::default()
        };
        s.muted.insert(Bus::Ambience);
        let back = BusSettings::from_bytes(s.to_bytes());
        for (a, b) in s.volumes.iter().zip(back.volumes) {
            assert!((a - b).abs() <= 0.5 / 15.0 + 1e-6, "{a} vs {b}");
        }
        assert_eq!(back.muted, s.muted);
        assert_eq!(
            BusSettings::unpack(BusSettings::default().pack()),
            BusSettings::default()
        );
        assert_eq!(BusSettings::default().pack(), 0x00FF_FFFF);
    }

    #[test]
    fn mixer_config_round_trips_and_rejects_damage() {
        let mut cfg = MixerConfig::default();
        cfg.volumes[Bus::Music.index()] = 0.8;
        cfg.ducks[0] = Some(DuckRule::new(Bus::Voice, Bus::Music, 0.4, 150, 300));
        cfg.ducks[1] = Some(DuckRule::new(Bus::Ui, Bus::Ambience, 0.25, 0, 50));
        let mut buf = [0u8; 64];
        let n = cfg.encode(&mut buf);
        assert_eq!(n, cfg.encoded_len());
        assert_eq!(n, 8 + 12 + 16);
        assert_eq!(MixerConfig::parse(&buf[..n]).unwrap(), cfg);
        assert!(MixerConfig::parse(&buf[..n - 1]).is_err(), "length");
        let mut bad = buf;
        bad[0] = b'X';
        assert!(MixerConfig::parse(&bad[..n]).is_err(), "magic");
        let mut bad = buf;
        bad[4] = 2;
        assert!(MixerConfig::parse(&bad[..n]).is_err(), "version");
        let mut bad = buf;
        bad[8 + 12] = 9;
        assert!(MixerConfig::parse(&bad[..n]).is_err(), "bus index");
    }

    #[test]
    fn sound_blobs_round_trip_and_reject_damage() {
        let payload = [1u8, 0, 2, 0, 3, 0];
        let blob = SoundBlob {
            codec: SoundCodec::Pcm16,
            bus: Bus::Ambience,
            looped: true,
            stream: false,
            channels: 1,
            sample_rate: 22050,
            frames: 3,
            payload: &payload,
        };
        let mut bytes = blob.header().to_vec();
        bytes.extend_from_slice(&payload);
        assert_eq!(SoundBlob::parse(&bytes).unwrap(), blob);
        let mut v = bytes.clone();
        v[12] = 4;
        assert!(SoundBlob::parse(&v).is_err(), "frames vs PCM length");
        let mut v = bytes.clone();
        v[4] = 7;
        assert!(SoundBlob::parse(&v).is_err(), "codec");
        assert!(
            SoundBlob::parse(&bytes[..bytes.len() - 1]).is_err(),
            "payload"
        );
        let ogg = SoundBlob {
            codec: SoundCodec::Vorbis,
            stream: true,
            looped: false,
            frames: 1000,
            ..blob
        };
        let mut bytes = ogg.header().to_vec();
        bytes.extend_from_slice(&payload);
        let back = SoundBlob::parse(&bytes).unwrap();
        assert!(back.stream && !back.looped && back.codec == SoundCodec::Vorbis);

        // Two channels (ADR 0074): frames count per channel. A mono header's
        // bytes are what they were.
        assert_eq!(blob.header()[7], 1);
        let two = [1u8, 0, 2, 0, 3, 0, 4, 0];
        let blob = SoundBlob {
            channels: 2,
            frames: 2,
            payload: &two,
            ..blob
        };
        let mut bytes = blob.header().to_vec();
        bytes.extend_from_slice(&two);
        assert_eq!(SoundBlob::parse(&bytes).unwrap(), blob);
        for channels in [0, 1, 3, 255] {
            let mut v = bytes.clone();
            v[7] = channels;
            assert!(SoundBlob::parse(&v).is_err(), "{channels} channels");
        }
        // A frame count whose size wraps 32 bits is refused, not multiplied.
        let mut v = bytes.clone();
        v[12..16].copy_from_slice(&0x4000_0002u32.to_le_bytes());
        assert!(SoundBlob::parse(&v).is_err(), "frames past the payload");
    }

    #[test]
    fn bus_labels_round_trip() {
        for b in Bus::ALL {
            assert_eq!(Bus::from_label(b.label()), Some(b));
            assert_eq!(Bus::from_index(b.index()), Some(b));
        }
        assert_eq!(Bus::from_label("drums"), None);
        assert_eq!(Bus::from_index(Bus::COUNT), None);
        assert_eq!(SoundParams::DEFAULT.on(Bus::Ui).bus, Some(Bus::Ui));
    }

    #[test]
    fn ambience_starts_steers_and_stops_voices() {
        let mut a = Recorder::default();
        let mut amb: Ambience<2> = Ambience::new();
        let src = SoundSource {
            sound: SoundId(1),
            radius: 10.0,
            volume: 1.0,
        };
        let mut l = Listener {
            pos: Vec3::ZERO,
            right: Vec3::new(1.0, 0.0, 0.0),
        };
        let sources = |x: f32| {
            [
                (0u32, Vec3::new(x, 0.0, 0.0), src),
                (1u32, Vec3::new(-x, 0.0, 0.0), src),
                (2u32, Vec3::new(0.0, 0.0, x), src),
            ]
        };
        amb.update(&mut a, &l, sources(2.0));
        assert_eq!(amb.active(), 2, "capacity bounds the voices");
        let v0 = a.playing[0].1;
        l.pos = Vec3::new(1.0, 0.0, 0.0);
        amb.update(&mut a, &l, sources(2.0));
        assert!(a.playing[0].1 > v0, "closer -> louder");
        l.pos = Vec3::new(100.0, 0.0, 0.0);
        amb.update(&mut a, &l, sources(2.0));
        assert_eq!(amb.active(), 0, "out of range -> stopped");
        assert_eq!(a.stopped, 2);
    }
}
