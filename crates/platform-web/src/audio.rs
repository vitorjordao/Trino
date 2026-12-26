//! [`trino_core::Audio`] on Web Audio (issues #47, #53).
//!
//! Every playback is a source → gain → stereo panner → its **bus** gain →
//! master gain → speakers; the browser mixes. The bus and master gains are
//! [`trino_core::BusMixer`]'s arithmetic (volumes, mutes, duck ramps),
//! advanced once per frame by [`WebAudio::poll`] with the frame's real
//! time, like the consoles. Music ducks to [`DUCK`] of its level while a
//! stinger plays, like the PC mixer.
//!
//! **Baked sounds** come as `TSN2` blobs ([`WebAudio::upload_sound_blob`]):
//! Ogg Vorbis (the Web default) or PCM16, decoded by lewton in the wasm
//! module ([`crate::sound`]) — the PC's decoder, so both play the same
//! samples. Sound effects are decoded once at load into an `AudioBuffer`
//! (the browser resamples to the device). Anything baked `stream` (music by
//! default) keeps only its encoded bytes and is decoded as it plays: each
//! frame tops up chunks of [`CHUNK_FRAMES`] samples, each its own
//! `AudioBufferSourceNode` started at the exact time the previous one ends
//! (sub-sample accurate, so chunk joins and loop seams are seamless), never
//! more than [`LOOKAHEAD`] seconds ahead — memory stays at about a second
//! of decoded audio however long the track. A chunk that would start in
//! the past (the page stalled longer than the lookahead) counts as an
//! underrun and starts now.
//!
//! *Why not an `AudioWorklet`:* a worklet would decode on the audio thread
//! and survive a stalled main thread, but it needs the decoder in a second
//! wasm instance inside `AudioWorkletGlobalScope` and a shared ring
//! (`SharedArrayBuffer`): far more machinery for what a one-second
//! lookahead already covers in a page that draws every frame. A hidden tab
//! (no animation frames) runs out after the lookahead and resumes with an
//! underrun counted.
//!
//! **Stereo tracks** (ADR 0074): a two-channel music track or stinger goes
//! source → gain → a channel splitter → a gain per side → a merger → its bus
//! ([`Place::Balance`]) instead of through the panner, whose stereo rule adds
//! the side it turns down into the other. Two more gains, 0 at width 1, carry
//! each side into the other for [`Audio::set_music_width`].
//!
//! **Autoplay:** every browser (Safari strictest) creates the context
//! suspended until the user interacts with the page. Playback requests
//! before that are scheduled and play once [`WebAudio::unlock`] resumes it
//! — the runtime calls it on the first click, key or touch, and shows a
//! banner until the context runs. A refused `resume()` is logged, never an
//! unhandled rejection. While suspended the context's clock stands still:
//! streams fill their lookahead and wait.
//!
//! **Pitch, music control, bus filters** (Bongo-Kart #175, #177): a sound's
//! pitch is its source's `playbackRate` (streamed sounds ignore it, as on
//! the PC). A music track gets a level gain ahead of its volume: layers and
//! crossfades ramp it on the context's clock (`linearRampToValueAtTime`),
//! and the backend keeps the same ramp to answer [`Audio::music_layer`].
//! Pausing stops the sources but keeps what they play: a buffer's
//! `AudioBuffer` and position, a stream's scheduled chunks (their buffers
//! and how much of the first had played), so resuming schedules them again
//! and nothing is decoded twice. All the layers resume at one context time,
//! in step. A synced crossfade starts the new track where the old one is: a
//! buffer at that offset, a stream after a decoder seek. A bus filter is a
//! `BiquadFilterNode` spliced between the bus gain and the master (or after
//! the master), and taken out again for `None`.
//!
//! **No Web Audio** (some embedded WebKit builds): the backend runs silent,
//! like the PC without an output device, and keeps the API's meaning —
//! voices, stingers and their ends follow the page's clock — so a game and
//! the self-test behave the same.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use trino_core::{
    Audio, AudioFeatures, AudioStats, Bus, BusFilter, BusMixer, BusSet, BusSettings, DuckRule,
    MAX_MUSIC_LAYERS, MusicId, SoundBlob, SoundCodec, SoundId, SoundParams, VoiceId,
};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioNode, AudioParam,
    BaseAudioContext, BiquadFilterNode, BiquadFilterType, ChannelMergerNode, GainNode,
    StereoPannerNode,
};

use crate::sound::{self, StreamDecoder};

/// Music level while a stinger plays (the PC mixer's `DUCK`).
pub const DUCK: f32 = 0.3;
/// Most playbacks at once (the PC's voice pool).
const MAX_VOICES: usize = 24;
/// Seconds of a stream kept scheduled ahead of the output.
pub const LOOKAHEAD: f64 = 1.0;
/// Source samples per scheduled stream chunk (~0.19 s at 44.1 kHz).
pub const CHUNK_FRAMES: usize = 8192;
/// A stream's first chunk starts this far ahead of now (seconds), so the
/// browser has it before it is due.
const START_DELAY: f64 = 0.03;
/// Bus gains glide to new values with this time constant (seconds): no
/// zipper noise from per-frame duck steps.
const GAIN_GLIDE: f64 = 0.01;
/// A `BiquadFilterNode`'s resonance in dB for a Butterworth response (Q =
/// 1/√2): for the low-pass and the high-pass it is a gain in dB, not a Q.
const BUTTERWORTH_Q_DB: f32 = -3.010_3;
/// Seconds after a filter goes off that its nodes leave the graph: the
/// stages have glided open by then (15 time constants).
const FILTER_OPEN_AFTER: f64 = 15.0 * GAIN_GLIDE;

/// A loaded sound or track.
struct Clip {
    bus: Bus,
    rate: u32,
    /// 1, or 2 (a stereo track).
    channels: usize,
    /// Samples per channel.
    frames: usize,
    data: ClipData,
}

enum ClipData {
    /// Decoded at load (none when running silent).
    Buffer(Option<AudioBuffer>),
    /// Kept encoded; decoded as it plays.
    Stream { codec: SoundCodec, bytes: Rc<[u8]> },
}

impl Clip {
    fn seconds(&self) -> f64 {
        self.frames as f64 / self.rate.max(1) as f64
    }

    /// Memory it holds: decoded samples (f32), or the encoded stream.
    fn bytes(&self) -> usize {
        match &self.data {
            ClipData::Buffer(_) => self.frames * 4 * self.channels,
            ClipData::Stream { bytes, .. } => bytes.len(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Sfx,
    Music,
    Stinger,
}

/// One scheduled piece of a stream.
struct Chunk {
    source: AudioBufferSourceNode,
    start: f64,
    frames: usize,
}

/// A stream being played: its decoder and the chunks in flight.
struct Streaming {
    dec: StreamDecoder,
    looped: bool,
    /// Context time where the next chunk starts.
    next_start: f64,
    chunks: VecDeque<Chunk>,
    /// The decoder is through (nothing more to schedule).
    done: bool,
    scratch: Vec<f32>,
    /// Samples before the first chunk in `chunks`: where the stream started
    /// (a seek) plus every chunk that played.
    base: u64,
    /// Paused: the chunks' buffers to schedule again, and how much of the
    /// first had played.
    held: Vec<(AudioBuffer, usize)>,
    held_offset: usize,
    paused: bool,
}

impl Streaming {
    /// Samples into the stream at context time `now` (a loop counts on:
    /// the caller wraps it).
    fn position(&self, now: f64) -> u64 {
        self.base
            + if self.paused {
                self.held_offset as u64
            } else {
                self.playing(now) as u64
            }
    }

    /// Stop the scheduled chunks, keeping their buffers.
    fn pause(&mut self, now: f64) {
        self.held_offset = self.playing(now);
        self.held.clear();
        for c in self.chunks.drain(..) {
            let _ = scheduled(&c.source).stop();
            let _ = c.source.disconnect();
            if let Some(b) = c.source.buffer() {
                self.held.push((b, c.frames));
            }
        }
        self.paused = true;
    }

    /// Schedule the kept chunks again from context time `when`.
    fn resume(&mut self, ctx: &AudioContext, out: &AudioNode, when: f64) {
        let rate = self.dec.rate() as f64;
        let mut t = when;
        for (k, (buf, frames)) in self.held.drain(..).enumerate() {
            let skip = if k == 0 {
                self.held_offset.min(frames)
            } else {
                0
            };
            let Ok(source) = ctx.create_buffer_source() else {
                continue;
            };
            source.set_buffer(Some(&buf));
            if source.connect_with_audio_node(out).is_err()
                || source
                    .start_with_when_and_grain_offset(t, skip as f64 / rate)
                    .is_err()
            {
                continue;
            }
            self.chunks.push_back(Chunk {
                source,
                start: t - skip as f64 / rate,
                frames,
            });
            t += (frames - skip) as f64 / rate;
        }
        self.held_offset = 0;
        self.next_start = t;
        self.paused = false;
    }

    /// Go to frame `frame`: what was scheduled is dropped and the next
    /// chunk, decoded from there, starts at context time `when`.
    fn seek(&mut self, frame: usize, when: f64) {
        self.stop();
        self.done = false;
        // A refused seek reads from the top.
        self.base = if self.dec.seek(frame) {
            frame as u64
        } else {
            0
        };
        self.held_offset = 0;
        self.next_start = when;
    }

    fn seconds(&self, frames: usize) -> f64 {
        frames as f64 / self.dec.rate() as f64
    }

    /// Decoded samples in memory (scheduled chunks, the decoder's carry).
    fn held(&self) -> usize {
        let frames = self.chunks.iter().map(|c| c.frames).sum::<usize>()
            + self.held.iter().map(|(_, f)| f).sum::<usize>();
        frames * self.dec.channels() + self.dec.held()
    }

    /// Of the chunk playing at `now`, the samples already played.
    fn playing(&self, now: f64) -> usize {
        self.chunks.front().map_or(0, |c| {
            (((now - c.start) * self.dec.rate() as f64).max(0.0) as usize).min(c.frames)
        })
    }

    fn stop(&mut self) {
        for c in self.chunks.drain(..) {
            let _ = scheduled(&c.source).stop();
            let _ = c.source.disconnect();
        }
        self.held.clear();
        self.done = true;
    }
}

/// A music track's level: a linear ramp on the clock it plays by (the
/// context's, or the page's when silent), mirrored on its level gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    from: f32,
    to: f32,
    t0: f64,
    t1: f64,
}

impl Level {
    pub const fn flat(v: f32) -> Level {
        Level {
            from: v,
            to: v,
            t0: 0.0,
            t1: 0.0,
        }
    }

    fn at(&self, t: f64) -> f32 {
        if t >= self.t1 || self.t1 <= self.t0 {
            self.to
        } else if t <= self.t0 {
            self.from
        } else {
            self.from + (self.to - self.from) * ((t - self.t0) / (self.t1 - self.t0)) as f32
        }
    }

    /// On to `to` over `secs` from clock time `t`, now or ahead: written on
    /// `gain`, which holds this level.
    pub fn ramp(&self, gain: Option<&AudioParam>, t: f64, to: f32, secs: f64) -> Level {
        let next = Level {
            from: self.at(t),
            to,
            t0: t,
            t1: t + secs.max(0.0),
        };
        if let Some(g) = gain {
            self.end(g, t);
            next.write(g, t);
        }
        next
    }

    /// This level again from clock time `t`, whatever was to follow it.
    pub fn restore(&self, gain: Option<&AudioParam>, t: f64) {
        if let Some(g) = gain {
            self.end(g, t);
            self.write(g, t);
        }
    }

    /// Take what `g` has after `t` off. Cancelling drops a ramp that ends
    /// after `t` whole, and the gain would jump back to where the ramp began:
    /// one that ends at `t`, where it would be then, replaces it.
    fn end(&self, g: &AudioParam, t: f64) {
        let _ = g.cancel_scheduled_values(t);
        if self.t0 < t && t < self.t1 {
            let _ = g.linear_ramp_to_value_at_time(self.at(t), t);
        }
    }

    /// Follow this level on `g` from `t` on.
    fn write(&self, g: &AudioParam, t: f64) {
        let _ = g.set_value_at_time(self.at(t), t);
        if self.t1 > t {
            if self.t0 > t {
                let _ = g.set_value_at_time(self.from, self.t0);
            }
            let _ = g.linear_ramp_to_value_at_time(self.to, self.t1);
        }
    }
}

enum Play {
    /// No Web Audio: it ends by the clock.
    Silent,
    Buffer {
        source: AudioBufferSourceNode,
        _on_ended: Closure<dyn FnMut()>,
    },
    Stream(Box<Streaming>),
}

/// Where a playback sits between left and right: the last node before its
/// bus.
pub enum Place {
    /// A mono sound: the browser's equal-power panner.
    Pan(StereoPannerNode),
    /// A stereo track: per output side, the gain of its own side (so a pan
    /// is a balance) and of the other one (0 at width 1).
    Balance {
        sides: [(GainNode, GainNode); 2],
        out: ChannelMergerNode,
    },
}

impl Place {
    /// The nodes for `channels` channels after `input`, at `pan` and (stereo)
    /// `width`, into `bus`.
    pub fn new(
        ctx: &BaseAudioContext,
        input: &AudioNode,
        bus: &AudioNode,
        channels: usize,
        pan: f32,
        width: f32,
    ) -> Option<Place> {
        if channels < 2 {
            let node = ctx.create_stereo_panner().ok()?;
            node.pan().set_value(pan.clamp(-1.0, 1.0));
            input.connect_with_audio_node(&node).ok()?;
            node.connect_with_audio_node(bus).ok()?;
            return Some(Place::Pan(node));
        }
        let split = ctx.create_channel_splitter_with_number_of_outputs(2).ok()?;
        let out = ctx.create_channel_merger_with_number_of_inputs(2).ok()?;
        input.connect_with_audio_node(&split).ok()?;
        // Side `from` of the track into side `to` of the output.
        let carry = |from: u32, to: u32, gain: f32| {
            let node = ctx.create_gain().ok()?;
            node.gain().set_value(gain);
            split.connect_with_audio_node_and_output(&node, from).ok()?;
            node.connect_with_audio_node_and_output_and_input(&out, 0, to)
                .ok()?;
            Some(node)
        };
        let [l, r] = sound::sides(pan, width);
        let sides = [
            (carry(0, 0, l.0)?, carry(1, 0, l.1)?),
            (carry(1, 1, r.0)?, carry(0, 1, r.1)?),
        ];
        out.connect_with_audio_node(bus).ok()?;
        Some(Place::Balance { sides, out })
    }

    /// Move to `pan` and `width`, at once or (from time `glide`) without a
    /// step.
    fn set(&self, pan: f32, width: f32, glide: Option<f64>) {
        let set = |p: web_sys::AudioParam, v: f32| match glide {
            Some(at) => {
                let _ = p.set_target_at_time(v, at, GAIN_GLIDE);
            }
            None => p.set_value(v),
        };
        match self {
            Place::Pan(node) => set(node.pan(), pan.clamp(-1.0, 1.0)),
            Place::Balance { sides, .. } => {
                for ((own, other), gains) in sides.iter().zip(sound::sides(pan, width)) {
                    set(own.gain(), gains.0);
                    set(other.gain(), gains.1);
                }
            }
        }
    }

    /// Off its bus.
    fn disconnect(&self) {
        let _ = match self {
            Place::Pan(node) => node.disconnect(),
            Place::Balance { out, .. } => out.disconnect(),
        };
    }
}

/// One playback: what it plays, its nodes and its state.
struct Playback {
    kind: Kind,
    bus: Bus,
    /// Its gain and its place left to right (none when running silent).
    nodes: Option<(GainNode, Place)>,
    /// Music: the level gain ahead of `nodes` (layers, crossfades).
    level_node: Option<GainNode>,
    /// The game's volume for it (the track ducks under a stinger).
    volume: f32,
    /// Its pitch (a buffer's `playbackRate`; 1 for streams).
    rate: f32,
    play: Play,
    ended: Rc<Cell<bool>>,
    /// Silent playbacks: when it ends (seconds, page clock); `None` loops.
    until: Option<f64>,
    looped: bool,
    /// Its length in seconds (at pitch 1).
    length: f64,
    /// Music: its layer and level.
    layer: u8,
    level: Level,
    /// Music a scheduled change takes over from: its level without the
    /// change, to go back to when it is called off.
    back: Option<Level>,
    /// Buffers and silent playbacks: seconds into the track at clock time
    /// `since`; paused, `since` is `None` and `offset` holds.
    offset: f64,
    since: Option<f64>,
    /// Clock time it was scheduled at (0: at once). Held and released
    /// before it, or sent to another position, it still starts there.
    starts: f64,
    /// Held now (sources stopped, their place kept): by `pause_music`
    /// (`music_held`), by its bus (`bus_held`), or both.
    paused: bool,
    music_held: bool,
    bus_held: bool,
}

impl Playback {
    /// Hold or release the sources to match the two reasons: held while
    /// either applies, released at clock time `when` once neither does.
    fn sync_hold(&mut self, ctx: Option<&AudioContext>, t: f64, when: f64) {
        let want = self.music_held || self.bus_held;
        if want && !self.paused {
            self.pause(t);
        } else if !want && self.paused {
            self.resume(ctx, when);
        }
    }

    fn ended(&self) -> bool {
        if self.paused {
            return false;
        }
        if self.ended.get() || self.until.is_some_and(|t| now() >= t) {
            return true;
        }
        matches!(&self.play, Play::Stream(s) if s.done && s.chunks.is_empty())
    }

    fn stop(&mut self) {
        self.ended.set(true);
        self.paused = false;
        match &mut self.play {
            Play::Buffer { source, .. } => {
                scheduled(source).set_onended(None);
                let _ = scheduled(source).stop();
            }
            Play::Stream(s) => s.stop(),
            Play::Silent => {}
        }
        if let Some((_, place)) = &self.nodes {
            place.disconnect();
        }
    }

    /// Where its sources connect: the level gain, else the volume gain.
    fn input(&self) -> Option<&GainNode> {
        self.level_node
            .as_ref()
            .or(self.nodes.as_ref().map(|(g, _)| g))
    }

    /// Seconds into the track at clock time `t` (a loop wraps).
    fn position(&self, t: f64) -> f64 {
        let at = match &self.play {
            Play::Stream(s) => s.position(t) as f64 / s.dec.rate().max(1) as f64,
            _ => self.offset + self.since.map_or(0.0, |s| (t - s).max(0.0)) * self.rate as f64,
        };
        if self.length <= 0.0 {
            0.0
        } else if self.looped {
            at % self.length
        } else {
            at.min(self.length)
        }
    }

    /// Ramp the level to `to` over `secs` from clock time `t`.
    fn ramp(&mut self, t: f64, to: f32, secs: f64) {
        let gain = self.level_node.as_ref().map(|n| n.gain());
        self.level = self.level.ramp(gain.as_ref(), t, to, secs);
    }

    /// The change that was to replace it is off: its own level from clock
    /// time `t` on.
    fn come_back(&mut self, level: Level, t: f64) {
        let gain = self.level_node.as_ref().map(|n| n.gain());
        level.restore(gain.as_ref(), t);
        self.level = level;
    }

    /// Go to `seconds` of its sound (within it), playing on from clock time
    /// `t`, or held there.
    fn go_to(&mut self, ctx: Option<&AudioContext>, seconds: f64, t: f64) {
        let t = t.max(self.starts);
        if let Play::Stream(s) = &mut self.play {
            let frame = (seconds * s.dec.rate() as f64).round() as usize;
            s.seek(frame, t);
            return;
        }
        let held = self.paused;
        self.pause(t);
        self.offset = seconds;
        if !held {
            self.resume(ctx, t);
        }
    }

    /// Hold the track where it is at clock time `t`.
    fn pause(&mut self, t: f64) {
        if self.paused {
            return;
        }
        let at = self.position(t);
        match &mut self.play {
            Play::Stream(s) => s.pause(t),
            Play::Buffer { source, .. } => {
                self.offset = at;
                self.since = None;
                scheduled(source).set_onended(None);
                let _ = scheduled(source).stop();
            }
            Play::Silent => {
                self.offset = at;
                self.since = None;
                self.until = None;
            }
        }
        self.paused = true;
    }

    /// Go on from where [`Playback::pause`] held it, at clock time `when`.
    fn resume(&mut self, ctx: Option<&AudioContext>, when: f64) {
        if !self.paused {
            return;
        }
        self.paused = false;
        let when = when.max(self.starts);
        let input = self.input().cloned();
        match (&mut self.play, ctx, input) {
            (Play::Stream(s), Some(ctx), Some(input)) => s.resume(ctx, &input, when),
            (Play::Buffer { source, _on_ended }, Some(ctx), Some(input)) => {
                let Ok(fresh) = ctx.create_buffer_source() else {
                    return;
                };
                fresh.set_buffer(source.buffer().as_ref());
                fresh.set_loop(self.looped);
                fresh.playback_rate().set_value(self.rate);
                let flag = self.ended.clone();
                let on_ended = Closure::<dyn FnMut()>::new(move || flag.set(true));
                scheduled(&fresh).set_onended(Some(on_ended.as_ref().unchecked_ref()));
                if fresh.connect_with_audio_node(&input).is_ok()
                    && fresh
                        .start_with_when_and_grain_offset(when, self.offset)
                        .is_ok()
                {
                    *source = fresh;
                    *_on_ended = on_ended;
                }
                self.since = Some(when);
            }
            _ => {
                self.since = Some(when);
                if !self.looped {
                    let left = (self.length - self.offset).max(0.0);
                    let clock = ctx.map_or_else(now, |c| c.current_time());
                    self.until = Some(now() + (when - clock).max(0.0) + left / self.rate as f64);
                }
            }
        }
    }
}

/// The page's clock in seconds.
fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now() / 1000.0)
}

/// Counters the streams keep.
#[derive(Clone, Copy, Default)]
struct StreamCounters {
    underruns: u32,
    /// Samples of chunks that finished playing.
    played: u64,
}

/// A bus's filter: a high-pass node then a low-pass node (a band-pass uses
/// both; a stage a filter doesn't use glides open). Spliced in while the
/// filter is on, out again a moment after it goes off.
struct FilterNodes {
    high_pass: BiquadFilterNode,
    low_pass: BiquadFilterNode,
    /// Clock time to take the nodes out of the graph (the filter is off and
    /// both stages have glided open).
    remove_at: Option<f64>,
}

pub struct WebAudio {
    ctx: Option<AudioContext>,
    master: Option<GainNode>,
    /// A gain per bus (the master's slot unused: [`WebAudio::master`]).
    bus_nodes: Vec<Option<GainNode>>,
    /// The gains last set on the nodes, by bus index.
    applied: [f32; Bus::COUNT],
    buses: BusMixer,
    sounds: HashMap<u32, Clip>,
    music: HashMap<u32, Clip>,
    voices: HashMap<u32, Playback>,
    /// Fire-and-forget one-shots, until they end.
    shots: Vec<Playback>,
    next_voice: u32,
    /// The music: one track, or up to [`MAX_MUSIC_LAYERS`] layers.
    tracks: Vec<Playback>,
    /// A crossfade's old tracks, fading out until their clock time.
    leaving: Vec<(Playback, f64)>,
    /// Clock time of the last scheduled music change: until then `tracks`
    /// wait, and those in `leaving` with a `back` play on.
    change_at: Option<f64>,
    stinger: Option<Playback>,
    /// A bus's filter nodes (the master's after the master gain) and the
    /// settings the game asked for (kept when silent).
    filters: Vec<Option<FilterNodes>>,
    filter_set: [Option<BusFilter>; Bus::COUNT],
    /// The music's pan ([`Audio::set_music_pan`]): new tracks start there.
    music_pan: f32,
    /// And its width ([`Audio::set_music_width`]).
    music_width: f32,
    counters: StreamCounters,
    /// The page clock at the last [`WebAudio::poll`].
    last_poll: Option<f64>,
}

impl WebAudio {
    /// A context (suspended until [`WebAudio::unlock`] where the browser
    /// requires a gesture). Without Web Audio the backend is silent, never
    /// an error: audio must not break a page.
    pub fn new() -> Self {
        Self::over(AudioContext::new().ok())
    }

    /// The backend over a given context (the self-test's renders offline).
    pub(crate) fn over(ctx: Option<AudioContext>) -> Self {
        let gain = |ctx: &AudioContext| ctx.create_gain().ok();
        let master = ctx.as_ref().and_then(gain);
        let bus_nodes: Vec<Option<GainNode>> = Bus::ALL
            .iter()
            .map(|&b| {
                if b == Bus::Master {
                    None
                } else {
                    ctx.as_ref().and_then(gain)
                }
            })
            .collect();
        let complete = bus_nodes
            .iter()
            .zip(Bus::ALL)
            .all(|(n, b)| b == Bus::Master || n.is_some());
        let ctx = match (ctx, &master) {
            (Some(ctx), Some(m)) if complete => {
                let _ = m.connect_with_audio_node(&ctx.destination());
                for node in bus_nodes.iter().flatten() {
                    let _ = node.connect_with_audio_node(m);
                }
                Some(ctx)
            }
            _ => {
                crate::js::log("warning: no Web Audio in this browser: running silent");
                None
            }
        };
        WebAudio {
            ctx,
            master,
            bus_nodes,
            applied: [1.0; Bus::COUNT],
            buses: BusMixer::new(),
            sounds: HashMap::new(),
            music: HashMap::new(),
            voices: HashMap::new(),
            shots: Vec::new(),
            next_voice: 0,
            tracks: Vec::new(),
            leaving: Vec::new(),
            change_at: None,
            stinger: None,
            filters: (0..Bus::COUNT).map(|_| None).collect(),
            filter_set: [None; Bus::COUNT],
            music_pan: 0.0,
            music_width: 1.0,
            counters: StreamCounters::default(),
            last_poll: None,
        }
    }

    /// The context runs (sound is audible), or there is no Web Audio at
    /// all (nothing to unlock).
    pub fn running(&self) -> bool {
        self.ctx
            .as_ref()
            .is_none_or(|c| c.state() == AudioContextState::Running)
    }

    /// The browser has Web Audio (else the backend runs silent).
    pub fn has_web_audio(&self) -> bool {
        self.ctx.is_some()
    }

    /// `running`, `suspended`, `closed` or `none` (no Web Audio).
    pub fn state(&self) -> &'static str {
        match self.ctx.as_ref().map(|c| c.state()) {
            None => "none",
            Some(AudioContextState::Running) => "running",
            Some(AudioContextState::Suspended) => "suspended",
            Some(_) => "closed",
        }
    }

    /// The context's clock in seconds (0 when silent; it stands still while
    /// suspended).
    pub fn current_time(&self) -> f64 {
        self.ctx.as_ref().map_or(0.0, |c| c.current_time())
    }

    /// The context's output rate (0 when silent).
    pub fn sample_rate(&self) -> u32 {
        self.ctx.as_ref().map_or(0, |c| c.sample_rate() as u32)
    }

    /// Resume a suspended context (call from a user gesture's handler).
    /// The browser answers asynchronously; a refusal is logged.
    pub fn unlock(&self) {
        let Some(ctx) = &self.ctx else { return };
        if ctx.state() != AudioContextState::Suspended {
            return;
        }
        match ctx.resume() {
            Ok(promise) => {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(e) = wasm_bindgen_futures::JsFuture::from(promise).await {
                        crate::js::log(&format!("warning: audio resume refused: {e:?}"));
                    }
                });
            }
            Err(e) => crate::js::log(&format!("warning: audio resume failed: {e:?}")),
        }
    }

    /// An `AudioBuffer` of `samples` (interleaved `channels`) at `rate`.
    fn buffer(&self, rate: u32, channels: usize, samples: &[f32]) -> Option<AudioBuffer> {
        let ctx = self.ctx.as_ref()?;
        if samples.is_empty() || rate == 0 {
            return None;
        }
        audio_buffer(ctx, rate, channels, samples)
    }

    fn pcm_clip(&self, bus: Bus, rate: u32, samples: &[f32]) -> Option<Clip> {
        (!samples.is_empty() && rate > 0).then(|| Clip {
            bus,
            rate,
            channels: 1,
            frames: samples.len(),
            data: ClipData::Buffer(self.buffer(rate, 1, samples)),
        })
    }

    /// Register (or replace) a sound effect: mono samples at `rate`, on
    /// the effects bus.
    pub fn upload_sound(&mut self, id: SoundId, rate: u32, samples: &[f32]) {
        if let Some(c) = self.pcm_clip(Bus::Sfx, rate, samples) {
            self.sounds.insert(id.0, c);
        }
    }

    /// Register (or replace) a music track, on the music bus.
    pub fn upload_music(&mut self, id: MusicId, rate: u32, samples: &[f32]) {
        if let Some(c) = self.pcm_clip(Bus::Music, rate, samples) {
            self.music.insert(id.0, c);
        }
    }

    /// A baked `TSN2` sound: decoded now unless it streams; it plays on its
    /// baked bus unless the call names one.
    pub fn upload_sound_blob(&mut self, id: SoundId, blob: &[u8]) -> Result<(), String> {
        let clip = self.blob_clip(blob)?;
        self.sounds.insert(id.0, clip);
        Ok(())
    }

    /// A baked `TSN2` track (music or a stinger).
    pub fn upload_music_blob(&mut self, id: MusicId, blob: &[u8]) -> Result<(), String> {
        let clip = self.blob_clip(blob)?;
        self.music.insert(id.0, clip);
        Ok(())
    }

    /// Forget a sound (an unloaded asset group's): the bytes it held. A
    /// playback already started keeps its own buffer to its end.
    pub fn remove_sound(&mut self, id: SoundId) -> usize {
        self.sounds.remove(&id.0).map_or(0, |c| c.bytes())
    }

    /// Forget a music track or stinger ([`WebAudio::remove_sound`]).
    pub fn remove_music(&mut self, id: MusicId) -> usize {
        self.music.remove(&id.0).map_or(0, |c| c.bytes())
    }

    /// The bytes a loaded sound or track holds (0 when not loaded).
    pub fn clip_bytes(&self, id: u32, music: bool) -> usize {
        let map = if music { &self.music } else { &self.sounds };
        map.get(&id).map_or(0, Clip::bytes)
    }

    fn blob_clip(&self, blob: &[u8]) -> Result<Clip, String> {
        let b = SoundBlob::parse(blob).map_err(String::from)?;
        if b.stream {
            // Opened once here, so a broken stream fails at load, not later.
            let bytes: Rc<[u8]> = b.payload.into();
            let dec =
                StreamDecoder::open(b.codec, b.sample_rate, b.frames, b.channels, bytes.clone())?;
            return Ok(Clip {
                bus: b.bus,
                rate: dec.rate(),
                channels: dec.channels(),
                frames: b.frames as usize,
                data: ClipData::Stream {
                    codec: b.codec,
                    bytes,
                },
            });
        }
        let d = sound::decode(&b)?;
        Ok(Clip {
            bus: b.bus,
            rate: d.rate,
            channels: d.channels,
            frames: d.samples.len() / d.channels,
            data: ClipData::Buffer(self.buffer(d.rate, d.channels, &d.samples)),
        })
    }

    /// The buses' volumes and mutes (what the runtime persists).
    pub fn bus_settings(&self) -> BusSettings {
        self.buses.settings()
    }

    /// The clock playbacks run by: the context's, or the page's when silent.
    fn clock(&self) -> f64 {
        self.ctx.as_ref().map_or_else(now, |c| c.current_time())
    }

    /// Start a loaded clip (`music` picks the registry) on `bus` with
    /// `params`: its graph, or a silent playback that ends by the clock.
    fn start(
        &mut self,
        music: bool,
        id: u32,
        kind: Kind,
        bus: Bus,
        params: &SoundParams,
        looped: bool,
    ) -> Option<Playback> {
        self.start_at(music, id, kind, bus, params, looped, Start::NOW)
    }

    /// [`WebAudio::start`] at a context time, from an offset, with a level
    /// gain (music). A playback on a held bus starts held ([`Audio::pause_bus`]).
    #[allow(clippy::too_many_arguments)]
    fn start_at(
        &mut self,
        music: bool,
        id: u32,
        kind: Kind,
        bus: Bus,
        params: &SoundParams,
        looped: bool,
        how: Start,
    ) -> Option<Playback> {
        let mut p = self.build_at(music, id, kind, bus, params, looped, how)?;
        if self.buses.held(bus) {
            p.bus_held = true;
            p.pause(self.clock());
        }
        Some(p)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_at(
        &mut self,
        music: bool,
        id: u32,
        kind: Kind,
        bus: Bus,
        params: &SoundParams,
        looped: bool,
        how: Start,
    ) -> Option<Playback> {
        let clock = self.clock();
        let clip = if music {
            self.music.get(&id)?
        } else {
            self.sounds.get(&id)?
        };
        let streamed = matches!(clip.data, ClipData::Stream { .. });
        let rate = if streamed {
            1.0
        } else {
            params.rate_in(&AudioFeatures::ALL)
        };
        let length = clip.seconds();
        let offset = if length > 0.0 && looped {
            how.offset % length
        } else {
            how.offset.min(length)
        };
        let ended = Rc::new(Cell::new(false));
        let when = how.when.unwrap_or(clock);
        let silent = Playback {
            kind,
            bus,
            nodes: None,
            level_node: None,
            volume: params.volume,
            rate,
            play: Play::Silent,
            ended: ended.clone(),
            until: (!looped)
                .then(|| now() + (when - clock).max(0.0) + (length - offset) / rate as f64),
            looped,
            length,
            layer: 0,
            level: Level::flat(how.level),
            back: None,
            offset,
            since: Some(when),
            starts: when,
            paused: false,
            music_held: false,
            bus_held: false,
        };
        let (Some(ctx), Some(Some(bus_node))) = (&self.ctx, self.bus_nodes.get(bus.index())) else {
            return Some(silent);
        };
        if matches!(clip.data, ClipData::Buffer(None)) {
            return Some(silent);
        }
        let gain = ctx.create_gain().ok()?;
        gain.gain().set_value(params.volume.max(0.0));
        let place = Place::new(ctx, &gain, bus_node, clip.channels, params.pan, how.width)?;
        let level_node = if how.level_node {
            let n = ctx.create_gain().ok()?;
            n.gain().set_value(how.level);
            n.connect_with_audio_node(&gain).ok()?;
            Some(n)
        } else {
            None
        };
        let input: &GainNode = level_node.as_ref().unwrap_or(&gain);
        let play = match &clip.data {
            ClipData::Buffer(None) => return Some(silent),
            ClipData::Buffer(Some(buffer)) => {
                let source = ctx.create_buffer_source().ok()?;
                source.set_buffer(Some(buffer));
                source.set_loop(looped);
                source.playback_rate().set_value(rate);
                source.connect_with_audio_node(input).ok()?;
                let flag = ended.clone();
                let on_ended = Closure::<dyn FnMut()>::new(move || flag.set(true));
                scheduled(&source).set_onended(Some(on_ended.as_ref().unchecked_ref()));
                if how.when.is_none() && offset == 0.0 {
                    scheduled(&source).start().ok()?;
                } else {
                    source.start_with_when_and_grain_offset(when, offset).ok()?;
                }
                Play::Buffer {
                    source,
                    _on_ended: on_ended,
                }
            }
            ClipData::Stream { codec, bytes } => {
                let (frames, channels) = (clip.frames as u32, clip.channels as u8);
                let mut dec =
                    StreamDecoder::open(*codec, clip.rate, frames, channels, bytes.clone()).ok()?;
                let frame = (offset * dec.rate() as f64) as usize;
                let base = if frame > 0 && dec.seek(frame) {
                    frame as u64
                } else {
                    0
                };
                let mut s = Box::new(Streaming {
                    dec,
                    looped,
                    next_start: how.when.unwrap_or(ctx.current_time() + START_DELAY),
                    chunks: VecDeque::new(),
                    done: false,
                    scratch: Vec::with_capacity(CHUNK_FRAMES),
                    base,
                    held: Vec::new(),
                    held_offset: 0,
                    paused: false,
                });
                // Fill the lookahead now: the first chunks are due at once.
                pump(ctx, input, &mut s, &mut self.counters);
                Play::Stream(s)
            }
        };
        Some(Playback {
            nodes: Some((gain, place)),
            level_node,
            play,
            until: None,
            ..silent
        })
    }

    /// Per frame: top up the streams, forget finished playbacks, bring the
    /// music back after a stinger, advance the duck ramps by the frame's
    /// time and set the bus gains.
    pub fn poll(&mut self) {
        let t = now();
        let dt = self.last_poll.map_or(0.0, |l| (t - l).clamp(0.0, 0.25)) as f32;
        self.last_poll = Some(t);
        if let Some(ctx) = &self.ctx {
            let counters = &mut self.counters;
            let all = self
                .voices
                .values_mut()
                .chain(self.shots.iter_mut())
                .chain(self.tracks.iter_mut())
                .chain(self.leaving.iter_mut().map(|(p, _)| p))
                .chain(self.stinger.iter_mut());
            for p in all {
                let input = p.input().cloned();
                if let (Play::Stream(s), Some(input)) = (&mut p.play, input) {
                    pump(ctx, &input, s, counters);
                }
            }
        }
        self.voices.retain(|_, v| !v.ended());
        self.shots.retain(|v| !v.ended());
        self.tracks.retain(|t| !t.ended());
        let clock = self.clock();
        self.leaving.retain_mut(|(p, until)| {
            if clock >= *until || p.ended() {
                p.stop();
                false
            } else {
                true
            }
        });
        if self.stinger.as_ref().is_some_and(Playback::ended) {
            self.stinger = None;
            self.apply_track_duck();
        }
        self.buses.update(dt, self.sounding());
        self.apply_bus_gains();
        self.retire_filters();
    }

    /// Every playback that hasn't ended.
    fn playbacks(&self) -> impl Iterator<Item = &Playback> {
        self.voices
            .values()
            .chain(self.shots.iter())
            .chain(self.tracks.iter())
            .chain(self.leaving.iter().map(|(p, _)| p))
            .chain(self.stinger.iter())
            .filter(|p| !p.ended())
    }

    /// The buses something plays on.
    fn sounding(&self) -> BusSet {
        let mut s = BusSet::EMPTY;
        // A held bus sounds nothing, so it ducks nothing.
        // Nor does one that waits for its time.
        let t = self.clock();
        for p in self
            .playbacks()
            .filter(|p| !p.bus_held && p.starts <= t + START_DELAY)
        {
            s.insert(p.bus);
        }
        s
    }

    /// The master and bus nodes follow the mixer (a short glide).
    fn apply_bus_gains(&mut self) {
        let Some(ctx) = &self.ctx else { return };
        let at = ctx.current_time();
        for b in Bus::ALL {
            let g = if b == Bus::Master {
                self.buses.gain(Bus::Master)
            } else if self.buses.muted(b) {
                0.0
            } else {
                self.buses.volume(b) * self.buses.duck(b)
            };
            if (g - self.applied[b.index()]).abs() < 1e-4 {
                continue;
            }
            self.applied[b.index()] = g;
            let node = if b == Bus::Master {
                self.master.as_ref()
            } else {
                self.bus_nodes[b.index()].as_ref()
            };
            if let Some(n) = node {
                let _ = n.gain().set_target_at_time(g, at, GAIN_GLIDE);
            }
        }
    }

    /// The music at its volume, ducked while a stinger plays.
    fn apply_track_duck(&self) {
        let duck = if self.stinger.as_ref().is_some_and(|s| !s.bus_held) {
            DUCK
        } else {
            1.0
        };
        let all = self
            .tracks
            .iter()
            .chain(self.leaving.iter().map(|(p, _)| p));
        for p in all {
            if let Some((gain, _)) = &p.nodes {
                gain.gain().set_value(p.volume.max(0.0) * duck);
            }
        }
    }

    /// The music glides to its pan and width, a crossfade's old tracks too.
    fn place_tracks(&self) {
        let Some(ctx) = &self.ctx else { return };
        let at = ctx.current_time();
        let all = self
            .tracks
            .iter()
            .chain(self.leaving.iter().map(|(p, _)| p));
        for p in all {
            if let Some((_, place)) = &p.nodes {
                place.set(self.music_pan, self.music_width, Some(at));
            }
        }
    }

    /// Stop the music (every layer and any track still fading out).
    fn stop_tracks(&mut self) {
        for t in self.tracks.iter_mut() {
            t.stop();
        }
        for (t, _) in self.leaving.iter_mut() {
            t.stop();
        }
        self.tracks.clear();
        self.leaving.clear();
        self.change_at = None;
    }

    /// Call off the music change still waiting for its time, if any: its
    /// tracks go, and what they were to replace is the music again.
    fn drop_waiting(&mut self) {
        let t = self.clock();
        let Some(at) = self.change_at.take() else {
            return;
        };
        if at <= t {
            for (p, _) in self.leaving.iter_mut() {
                p.back = None;
            }
            return;
        }
        for mut p in std::mem::take(&mut self.tracks) {
            p.stop();
        }
        for (mut p, until) in std::mem::take(&mut self.leaving) {
            if let Some(level) = p.back.take() {
                p.come_back(level, t);
                self.tracks.push(p);
            } else {
                self.leaving.push((p, until));
            }
        }
        self.apply_track_duck();
    }

    /// Clock time to start what is asked for `at`: no sooner than the browser
    /// needs to have it, so a set's layers start together. A time that passed
    /// (or no time) is that soon too.
    fn time_from(&self, at: f64) -> f64 {
        let soonest = self.clock() + if self.ctx.is_some() { START_DELAY } else { 0.0 };
        // NaN too: `max` takes the number.
        at.max(soonest)
    }

    /// Where the music's first layer will be at clock time `when`, in
    /// seconds.
    fn music_at(&self, when: f64) -> f64 {
        let t = self.clock();
        let first = self.tracks.iter().min_by_key(|p| p.layer);
        first.map_or(0.0, |p| {
            let ahead = if p.paused { 0.0 } else { when - t };
            p.position(t) + ahead
        })
    }

    /// A new set of layers, now or at a clock time: what plays goes on until
    /// then and fades over `fade_ms` (0: ends there), the new layer 0 coming
    /// in; from the top, or (`sync`) from where the old one is then. It
    /// replaces a change still waiting for its time.
    fn start_layers(
        &mut self,
        layers: &[MusicId],
        looped: bool,
        at: Option<f64>,
        fade_ms: u32,
        sync: bool,
    ) {
        self.drop_waiting();
        let waits = at.is_some_and(|at| at > self.clock());
        let when = self.time_from(at.unwrap_or(0.0));
        let offset = if sync { self.music_at(when) } else { 0.0 };
        if fade_ms == 0 && !waits {
            self.stop_tracks();
        }
        let fade = fade_ms as f64 / 1000.0;
        let mut faded = false;
        for mut t in std::mem::take(&mut self.tracks) {
            // A held track has nothing to fade, but until a change's time it
            // can still be let go, or the change called off.
            if (t.paused && !waits) || t.ended() {
                t.stop();
            } else {
                t.back = waits.then_some(t.level);
                t.ramp(when, 0.0, fade);
                self.leaving.push((t, when + fade));
                faded = fade > 0.0;
            }
        }
        for (i, &id) in layers.iter().take(MAX_MUSIC_LAYERS).enumerate() {
            let level = if i == 0 && !faded { 1.0 } else { 0.0 };
            if let Some(mut t) = self.start_track(id, looped, i as u8, level, offset, Some(when)) {
                if i == 0 && faded {
                    t.ramp(when, 1.0, fade);
                }
                self.tracks.push(t);
            }
        }
        self.change_at = waits.then_some(when);
        self.apply_track_duck();
    }

    /// A steerable voice over sound `id`, or over a track (`music`).
    fn play_voice_from(
        &mut self,
        music: bool,
        id: u32,
        params: &SoundParams,
        looped: bool,
        how: Start,
    ) -> Option<VoiceId> {
        self.voices.retain(|_, v| !v.ended());
        self.shots.retain(|v| !v.ended());
        if self.active() >= MAX_VOICES {
            return None;
        }
        let clips = if music { &self.music } else { &self.sounds };
        let bus = params.bus.unwrap_or(clips.get(&id)?.bus);
        let p = self.start_at(music, id, Kind::Sfx, bus, params, looped, how)?;
        self.next_voice = self.next_voice.wrapping_add(1).max(1);
        self.voices.insert(self.next_voice, p);
        Some(VoiceId(self.next_voice))
    }

    /// Start music `id` as layer `layer` at `level`, from `offset` seconds,
    /// at context time `when`.
    fn start_track(
        &mut self,
        id: MusicId,
        looped: bool,
        layer: u8,
        level: f32,
        offset: f64,
        when: Option<f64>,
    ) -> Option<Playback> {
        let bus = self.music.get(&id.0)?.bus;
        let how = Start {
            offset,
            when,
            level,
            level_node: true,
            width: self.music_width,
        };
        let params = SoundParams {
            pan: self.music_pan,
            ..SoundParams::DEFAULT
        };
        let mut p = self.start_at(true, id.0, Kind::Music, bus, &params, looped, how)?;
        p.layer = layer;
        Some(p)
    }

    /// The node a bus's filter goes after, and what it feeds.
    fn filter_ends(&self, bus: Bus) -> Option<(AudioNode, AudioNode)> {
        let ctx = self.ctx.as_ref()?;
        if bus == Bus::Master {
            let m = self.master.as_ref()?;
            Some((m.clone().into(), ctx.destination().into()))
        } else {
            let n = self.bus_nodes.get(bus.index())?.as_ref()?;
            Some((n.clone().into(), self.master.as_ref()?.clone().into()))
        }
    }

    fn active(&self) -> usize {
        self.playbacks().count()
    }

    /// Hold the playbacks on a paused bus and release the rest (a held bus
    /// is the bus or the master): their sources stop but keep their place,
    /// the way `pause_music` holds a track. Released together, one context
    /// time, so layers and loops stay in step.
    fn apply_bus_holds(&mut self) {
        let t = self.clock();
        let when = t + if self.ctx.is_some() { START_DELAY } else { 0.0 };
        let buses = self.buses;
        let ctx = self.ctx.as_ref();
        let all = self
            .voices
            .values_mut()
            .chain(self.shots.iter_mut())
            .chain(self.tracks.iter_mut())
            .chain(self.leaving.iter_mut().map(|(p, _)| p))
            .chain(self.stinger.iter_mut());
        for p in all {
            let held = buses.held(p.bus);
            if p.bus_held != held {
                p.bus_held = held;
                p.sync_hold(ctx, t, when);
            }
        }
        // The music comes back up (or goes down) with its stinger.
        self.apply_track_duck();
    }

    /// Take the nodes of filters that went off out of the graph, once their
    /// stages have glided open.
    fn retire_filters(&mut self) {
        let clock = self.clock();
        for bus in Bus::ALL {
            let due = self.filters[bus.index()]
                .as_ref()
                .and_then(|n| n.remove_at)
                .is_some_and(|t| clock >= t);
            if !due {
                continue;
            }
            if let (Some((from, to)), Some(nodes)) =
                (self.filter_ends(bus), self.filters[bus.index()].take())
            {
                let _ = from.disconnect();
                let _ = nodes.high_pass.disconnect();
                let _ = nodes.low_pass.disconnect();
                let _ = from.connect_with_audio_node(&to);
            }
        }
    }
}

/// Schedule `s`'s chunks into `out` up to [`LOOKAHEAD`] past the context's
/// time, and retire the chunks that played.
fn pump(ctx: &AudioContext, out: &AudioNode, s: &mut Streaming, counters: &mut StreamCounters) {
    if s.paused {
        return;
    }
    let now = ctx.current_time();
    while let Some(c) = s.chunks.front() {
        if c.start + s.seconds(c.frames) > now {
            break;
        }
        counters.played += c.frames as u64;
        s.base += c.frames as u64;
        s.chunks.pop_front();
    }
    while !s.done && s.next_start - now < LOOKAHEAD {
        s.scratch.clear();
        let more = s.dec.fill(&mut s.scratch, CHUNK_FRAMES, s.looped);
        if s.scratch.is_empty() {
            s.done = true;
            break;
        }
        let Some(chunk) = schedule(ctx, out, s, now) else {
            s.done = true;
            break;
        };
        if chunk.start > s.next_start {
            counters.underruns += 1;
        }
        s.next_start = chunk.start + s.seconds(chunk.frames);
        s.chunks.push_back(chunk);
        s.done = !more;
    }
}

/// An `AudioBuffer` of `samples` (interleaved `channels`) at `rate`.
pub fn audio_buffer(
    ctx: &BaseAudioContext,
    rate: u32,
    channels: usize,
    samples: &[f32],
) -> Option<AudioBuffer> {
    let frames = (samples.len() / channels) as u32;
    let buf = ctx
        .create_buffer(channels as u32, frames, rate as f32)
        .ok()?;
    if channels == 1 {
        buf.copy_to_channel(samples, 0).ok()?;
    } else {
        for c in 0..channels {
            let plane = sound::plane(samples, channels, c);
            buf.copy_to_channel(&plane, c as i32).ok()?;
        }
    }
    Some(buf)
}

/// One chunk of `s.scratch`, started where the stream is due (or just
/// after now, when that is already past: an underrun).
fn schedule(ctx: &AudioContext, out: &AudioNode, s: &Streaming, now: f64) -> Option<Chunk> {
    let channels = s.dec.channels();
    let frames = s.scratch.len() / channels;
    let buf = audio_buffer(ctx, s.dec.rate(), channels, &s.scratch)?;
    let source = ctx.create_buffer_source().ok()?;
    source.set_buffer(Some(&buf));
    source.connect_with_audio_node(out).ok()?;
    let start = if s.next_start < now {
        now + START_DELAY
    } else {
        s.next_start
    };
    scheduled(&source).start_with_when(start).ok()?;
    Some(Chunk {
        source,
        start,
        frames,
    })
}

impl Default for WebAudio {
    fn default() -> Self {
        Self::new()
    }
}

/// How [`WebAudio::start_at`] starts a playback.
#[derive(Clone, Copy)]
struct Start {
    /// Seconds into the clip.
    offset: f64,
    /// Context time (`None`: now).
    when: Option<f64>,
    /// The level gain's value, and whether it has one (music).
    level: f32,
    level_node: bool,
    /// How far apart a stereo track's sides are (1: as they are).
    width: f32,
}

impl Start {
    const NOW: Start = Start {
        offset: 0.0,
        when: None,
        level: 1.0,
        level_node: false,
        width: 1.0,
    };
}

/// A new pitch on a playback: its source's rate, or a silent one's end.
fn set_rate(p: &mut Playback, rate: f32, clock: f64) {
    if matches!(p.play, Play::Stream(_)) || p.rate == rate {
        return;
    }
    // What it passed so far, it passed at the old rate.
    if p.since.is_some_and(|s| s < clock) {
        p.offset = p.position(clock);
        p.since = Some(clock);
    }
    if let Play::Buffer { source, .. } = &p.play {
        source.playback_rate().set_value(rate);
    }
    if let Some(until) = p.until {
        let t = now();
        p.until = Some(t + (until - t).max(0.0) * p.rate as f64 / rate as f64);
    }
    p.rate = rate;
}

/// Volume and pan on a playback's nodes (constant-sum like the PC's
/// gains; Web Audio's panner is equal-power, close enough by ear).
fn set_params(gain: &GainNode, place: &Place, params: &SoundParams) {
    gain.gain().set_value(params.volume.max(0.0));
    place.set(params.pan, 1.0, None);
}

/// A source node's `AudioScheduledSourceNode` side (`start`, `stop`,
/// `onended`; web-sys deprecates the copies on `AudioBufferSourceNode`).
fn scheduled(source: &AudioBufferSourceNode) -> &web_sys::AudioScheduledSourceNode {
    source.as_ref()
}

impl Audio for WebAudio {
    fn play_sound(&mut self, sound: SoundId) {
        self.play_sound_with(sound, &SoundParams::DEFAULT);
    }

    fn play_sound_with(&mut self, sound: SoundId, params: &SoundParams) {
        let Some(bus) = self.sounds.get(&sound.0).map(|c| c.bus) else {
            return;
        };
        // One-shots count against the voice pool but are never refused
        // (the PC mixer's rule).
        self.shots.retain(|v| !v.ended());
        let bus = params.bus.unwrap_or(bus);
        if let Some(p) = self.start(false, sound.0, Kind::Sfx, bus, params, false) {
            self.shots.push(p);
        }
    }

    fn play_music(&mut self, music: MusicId, looped: bool) {
        self.stop_music();
        if let Some(t) = self.start_track(music, looped, 0, 1.0, 0.0, None) {
            self.tracks.push(t);
        }
        self.apply_track_duck();
    }

    fn stop_music(&mut self) {
        self.stop_tracks();
    }

    fn set_master_volume(&mut self, volume: f32) {
        self.set_bus_volume(Bus::Master, volume);
    }

    fn play_voice(
        &mut self,
        sound: SoundId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        self.play_voice_from(false, sound.0, params, looped, Start::NOW)
    }

    fn audio_clock(&self) -> Option<f64> {
        Some(self.clock())
    }

    fn schedule_voice(
        &mut self,
        sound: SoundId,
        params: &SoundParams,
        looped: bool,
        at: f64,
    ) -> Option<VoiceId> {
        if at.is_infinite() {
            return None;
        }
        let how = Start {
            when: Some(self.time_from(at)),
            ..Start::NOW
        };
        self.play_voice_from(false, sound.0, params, looped, how)
    }

    fn play_music_voice(
        &mut self,
        music: MusicId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        self.play_voice_from(true, music.0, params, looped, Start::NOW)
    }

    fn set_voice(&mut self, voice: VoiceId, params: &SoundParams) {
        let clock = self.clock();
        if let Some(p) = self.voices.get_mut(&voice.0) {
            p.volume = params.volume;
            if let Some((gain, place)) = &p.nodes {
                set_params(gain, place, params);
            }
            set_rate(p, params.rate_in(&AudioFeatures::ALL), clock);
        }
    }

    fn set_voice_pitch(&mut self, voice: VoiceId, pitch: f32) {
        let clock = self.clock();
        if let Some(p) = self.voices.get_mut(&voice.0) {
            set_rate(p, AudioFeatures::ALL.clamp_pitch(pitch), clock);
        }
    }

    fn stop_voice(&mut self, voice: VoiceId) {
        if let Some(mut v) = self.voices.remove(&voice.0) {
            v.stop();
        }
    }

    fn voice_playing(&self, voice: VoiceId) -> bool {
        self.voices.get(&voice.0).is_some_and(|v| !v.ended())
    }

    fn voice_position(&self, voice: VoiceId) -> Option<f64> {
        let t = self.clock();
        let v = self.voices.get(&voice.0).filter(|v| !v.ended())?;
        Some(v.position(t))
    }

    fn set_voice_position(&mut self, voice: VoiceId, seconds: f64) -> bool {
        let t = self.clock();
        if seconds.is_infinite() {
            return false;
        }
        let Some(v) = self.voices.get_mut(&voice.0).filter(|v| !v.ended()) else {
            return false;
        };
        // NaN and before the start: the start.
        let seconds = seconds.max(0.0);
        if !v.looped && seconds >= v.length {
            self.stop_voice(voice);
            return true;
        }
        let at = if v.length > 0.0 {
            seconds % v.length
        } else {
            0.0
        };
        v.go_to(self.ctx.as_ref(), at, t);
        // A stream's first chunk now, not at the next frame.
        let input = v.input().cloned();
        if let (Some(ctx), Play::Stream(s), Some(input)) = (&self.ctx, &mut v.play, input) {
            pump(ctx, &input, s, &mut self.counters);
        }
        true
    }

    fn play_stinger(&mut self, music: MusicId) {
        if let Some(mut s) = self.stinger.take() {
            s.stop();
        }
        if let Some(bus) = self.music.get(&music.0).map(|c| c.bus) {
            // Stingers play at their bus's level, over the ducked track.
            let params = SoundParams::DEFAULT;
            self.stinger = self.start(true, music.0, Kind::Stinger, bus, &params, false);
        }
        self.apply_track_duck();
    }

    fn stinger_playing(&self) -> bool {
        self.stinger
            .as_ref()
            .is_some_and(|s| s.kind == Kind::Stinger && !s.ended())
    }

    fn set_music_volume(&mut self, volume: f32) {
        self.set_bus_volume(Bus::Music, volume);
    }

    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.buses.set_volume(bus, volume);
        self.apply_bus_gains();
    }

    fn bus_volume(&self, bus: Bus) -> f32 {
        self.buses.volume(bus)
    }

    fn set_bus_muted(&mut self, bus: Bus, muted: bool) {
        self.buses.set_muted(bus, muted);
        self.apply_bus_gains();
    }

    fn bus_muted(&self, bus: Bus) -> bool {
        self.buses.muted(bus)
    }

    fn set_duck(&mut self, rule: DuckRule) {
        self.buses.set_duck(rule);
        self.apply_bus_gains();
    }

    fn clear_ducks(&mut self) {
        self.buses.clear_ducks();
        self.apply_bus_gains();
    }

    fn bus_duck(&self, bus: Bus) -> f32 {
        self.buses.duck(bus)
    }

    fn audio_features(&self) -> AudioFeatures {
        AudioFeatures::ALL
    }

    fn pause_music(&mut self) {
        let t = self.clock();
        let ctx = self.ctx.as_ref();
        // A crossfade's old track has nothing to come back to; one that plays
        // on until a scheduled change does.
        let waits = self.change_at.is_some_and(|at| at > t);
        self.leaving.retain_mut(|(p, _)| {
            if waits && p.back.is_some() {
                p.music_held = true;
                p.sync_hold(ctx, t, t);
                true
            } else {
                p.stop();
                false
            }
        });
        for p in self.tracks.iter_mut() {
            p.music_held = true;
            p.sync_hold(ctx, t, t);
        }
    }

    fn resume_music(&mut self) {
        // Every layer from one context time: they stay in step.
        let t = self.clock();
        let when = t + if self.ctx.is_some() { START_DELAY } else { 0.0 };
        let ctx = self.ctx.as_ref();
        // What a change was to replace while it was held is not coming back.
        let passed = self.change_at.is_none_or(|at| at <= when);
        self.leaving.retain_mut(|(p, _)| {
            if p.music_held && passed {
                p.stop();
                return false;
            }
            p.music_held = false;
            p.sync_hold(ctx, t, when);
            true
        });
        for p in self.tracks.iter_mut() {
            p.music_held = false;
            p.sync_hold(ctx, t, when);
        }
    }

    fn music_paused(&self) -> bool {
        self.tracks.first().is_some_and(|p| p.music_held)
    }

    fn music_position(&self) -> Option<f32> {
        let t = self.clock();
        self.tracks
            .iter()
            .min_by_key(|p| p.layer)
            .map(|p| p.position(t) as f32)
    }

    fn crossfade_music(&mut self, music: MusicId, looped: bool, fade_ms: u32, sync: bool) {
        if !self.music.contains_key(&music.0) {
            return;
        }
        self.drop_waiting();
        let when = self.time_from(0.0);
        // In sync: where the old track will be when the new one starts.
        let offset = if sync { self.music_at(when) } else { 0.0 };
        let paused = self.music_paused();
        let fade = fade_ms as f64 / 1000.0;
        if fade_ms == 0 {
            self.stop_tracks();
        }
        for mut t in std::mem::take(&mut self.tracks) {
            if t.paused {
                t.stop();
            } else {
                t.ramp(when, 0.0, fade);
                self.leaving.push((t, when + fade));
            }
        }
        let level = if fade > 0.0 { 0.0 } else { 1.0 };
        if let Some(mut t) = self.start_track(music, looped, 0, level, offset, Some(when)) {
            if fade > 0.0 {
                t.ramp(when, 1.0, fade);
            }
            if paused {
                t.music_held = true;
                t.pause(when);
            }
            self.tracks.push(t);
        }
        self.apply_track_duck();
    }

    fn play_music_layers(&mut self, layers: &[MusicId], looped: bool) {
        self.crossfade_music_layers(layers, looped, 0);
    }

    fn crossfade_music_layers(&mut self, layers: &[MusicId], looped: bool, fade_ms: u32) {
        self.start_layers(layers, looped, None, fade_ms, false);
    }

    fn schedule_music_crossfade(
        &mut self,
        layers: &[MusicId],
        looped: bool,
        at: f64,
        fade_ms: u32,
        sync: bool,
    ) {
        if at.is_finite() || at.is_nan() {
            self.start_layers(layers, looped, Some(at), fade_ms, sync);
        }
    }

    fn cancel_music_change(&mut self) {
        self.drop_waiting();
    }

    fn set_music_layer(&mut self, layer: usize, gain: f32, fade_ms: u32) {
        let t = self.clock();
        let gain = if gain.is_nan() {
            0.0
        } else {
            gain.clamp(0.0, 1.0)
        };
        for p in self.tracks.iter_mut().filter(|p| p.layer as usize == layer) {
            // One that waits for its time ramps from its start.
            p.ramp(t.max(p.starts), gain, fade_ms as f64 / 1000.0);
        }
    }

    fn music_layer(&self, layer: usize) -> Option<f32> {
        let t = self.clock();
        self.tracks
            .iter()
            .find(|p| p.layer as usize == layer)
            .map(|p| p.level.at(t))
    }

    fn set_music_pan(&mut self, pan: f32) {
        let pan = if pan.is_nan() {
            0.0
        } else {
            pan.clamp(-1.0, 1.0)
        };
        self.music_pan = pan;
        self.place_tracks();
    }

    fn music_pan(&self) -> f32 {
        self.music_pan
    }

    fn set_music_width(&mut self, width: f32) {
        let width = if width.is_nan() {
            1.0
        } else {
            width.clamp(0.0, 1.0)
        };
        if width != self.music_width {
            self.music_width = width;
            self.place_tracks();
        }
    }

    fn music_width(&self) -> f32 {
        self.music_width
    }

    fn pause_bus(&mut self, bus: Bus) {
        self.buses.set_paused(bus, true);
        self.apply_bus_holds();
    }

    fn resume_bus(&mut self, bus: Bus) {
        self.buses.set_paused(bus, false);
        self.apply_bus_holds();
    }

    fn bus_paused(&self, bus: Bus) -> bool {
        self.buses.paused(bus)
    }

    fn set_bus_filter(&mut self, bus: Bus, filter: Option<BusFilter>) {
        self.filter_set[bus.index()] = filter;
        let Some((from, to)) = self.filter_ends(bus) else {
            return;
        };
        let Some(ctx) = &self.ctx else { return };
        let at = ctx.current_time();
        let nyquist = ctx.sample_rate() / 2.0;
        // A stage the filter doesn't use glides open: nothing cut.
        let high = filter.and_then(|f| f.high_pass_hz()).unwrap_or(0.0);
        let low = filter.and_then(|f| f.low_pass_hz()).unwrap_or(nyquist);
        let slot = bus.index();
        if self.filters[slot].is_none() {
            if filter.is_none() {
                return;
            }
            let (Ok(high_pass), Ok(low_pass)) =
                (ctx.create_biquad_filter(), ctx.create_biquad_filter())
            else {
                return;
            };
            high_pass.set_type(BiquadFilterType::Highpass);
            low_pass.set_type(BiquadFilterType::Lowpass);
            for node in [&high_pass, &low_pass] {
                node.q().set_value(BUTTERWORTH_Q_DB);
            }
            // Spliced in open (a pass-through), then glided to the setting.
            high_pass.frequency().set_value(0.0);
            low_pass.frequency().set_value(nyquist);
            let _ = from.disconnect();
            let _ = from.connect_with_audio_node(&high_pass);
            let _ = high_pass.connect_with_audio_node(&low_pass);
            let _ = low_pass.connect_with_audio_node(&to);
            self.filters[slot] = Some(FilterNodes {
                high_pass,
                low_pass,
                remove_at: None,
            });
        }
        if let Some(nodes) = self.filters[slot].as_mut() {
            let _ = nodes
                .high_pass
                .frequency()
                .set_target_at_time(high, at, GAIN_GLIDE);
            let _ = nodes
                .low_pass
                .frequency()
                .set_target_at_time(low, at, GAIN_GLIDE);
            nodes.remove_at = filter.is_none().then_some(at + FILTER_OPEN_AFTER);
        }
    }

    fn bus_filter(&self, bus: Bus) -> Option<BusFilter> {
        self.filter_set[bus.index()]
    }

    fn audio_stats(&self) -> AudioStats {
        let resident: usize = self
            .sounds
            .values()
            .chain(self.music.values())
            .map(Clip::bytes)
            .sum();
        let at = self.ctx.as_ref().map_or(0.0, |c| c.current_time());
        let (mut voices, mut streams, mut held, mut playing) = (0u16, 0u16, 0usize, 0u64);
        for p in self.playbacks() {
            voices += 1;
            if let Play::Stream(s) = &p.play {
                streams += 1;
                held += s.held();
                playing += if s.paused {
                    s.held_offset
                } else {
                    s.playing(at)
                } as u64;
            }
        }
        AudioStats {
            voices,
            streams,
            resident_bytes: resident as u32,
            stream_bytes: (held * 4) as u32,
            underruns: self.counters.underruns,
            streamed_frames: (self.counters.played + playing) as u32,
        }
    }
}
