//! cpal audio backend with a small software mixer.
//!
//! Sounds are mono `f32` sample buffers at the device sample rate (resampled
//! at load time); a stereo music track or stinger keeps two channels,
//! interleaved (ADR 0074). The mixer ([`mixer`]) is pure and unit-tested; cpal only
//! drains it. It mixes in **stereo**: every voice carries left/right gains
//! (volume + pan, [`trino_core::SoundParams::gains`]; on a stereo track they
//! are a balance: the left gain on its left channel, the right gain on its
//! right, neither moved into the other), music ducks while a
//! stinger plays, and voices have ids so games can steer them.
//!
//! **Buses** (issue #53): every voice plays on a [`trino_core::Bus`]; the
//! mixer's [`trino_core::BusMixer`] gives each bus its gain (master × bus ×
//! ducking, mutes) and advances the duck ramps by each buffer's length.
//!
//! **Pitch, music control and filters** (Bongo-Kart #175, #177): a voice
//! reads its samples at its own rate (linear interpolation between them);
//! music can pause, report its position, crossfade, play as layers that
//! fade in and out; a bus can go through a low-pass; a stereo track's sides
//! can close in on their average (issue #297). With none of them in
//! use the mix is the one before, sample for sample.
//!
//! **Baked sounds** come as `TSN2` blobs ([`PcAudio::upload_sound_blob`]):
//! PCM16 or Ogg Vorbis. Sounds are decoded once at load; anything marked
//! `stream` (music by default) keeps only its encoded bytes and plays
//! through [`stream`]: a worker thread decodes into a ring per playback, so
//! RAM stays flat however long the track.
//!
//! **The device** ([`output`]): one that goes away is replaced by the default
//! one, and everything goes on from the sample it had reached (issue #269).
//!
//! If no output device exists (common on CI runners) the backend degrades to
//! a silent no-op instead of failing — audio must never break a smoke test.

pub mod output;
pub mod stream;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use trino_core::{
    Audio, AudioFeatures, AudioStats, Bus, BusFilter, BusSettings, DuckRule, MAX_MUSIC_LAYERS,
    MusicId, SoundBlob, SoundCodec, SoundId, SoundParams, VoiceId,
};

use output::{DefaultDevice, Output, OutputDevice};
use stream::{Job, StreamSource, Streamer};

pub mod mixer {
    //! Pure stereo mixer (unit-tested without an audio device).

    use std::sync::Arc;

    use trino_core::{Bus, BusFilter, BusMixer, BusSet};

    use super::stream::Ring;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Kind {
        Sfx,
        Music,
        Stinger,
    }

    /// A voice's samples: in memory, or a stream's ring.
    pub enum Source {
        Pcm(Arc<Vec<f32>>),
        /// 16-bit samples and what one unit is worth (a decoded clip,
        /// [`super::ClipDecoder`]).
        Pcm16(Arc<Vec<i16>>, f32),
        Stream(Arc<Ring>),
    }

    impl Source {
        /// Samples in memory (every channel counted); `None` for a stream.
        fn len(&self) -> Option<usize> {
            match self {
                Source::Pcm(d) => Some(d.len()),
                Source::Pcm16(d, _) => Some(d.len()),
                Source::Stream(_) => None,
            }
        }
    }

    /// A sample as the mixer adds it, before its clip's scale.
    trait Sample: Copy {
        fn value(self) -> f32;
    }

    impl Sample for f32 {
        fn value(self) -> f32 {
            self
        }
    }

    impl Sample for i16 {
        fn value(self) -> f32 {
            self as f32
        }
    }

    /// A gain that glides to a target over a number of output frames
    /// (music layers and crossfades, Bongo-Kart #177).
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Ramp {
        pub value: f32,
        pub target: f32,
        /// Change per output frame (always toward the target).
        step: f32,
    }

    impl Ramp {
        pub const ONE: Ramp = Ramp {
            value: 1.0,
            target: 1.0,
            step: 0.0,
        };

        pub fn at(value: f32) -> Ramp {
            Ramp {
                value,
                target: value,
                step: 0.0,
            }
        }

        /// Glide to `target` over `frames` (at once for 0).
        pub fn to(&mut self, target: f32, frames: usize) {
            self.target = target;
            if frames == 0 {
                self.value = target;
                self.step = 0.0;
            } else {
                self.step = (target - self.value).abs() / frames as f32;
            }
        }

        pub fn still(&self) -> bool {
            self.value == self.target
        }

        /// The value after `frames` more frames.
        fn advance(&mut self, frames: usize) -> f32 {
            if !self.still() {
                let d = self.step * frames as f32;
                self.value = if self.value < self.target {
                    (self.value + d).min(self.target)
                } else {
                    (self.value - d).max(self.target)
                };
            }
            self.value
        }
    }

    pub struct Voice {
        pub id: u32,
        pub source: Source,
        /// Channels its samples hold: 1, or 2 interleaved.
        pub channels: usize,
        /// Where it reads its frames: a whole index at pitch 1, between two
        /// frames while pitched (#175: linear interpolation).
        pub pos: f64,
        /// Its pitch ([`trino_core::SoundParams::rate`]); streams ignore it.
        pub rate: f32,
        pub looped: bool,
        pub kind: Kind,
        pub bus: Bus,
        /// Left / right gains.
        pub gains: (f32, f32),
        /// Music: its layer's gain and crossfade (1 for everything else).
        pub level: Ramp,
        /// Music in two channels: how far apart its sides are (1: as they
        /// are, 0: their average on both).
        pub width: Ramp,
        /// Music: held by `pause_music` (nothing read, nothing mixed).
        pub paused: bool,
        /// Music: the layer it is (0 for a lone track).
        pub layer: u8,
        /// Music: fading out (a crossfade's old track), dropped at silence.
        pub leaving: bool,
        /// Frames it has read (a stream's position).
        pub played: u64,
        /// Its length in output frames, when known (a loop's position wraps).
        pub length: Option<u64>,
        /// The clip it plays: what a stream is opened from again to go to
        /// another position (#269).
        pub(super) clip: Option<super::Clip>,
        /// The frame of the mixer's clock ([`Mixer::clock`]) it was
        /// scheduled at (0: at once).
        pub start: u64,
        /// Music a scheduled change takes over from: the frame it leaves at
        /// and the frames of its fade (0: it ends there). Until then it
        /// plays on, and the change can still be called off.
        pub leaves: Option<(u64, usize)>,
    }

    impl Voice {
        /// A voice over mono samples in memory.
        pub fn pcm(
            id: u32,
            data: Arc<Vec<f32>>,
            looped: bool,
            kind: Kind,
            bus: Bus,
            gains: (f32, f32),
        ) -> Voice {
            let length = Some(data.len() as u64);
            Voice::new(id, Source::Pcm(data), looped, kind, bus, gains, length)
        }

        pub fn new(
            id: u32,
            source: Source,
            looped: bool,
            kind: Kind,
            bus: Bus,
            gains: (f32, f32),
            length: Option<u64>,
        ) -> Voice {
            let channels = match &source {
                Source::Stream(r) => r.channels(),
                Source::Pcm(_) | Source::Pcm16(..) => 1,
            };
            Voice {
                id,
                source,
                channels,
                pos: 0.0,
                rate: 1.0,
                looped,
                kind,
                bus,
                gains,
                level: Ramp::ONE,
                width: Ramp::ONE,
                paused: false,
                layer: 0,
                leaving: false,
                played: 0,
                length,
                clip: None,
                start: 0,
                leaves: None,
            }
        }

        /// The same voice over `channels` interleaved channels in memory (a
        /// stream's come from its ring).
        pub fn with_channels(mut self, channels: usize) -> Voice {
            if let Some(n) = self.source.len() {
                self.channels = channels.max(1);
                self.length = Some((n / self.channels) as u64);
            }
            self
        }

        /// Frames of samples in memory (0 for a stream).
        fn frames(&self) -> usize {
            self.source.len().unwrap_or(0) / self.channels
        }

        fn over(&self) -> bool {
            let silent = self.level.value <= 0.0 && self.level.still();
            if self.leaving && self.leaves.is_none() && silent {
                return true;
            }
            match &self.source {
                Source::Pcm(_) | Source::Pcm16(..) => {
                    !self.looped && self.pos >= self.frames() as f64
                }
                Source::Stream(r) => r.done(),
            }
        }

        /// Output frames into the track (a loop wraps).
        pub fn at(&self) -> u64 {
            let at = match &self.source {
                Source::Pcm(_) | Source::Pcm16(..) => self.pos as u64,
                Source::Stream(_) => self.played,
            };
            match self.length {
                Some(n) if n > 0 && self.looped => at % n,
                Some(n) => at.min(n),
                None => at,
            }
        }

        /// Seconds into the track (a loop wraps), at `rate` output samples
        /// per second.
        pub fn seconds(&self, rate: u32) -> f32 {
            self.at() as f32 / rate.max(1) as f32
        }

        /// Go to output frame `frame` of its samples in memory (a loop wraps,
        /// a one-shot past its end is over).
        pub fn seek(&mut self, frame: u64) {
            let n = self.length.unwrap_or(0);
            self.pos = if self.looped {
                frame.checked_rem(n).unwrap_or(0)
            } else {
                frame.min(n)
            } as f64;
        }

        /// Its samples were opened at frame `skip`; `late` more have passed.
        pub fn start_from(&mut self, skip: u64, late: u64) {
            match &self.source {
                Source::Pcm(_) | Source::Pcm16(..) => {
                    self.pos = (skip % self.length.unwrap_or(0).max(1)) as f64;
                }
                Source::Stream(_) => self.played = skip,
            }
            if late > 0 {
                self.skip(late, &mut Vec::new());
            }
        }

        /// Move on `frames` output frames without mixing them (a voice
        /// started a little late, in step with the one it replaces).
        pub fn skip(&mut self, frames: u64, scratch: &mut Vec<f32>) {
            match &self.source {
                Source::Pcm(_) | Source::Pcm16(..) if self.frames() > 0 => {
                    let len = self.frames() as f64;
                    let to = self.pos + frames as f64;
                    self.pos = if self.looped { to % len } else { to.min(len) };
                }
                Source::Pcm(_) | Source::Pcm16(..) => {}
                Source::Stream(ring) => {
                    let mut left = frames as usize * self.channels;
                    scratch.resize(4096, 0.0);
                    while left > 0 {
                        let n = ring.pop(&mut scratch[..left.min(4096)]);
                        if n == 0 {
                            break;
                        }
                        left -= n;
                        self.played += (n / self.channels) as u64;
                    }
                }
            }
        }

        /// Mix into `out` (stereo pairs) with gains `gl`, `gr`, scaled from
        /// `k0` to `k1` across the buffer (a ramp; 1 to 1 adds nothing).
        fn mix_into(
            &mut self,
            out: &mut [f32],
            (gl, gr): (f32, f32),
            (k0, k1): (f32, f32),
            scratch: &mut Vec<f32>,
        ) -> (u64, bool) {
            let frames = out.len() / 2;
            let w0 = self.width.value;
            let w1 = self.width.advance(frames);
            let narrows = w0 != 1.0 || w1 != 1.0;
            // Width 1 passes the sides on untouched, to the bit.
            let sides = |i: usize, [l, r]: [f32; 2]| {
                if narrows {
                    let w = w0 + (w1 - w0) * (i as f32 / frames.max(1) as f32);
                    let (own, other) = ((1.0 + w) * 0.5, (1.0 - w) * 0.5);
                    [l * own + r * other, r * own + l * other]
                } else {
                    [l, r]
                }
            };
            let ramp = k0 != 1.0 || k1 != 1.0;
            let gain = |i: usize| {
                if ramp {
                    k0 + (k1 - k0) * (i as f32 / frames.max(1) as f32)
                } else {
                    1.0
                }
            };
            match &self.source {
                Source::Pcm(data) => {
                    self.pos = if self.channels == 2 {
                        self.read_stereo(data, out, (gl, gr), gain, sides)
                    } else {
                        self.read_mono(data, out, (gl, gr), ramp, gain)
                    };
                    (0, false)
                }
                Source::Pcm16(data, scale) => {
                    // The clip's scale goes with its gains, once a buffer.
                    let gains = (gl * scale, gr * scale);
                    self.pos = if self.channels == 2 {
                        self.read_stereo(data, out, gains, gain, sides)
                    } else {
                        self.read_mono(data, out, gains, ramp, gain)
                    };
                    (0, false)
                }
                Source::Stream(ring) => {
                    let want = frames * self.channels;
                    scratch.resize(want, 0.0);
                    let n = ring.pop(&mut scratch[..want]);
                    let pairs = out.as_chunks_mut::<2>().0.iter_mut();
                    if self.channels == 2 {
                        let read = scratch[..n].as_chunks::<2>().0;
                        for (i, (frame, s)) in pairs.zip(read).enumerate() {
                            let k = gain(i);
                            let s = sides(i, *s);
                            frame[0] += s[0] * k * gl;
                            frame[1] += s[1] * k * gr;
                        }
                    } else {
                        for (i, (frame, s)) in pairs.zip(&scratch[..n]).enumerate() {
                            let s = s * gain(i);
                            frame[0] += s * gl;
                            frame[1] += s * gr;
                        }
                    }
                    let n = n / self.channels;
                    self.played += n as u64;
                    let under = n < frames && !ring.finished();
                    (n as u64, under)
                }
            }
        }

        /// Mix interleaved stereo samples in memory; where it stopped.
        fn read_stereo<S: Sample>(
            &self,
            data: &[S],
            out: &mut [f32],
            (gl, gr): (f32, f32),
            gain: impl Fn(usize) -> f32,
            sides: impl Fn(usize, [f32; 2]) -> [f32; 2],
        ) -> f64 {
            let data = data.as_chunks::<2>().0;
            let len = data.len();
            let step = self.rate as f64;
            let mut pos = self.pos;
            for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                if pos >= len as f64 {
                    if self.looped && len > 0 {
                        pos %= len as f64;
                    } else {
                        break;
                    }
                }
                let at = pos as usize;
                let frac = (pos - at as f64) as f32;
                let [mut l, mut r] = data[at].map(S::value);
                // Pitch 1 reads whole frames: nothing to blend.
                if frac != 0.0 {
                    let b = match data.get(at + 1) {
                        Some(b) => b.map(S::value),
                        None if self.looped => data[0].map(S::value),
                        None => [l, r],
                    };
                    l += (b[0] - l) * frac;
                    r += (b[1] - r) * frac;
                }
                let k = gain(i);
                let [l, r] = sides(i, [l, r]);
                frame[0] += l * gl * k;
                frame[1] += r * gr * k;
                pos += step;
            }
            pos
        }

        /// Mix mono samples in memory; where it stopped.
        fn read_mono<S: Sample>(
            &self,
            data: &[S],
            out: &mut [f32],
            (gl, gr): (f32, f32),
            ramp: bool,
            gain: impl Fn(usize) -> f32,
        ) -> f64 {
            let len = data.len();
            if self.rate == 1.0 && self.pos.fract() == 0.0 {
                // Pitch 1: one sample per frame, as before #175.
                let mut cursor = self.pos as usize;
                for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    if cursor >= len {
                        if self.looped && len > 0 {
                            cursor = 0;
                        } else {
                            break;
                        }
                    }
                    let s = data[cursor].value();
                    if ramp {
                        let k = gain(i);
                        frame[0] += s * gl * k;
                        frame[1] += s * gr * k;
                    } else {
                        frame[0] += s * gl;
                        frame[1] += s * gr;
                    }
                    cursor += 1;
                }
                cursor as f64
            } else {
                let step = self.rate as f64;
                let mut pos = self.pos;
                for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    if pos >= len as f64 {
                        if self.looped && len > 0 {
                            pos %= len as f64;
                        } else {
                            break;
                        }
                    }
                    let at = pos as usize;
                    let frac = (pos - at as f64) as f32;
                    let a = data[at].value();
                    let b = match data.get(at + 1) {
                        Some(b) => b.value(),
                        None if self.looped => data[0].value(),
                        None => a,
                    };
                    let s = (a + (b - a) * frac) * gain(i);
                    frame[0] += s * gl;
                    frame[1] += s * gr;
                    pos += step;
                }
                pos
            }
        }
    }

    impl Drop for Voice {
        fn drop(&mut self) {
            // A stopped or finished stream lets its decoder go.
            if let Source::Stream(r) = &self.source {
                r.close();
            }
        }
    }

    /// Which side of its corner a [`Stage`] passes.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Pass {
        Low,
        High,
    }

    /// One 12 dB/octave stage of a bus filter (#177, #198): an
    /// RBJ biquad, Q = 1/√2, one state per channel (direct form I). An off
    /// stage passes the signal and keeps its history as that signal, so
    /// switching it on later starts from what is playing, not from silence.
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Stage {
        /// `None`: off.
        on: Option<(Pass, f32)>,
        b: [f32; 3],
        a: [f32; 2],
        /// Per channel: the last two inputs and outputs.
        x: [[f32; 2]; 2],
        y: [[f32; 2]; 2],
    }

    impl Stage {
        const OFF: Stage = Stage {
            on: None,
            b: [1.0, 0.0, 0.0],
            a: [0.0, 0.0],
            x: [[0.0; 2]; 2],
            y: [[0.0; 2]; 2],
        };

        /// Set the corner (or switch off), keeping the state: no click while
        /// a cutoff glides.
        fn tune(&mut self, on: Option<(Pass, f32)>, rate: u32) {
            self.on = on;
            let Some((pass, hz)) = on else { return };
            let rate = rate.max(1) as f32;
            let fc = hz.min(rate * 0.45);
            let w0 = core::f32::consts::TAU * fc / rate;
            let (sin, cos) = w0.sin_cos();
            let alpha = sin / (2.0 * core::f32::consts::FRAC_1_SQRT_2);
            let a0 = 1.0 + alpha;
            self.b = match pass {
                Pass::Low => {
                    let b1 = (1.0 - cos) / a0;
                    [b1 * 0.5, b1, b1 * 0.5]
                }
                Pass::High => {
                    let b1 = (1.0 + cos) / a0;
                    [b1 * 0.5, -b1, b1 * 0.5]
                }
            };
            self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
        }

        /// Filter interleaved stereo in place.
        fn run(&mut self, buf: &mut [f32]) {
            if self.on.is_none() {
                // Off: the history follows the signal (its last two frames).
                let frames = buf.len() / 2;
                for c in 0..2 {
                    if frames == 0 {
                        break;
                    }
                    let last = buf[(frames - 1) * 2 + c];
                    let before = if frames >= 2 {
                        buf[(frames - 2) * 2 + c]
                    } else {
                        self.x[c][0]
                    };
                    self.x[c] = [last, before];
                    self.y[c] = [last, before];
                }
                return;
            }
            for frame in buf.as_chunks_mut::<2>().0 {
                for (c, s) in frame.iter_mut().enumerate() {
                    let (x, y) = (&mut self.x[c], &mut self.y[c]);
                    let out = self.b[0] * *s + self.b[1] * x[0] + self.b[2] * x[1]
                        - self.a[0] * y[0]
                        - self.a[1] * y[1];
                    x[1] = x[0];
                    x[0] = *s;
                    y[1] = y[0];
                    // Flush denormals: a silent tail must not cost CPU.
                    y[0] = if out.abs() < 1e-20 { 0.0 } else { out };
                    *s = y[0];
                }
            }
        }
    }

    /// A bus filter's two stages: the high-pass, then the low-pass.
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Chain {
        hp: Stage,
        lp: Stage,
    }

    impl Chain {
        const OFF: Chain = Chain {
            hp: Stage::OFF,
            lp: Stage::OFF,
        };

        fn tune(&mut self, filter: Option<BusFilter>, rate: u32) {
            let hp = filter.and_then(|f| f.high_pass_hz());
            let lp = filter.and_then(|f| f.low_pass_hz());
            self.hp.tune(hp.map(|hz| (Pass::High, hz)), rate);
            self.lp.tune(lp.map(|hz| (Pass::Low, hz)), rate);
        }

        /// Which stages are on (what a retune that changes it fades).
        fn shape(&self) -> (bool, bool) {
            (self.hp.on.is_some(), self.lp.on.is_some())
        }

        fn run(&mut self, buf: &mut [f32]) {
            self.hp.run(buf);
            self.lp.run(buf);
        }
    }

    /// Milliseconds the music takes to a new width: no click.
    pub const WIDTH_GLIDE_MS: u32 = 10;

    /// Milliseconds a filter takes to fade between two shapes.
    pub const FILTER_FADE_MS: u32 = 5;

    /// A bus's filter (#177, #198): the chain the game asked for,
    /// and while it changes shape (a low-pass becomes a band-pass, a filter
    /// goes on or off) the old chain, still running, cross-faded into the new
    /// one over [`FILTER_FADE_MS`]: no click. A cutoff that only moves keeps
    /// its state and glides, with no fade.
    #[derive(Clone, PartialEq, Debug)]
    pub struct BusFilterState {
        /// What the game asked for (`None` once taken off, while the old
        /// chain fades out).
        pub filter: Option<BusFilter>,
        cur: Chain,
        old: Option<Chain>,
        /// Frames of the fade left, and in all.
        left: usize,
        total: usize,
        /// Audio went through it (a filter taken off before any is gone at
        /// once: the bus mixes as it did before).
        ran: bool,
        scratch: Vec<f32>,
    }

    impl BusFilterState {
        /// A filter that fades in from the unfiltered bus.
        pub fn new(filter: BusFilter, rate: u32) -> BusFilterState {
            let mut cur = Chain::OFF;
            cur.tune(Some(filter), rate);
            BusFilterState {
                filter: Some(filter),
                cur,
                old: Some(Chain::OFF),
                left: fade_frames(rate),
                total: fade_frames(rate),
                ran: false,
                scratch: Vec::new(),
            }
        }

        /// A new setting (`None`: taking it off).
        pub fn set(&mut self, filter: Option<BusFilter>, rate: u32) {
            let mut next = self.cur;
            next.tune(filter, rate);
            if next.shape() != self.cur.shape() {
                // Another shape: the old chain plays out while the new one
                // fades in (one already fading keeps its own old chain).
                if self.old.is_none() {
                    self.old = Some(self.cur);
                    self.left = fade_frames(rate);
                    self.total = self.left;
                }
            }
            self.cur = next;
            self.filter = filter;
        }

        /// Nothing left to do: taken off and faded out.
        pub fn gone(&self) -> bool {
            self.filter.is_none() && (self.old.is_none() || !self.ran)
        }

        /// Filter interleaved stereo in place (also on silence: what played
        /// rings out).
        pub fn run(&mut self, buf: &mut [f32]) {
            self.ran = true;
            let Some(old) = self.old.as_mut() else {
                self.cur.run(buf);
                return;
            };
            self.scratch.clear();
            self.scratch.extend_from_slice(buf);
            old.run(&mut self.scratch);
            self.cur.run(buf);
            let frames = buf.len() / 2;
            let total = self.total.max(1) as f32;
            for i in 0..frames {
                let done = self.total - self.left.min(self.total) + i;
                let t = (done as f32 / total).min(1.0);
                for c in 0..2 {
                    let (wet, dry) = (buf[i * 2 + c], self.scratch[i * 2 + c]);
                    buf[i * 2 + c] = dry + (wet - dry) * t;
                }
            }
            self.left = self.left.saturating_sub(frames);
            if self.left == 0 {
                self.old = None;
            }
        }
    }

    fn fade_frames(rate: u32) -> usize {
        (rate as u64 * FILTER_FADE_MS as u64 / 1000).max(1) as usize
    }

    /// Music level while a stinger plays.
    pub const DUCK: f32 = 0.3;

    /// The voices and the buses, mixed into interleaved stereo.
    pub struct Mixer {
        pub voices: Vec<Voice>,
        pub buses: BusMixer,
        pub rate: u32,
        /// Frames mixed so far.
        pub clock: u64,
        /// Stream buffers found empty while their decoder was still going.
        pub underruns: u32,
        /// Frames the streams delivered.
        pub streamed: u64,
        /// A filter per bus (`None`: the bus mixes straight into the
        /// output, as before #177).
        pub filters: [Option<BusFilterState>; Bus::COUNT],
        scratch: Vec<f32>,
        /// Each filtered bus's voices, before its filter.
        bus_bufs: [Vec<f32>; Bus::COUNT],
    }

    impl Mixer {
        pub fn new(rate: u32) -> Self {
            Mixer {
                voices: Vec::new(),
                buses: BusMixer::new(),
                rate: rate.max(1),
                clock: 0,
                underruns: 0,
                streamed: 0,
                filters: std::array::from_fn(|_| None),
                scratch: Vec::new(),
                bus_bufs: Default::default(),
            }
        }

        /// The buses something plays on (not the paused: a held bus sounds
        /// nothing, so it ducks nothing; nor those waiting for their time).
        pub fn sounding(&self) -> BusSet {
            let mut s = BusSet::EMPTY;
            for v in &self.voices {
                if !v.paused && !self.buses.held(v.bus) && v.start <= self.clock {
                    s.insert(v.bus);
                }
            }
            s
        }

        /// Put a filter on `bus`, retune it or take it off. A filter that
        /// changes shape or goes on or off fades ([`FILTER_FADE_MS`]).
        pub fn set_filter(&mut self, bus: Bus, filter: Option<BusFilter>) {
            let rate = self.rate;
            let slot = &mut self.filters[bus.index()];
            match (filter, slot.as_mut()) {
                (None, None) => {}
                (None, Some(f)) => {
                    f.set(None, rate);
                    if f.gone() {
                        *slot = None;
                    }
                }
                (Some(filter), Some(f)) => f.set(Some(filter), rate),
                (Some(filter), None) => *slot = Some(BusFilterState::new(filter, rate)),
            }
        }

        /// Mix every voice into interleaved stereo `out` (`[l, r, l, r,
        /// ...]`): advance the duck ramps by its length, apply each bus's
        /// gain (and filter), advance cursors, drop finished voices, clamp
        /// to -1..1.
        pub fn mix(&mut self, out: &mut [f32]) {
            let frames = out.len() / 2;
            let sounding = self.sounding();
            self.buses
                .update(frames as f32 / self.rate as f32, sounding);
            let gains = self.buses.gains();
            out.fill(0.0);
            let ducked = self
                .voices
                .iter()
                .any(|v| v.kind == Kind::Stinger && !self.buses.held(v.bus));
            let begin = self.clock;
            self.clock += frames as u64;
            // Voices in their order, straight into `out` (the order and the
            // sums of before #177), except those on a filtered bus: into
            // the bus's buffer, filtered and added after.
            let mut filtered = [false; Bus::COUNT];
            for b in Bus::ALL {
                filtered[b.index()] = b != Bus::Master && self.filters[b.index()].is_some();
                let buf = &mut self.bus_bufs[b.index()];
                if filtered[b.index()] {
                    buf.clear();
                    buf.resize(out.len(), 0.0);
                } else {
                    buf.clear();
                }
            }
            for voice in self.voices.iter_mut() {
                // Held by `pause_music` or by its bus: nothing read, nothing
                // mixed, the cursor stays.
                if voice.paused || self.buses.held(voice.bus) {
                    continue;
                }
                // The part of this buffer it plays in (all of it, unless it
                // was scheduled to start or end inside).
                let from = voice.start.saturating_sub(begin).min(frames as u64) as usize;
                // And where in it a scheduled change takes over from it.
                let leaves = voice.leaves.filter(|(at, _)| *at < self.clock);
                let cut = leaves.map_or(frames, |(at, _)| at.saturating_sub(begin) as usize);
                let k = gains[voice.bus.index()]
                    * if voice.kind == Kind::Music && ducked {
                        DUCK
                    } else {
                        1.0
                    };
                let (gl, gr) = (voice.gains.0 * k, voice.gains.1 * k);
                for (a, b) in [(from, cut), (cut.max(from), frames)] {
                    if b == frames
                        && let Some((_, fade)) = leaves
                        && voice.leaves.take().is_some()
                    {
                        voice.level.to(0.0, fade);
                        if fade == 0 {
                            break;
                        }
                    }
                    if a >= b {
                        continue;
                    }
                    let k0 = voice.level.value;
                    let k1 = voice.level.advance(b - a);
                    let target: &mut [f32] = if filtered[voice.bus.index()] {
                        &mut self.bus_bufs[voice.bus.index()]
                    } else {
                        &mut *out
                    };
                    let (n, under) = voice.mix_into(
                        &mut target[a * 2..b * 2],
                        (gl, gr),
                        (k0, k1),
                        &mut self.scratch,
                    );
                    self.streamed += n;
                    if under {
                        self.underruns += 1;
                    }
                }
            }
            for b in Bus::ALL {
                if !filtered[b.index()] {
                    continue;
                }
                let slot = &mut self.filters[b.index()];
                if let Some(f) = slot.as_mut() {
                    // Run on silence too: what played rings out.
                    let buf = &mut self.bus_bufs[b.index()];
                    f.run(buf);
                    for (o, s) in out.iter_mut().zip(buf.iter()) {
                        *o += s;
                    }
                    if f.gone() {
                        *slot = None;
                    }
                }
            }
            let master = &mut self.filters[Bus::Master.index()];
            if let Some(f) = master.as_mut() {
                f.run(out);
                if f.gone() {
                    *master = None;
                }
            }
            let clock = self.clock;
            // One held through the time it had to leave at never comes back.
            let gone = |v: &Voice| v.leaves.is_some_and(|(at, _)| at < clock);
            self.voices.retain(|v| !v.over() && !gone(v));
            for slot in out.iter_mut() {
                *slot = slot.clamp(-1.0, 1.0);
            }
        }
    }
}

use mixer::{Kind, Mixer, Ramp, Source, Voice};

/// What the PC mixer does ([`AudioFeatures::ALL`]).
const FEATURES: AudioFeatures = AudioFeatures::ALL;

/// Something to play ([`PcAudio::source`]).
struct Playable {
    source: Source,
    /// Its length in output frames, when known.
    length: Option<u64>,
    channels: usize,
    clip: Clip,
}

struct Shared {
    mixer: Mixer,
    next_id: u32,
    /// The music's pan ([`Audio::set_music_pan`]): new tracks start there.
    music_pan: f32,
    /// And its width ([`Audio::set_music_width`]).
    music_width: f32,
}

impl Shared {
    fn new_id(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.next_id
    }

    fn push(
        &mut self,
        playable: Playable,
        looped: bool,
        kind: Kind,
        bus: Bus,
        gains: (f32, f32),
    ) -> &mut Voice {
        let id = self.new_id();
        let Playable {
            source,
            length,
            channels,
            clip,
        } = playable;
        let mut v =
            Voice::new(id, source, looped, kind, bus, gains, length).with_channels(channels);
        v.clip = Some(clip);
        if kind == Kind::Music {
            v.width = Ramp::at(self.music_width);
        }
        self.mixer.voices.push(v);
        self.mixer.voices.last_mut().expect("just pushed")
    }

    /// The frame of the mixer's clock nearest to `at` seconds, the next one
    /// to mix when that has passed (or is no time).
    fn frame_at(&self, at: f64) -> u64 {
        ((at * self.mixer.rate as f64).round() as u64).max(self.mixer.clock)
    }

    /// Call off the music change still waiting for its time, if any: its
    /// tracks go, and what they were to replace is the music again.
    fn drop_waiting(&mut self) {
        let clock = self.mixer.clock;
        self.mixer.voices.retain(|v| {
            let waits = v.start > 0 && v.start >= clock;
            v.kind != Kind::Music || v.leaving || !waits
        });
        for v in self.mixer.voices.iter_mut() {
            if v.leaves.take().is_some() {
                v.leaving = false;
            }
        }
    }

    /// Where the music's first layer will be at frame `start` of the mixer's
    /// clock (0: now), and its length: what a change in sync starts from.
    fn music_at(&mut self, start: u64) -> Option<(u64, Option<u64>)> {
        let ahead = start.saturating_sub(self.mixer.clock);
        let v = self.music().min_by_key(|v| v.layer)?;
        let (at, length, looped) = (v.at(), v.length, v.looped);
        let stands = v.paused;
        let bus = v.bus;
        let at = if stands || self.mixer.buses.held(bus) {
            at
        } else {
            at + ahead
        };
        Some(match length {
            Some(n) if n > 0 && looped => (at % n, length),
            _ => (at, length),
        })
    }

    /// Left and right gains of a music track at the music's pan.
    fn music_gains(&self) -> (f32, f32) {
        SoundParams {
            pan: self.music_pan,
            ..SoundParams::DEFAULT
        }
        .gains()
    }

    /// The music's voices still playing (not a crossfade's old track).
    fn music(&mut self) -> impl Iterator<Item = &mut Voice> {
        self.mixer
            .voices
            .iter_mut()
            .filter(|v| v.kind == Kind::Music && !v.leaving)
    }
}

/// Frames the device mixed between two looks at one track ([`Shared::music_at`]:
/// a position and the length it wraps at).
fn late(then: Option<(u64, Option<u64>)>, now: Option<(u64, Option<u64>)>) -> u64 {
    match (then, now) {
        (Some((a, _)), Some((b, len))) => match len {
            Some(n) if n > 0 && b < a => b + n - a,
            _ => b.saturating_sub(a),
        },
        _ => 0,
    }
}

/// Output frames in `ms` milliseconds at `rate`.
fn frames_of(ms: u32, rate: u32) -> usize {
    (ms as u64 * rate as u64 / 1000) as usize
}

/// Most simultaneous steerable voices (like a console mixer's channels).
const MAX_VOICES: usize = 24;

/// A loaded sound or track.
#[derive(Clone)]
enum ClipData {
    /// Decoded, at the device rate: the samples (interleaved) and how many
    /// channels they hold.
    Pcm(Arc<Vec<f32>>, usize),
    /// Decoded from a bake and kept in 16 bits (half the memory), with what
    /// one unit is worth ([`to_16`]).
    Pcm16(Arc<Vec<i16>>, f32, usize),
    /// Kept encoded, decoded as it plays.
    Stream(StreamSource),
}

#[derive(Clone)]
struct Clip {
    data: ClipData,
    bus: Bus,
}

impl Clip {
    fn bytes(&self) -> usize {
        match &self.data {
            ClipData::Pcm(d, _) => d.len() * 4,
            ClipData::Pcm16(d, ..) => d.len() * 2,
            ClipData::Stream(s) => s.bytes(),
        }
    }
}

/// Decodes baked sounds away from the mixer ([`PcAudio::decoder`]): it holds
/// the device's rate alone, so any thread can use a copy.
#[derive(Clone, Copy, Debug)]
pub struct ClipDecoder {
    sample_rate: u32,
}

/// A clip ready to play ([`ClipDecoder::decode`]).
pub struct DecodedClip(Clip);

impl DecodedClip {
    /// `channels` interleaved channels (1 or 2) already at the device rate.
    pub fn pcm(samples: Vec<f32>, channels: usize, bus: Bus) -> Self {
        DecodedClip(Clip {
            data: ClipData::Pcm(Arc::new(samples), channels.clamp(1, 2)),
            bus,
        })
    }

    /// Its samples at the device's rate (interleaved when stereo); `None`
    /// for one that streams.
    pub fn samples(&self) -> Option<Vec<f32>> {
        match &self.0.data {
            ClipData::Pcm(d, _) => Some(d.to_vec()),
            ClipData::Pcm16(d, scale, _) => Some(d.iter().map(|&s| s as f32 * scale).collect()),
            ClipData::Stream(_) => None,
        }
    }

    /// Channels it plays: 1, or 2 for a stereo track.
    pub fn channels(&self) -> usize {
        match &self.0.data {
            ClipData::Pcm(_, c) | ClipData::Pcm16(_, _, c) => *c,
            ClipData::Stream(s) => s.channels(),
        }
    }
}

impl ClipDecoder {
    /// Parse a `TSN2` blob; decode it and resample it to the device's rate
    /// unless it streams.
    pub fn decode(&self, blob: &[u8]) -> Result<DecodedClip, String> {
        let b = SoundBlob::parse(blob).map_err(String::from)?;
        let channels = b.channels as usize;
        let data = match (b.codec, b.stream) {
            (SoundCodec::Vorbis, true) => ClipData::Stream(StreamSource::Vorbis {
                bytes: b.payload.into(),
                frames: b.frames as usize,
                channels,
            }),
            (SoundCodec::Pcm16, true) => ClipData::Stream(StreamSource::Pcm {
                rate: b.sample_rate,
                data: Arc::new(pcm16(b.payload)),
                channels,
            }),
            (codec, false) => {
                let (rate, mut samples) =
                    decode_blob_limit(codec, b.sample_rate, channels, b.payload, usize::MAX)?;
                samples.truncate((b.frames as usize).saturating_mul(channels));
                let samples = resample_channels(&samples, channels, rate, self.sample_rate);
                let (samples, scale) = to_16(&samples);
                ClipData::Pcm16(Arc::new(samples), scale, channels)
            }
        };
        Ok(DecodedClip(Clip { data, bus: b.bus }))
    }
}

pub struct PcAudio {
    shared: Arc<Mutex<Shared>>,
    sounds: HashMap<u32, Clip>,
    music: HashMap<u32, Clip>,
    sample_rate: u32,
    /// The decoder thread; `None` offline, where [`PcAudio::render`] fills
    /// the streams itself.
    streamer: Option<Streamer>,
    inline_jobs: Vec<Job>,
    /// The device and the thread that holds it; `None` offline and silent.
    output: Option<Output>,
}

impl PcAudio {
    /// The system's default output. When it goes away in the middle of a game
    /// the default output is opened again, and what played goes on from where
    /// it was ([`output`]).
    pub fn new() -> Self {
        Self::with_device(DefaultDevice)
    }

    /// Over any [`OutputDevice`] (a test's stands for the hardware).
    pub fn with_device(device: impl OutputDevice) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            mixer: Mixer::new(44_100),
            next_id: 0,
            music_pan: 0.0,
            music_width: 1.0,
        }));

        let (output, sample_rate) = match Output::start(device, shared.clone()) {
            Some((output, rate)) => (Some(output), rate),
            None => {
                eprintln!("trino-audio: no output device, running silent");
                (None, 44_100)
            }
        };
        if let Ok(mut s) = shared.lock() {
            s.mixer.rate = sample_rate;
        }

        PcAudio {
            shared,
            sounds: HashMap::new(),
            music: HashMap::new(),
            sample_rate,
            streamer: Some(Streamer::spawn()),
            inline_jobs: Vec::new(),
            output,
        }
    }

    /// No device and no threads: [`PcAudio::render`] pulls the mix (tests,
    /// tools that write the output to a file).
    pub fn new_offline(sample_rate: u32) -> Self {
        PcAudio {
            shared: Arc::new(Mutex::new(Shared {
                mixer: Mixer::new(sample_rate),
                next_id: 0,
                music_pan: 0.0,
                music_width: 1.0,
            })),
            sounds: HashMap::new(),
            music: HashMap::new(),
            sample_rate,
            streamer: None,
            inline_jobs: Vec::new(),
            output: None,
        }
    }

    /// A device is playing the mix now (false while a lost one is being
    /// replaced, without any, and offline).
    pub fn device_playing(&self) -> bool {
        self.output.as_ref().is_some_and(Output::playing)
    }

    /// Somebody pulls the mix: a device, or [`PcAudio::render`] offline.
    /// Without one, what starts now would wait and sound all at once later.
    fn pulled(&self) -> bool {
        self.streamer.is_none() || self.device_playing()
    }

    /// Times the output was lost and opened again.
    pub fn device_reopened(&self) -> u32 {
        self.output.as_ref().map_or(0, Output::reopened)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Mono samples at the device rate, played on the effects bus.
    pub fn upload_sound(&mut self, id: SoundId, samples: Vec<f32>) {
        self.sounds.insert(
            id.0,
            Clip {
                data: ClipData::Pcm(Arc::new(samples), 1),
                bus: Bus::Sfx,
            },
        );
    }

    /// Mono samples at the device rate, played on the music bus.
    pub fn upload_music(&mut self, id: MusicId, samples: Vec<f32>) {
        self.music.insert(
            id.0,
            Clip {
                data: ClipData::Pcm(Arc::new(samples), 1),
                bus: Bus::Music,
            },
        );
    }

    /// Interleaved stereo samples (left, right) at the device rate, played on
    /// the music bus.
    pub fn upload_music_stereo(&mut self, id: MusicId, samples: Vec<f32>) {
        self.music.insert(
            id.0,
            Clip {
                data: ClipData::Pcm(Arc::new(samples), 2),
                bus: Bus::Music,
            },
        );
    }

    /// A baked `TSN2` sound: decoded now (and resampled to the device) unless
    /// it streams; it plays on its baked bus unless the call names one.
    pub fn upload_sound_blob(&mut self, id: SoundId, blob: &[u8]) -> Result<(), String> {
        self.insert_sound(id, self.decoder().decode(blob)?);
        Ok(())
    }

    /// A baked `TSN2` track (music or a stinger).
    pub fn upload_music_blob(&mut self, id: MusicId, blob: &[u8]) -> Result<(), String> {
        self.insert_music(id, self.decoder().decode(blob)?);
        Ok(())
    }

    /// What turns baked blobs into clips for this device, on any thread
    /// (a start decodes its sounds in parallel, issue #225).
    pub fn decoder(&self) -> ClipDecoder {
        ClipDecoder {
            sample_rate: self.sample_rate,
        }
    }

    /// A sound its [`PcAudio::decoder`] made ready.
    pub fn insert_sound(&mut self, id: SoundId, clip: DecodedClip) {
        self.sounds.insert(id.0, clip.0);
    }

    /// A track its [`PcAudio::decoder`] made ready.
    pub fn insert_music(&mut self, id: MusicId, clip: DecodedClip) {
        self.music.insert(id.0, clip.0);
    }

    /// Free a sound (its asset group unloaded, issue #56); returns the
    /// bytes it held. A voice still playing it keeps its samples until it
    /// ends; new plays of the handle are silent.
    pub fn remove_sound(&mut self, id: SoundId) -> usize {
        self.sounds.remove(&id.0).map_or(0, |c| c.bytes())
    }

    /// Free a music track or stinger ([`PcAudio::remove_sound`]).
    pub fn remove_music(&mut self, id: MusicId) -> usize {
        self.music.remove(&id.0).map_or(0, |c| c.bytes())
    }

    /// RAM a loaded sound or track holds (0 when not loaded).
    pub fn clip_bytes(&self, id: u32, music: bool) -> usize {
        let map = if music { &self.music } else { &self.sounds };
        map.get(&id).map_or(0, Clip::bytes)
    }

    /// A playable source for `clip`: its samples, or a new stream.
    fn source(&mut self, clip: &Clip, looped: bool) -> Option<Playable> {
        self.source_at(clip, looped, 0)
    }

    /// [`PcAudio::source`] from output frame `skip` on (a synced
    /// crossfade): a stream seeks there ([`Job::start_at`]).
    fn source_at(&mut self, clip: &Clip, looped: bool, skip: u64) -> Option<Playable> {
        match &clip.data {
            ClipData::Pcm16(d, scale, channels) => Some(Playable {
                source: Source::Pcm16(d.clone(), *scale),
                length: Some((d.len() / channels) as u64),
                channels: *channels,
                clip: clip.clone(),
            }),
            ClipData::Pcm(d, channels) => Some(Playable {
                source: Source::Pcm(d.clone()),
                length: Some((d.len() / channels) as u64),
                channels: *channels,
                clip: clip.clone(),
            }),
            ClipData::Stream(src) => {
                let length = src.output_frames(self.sample_rate);
                // A loop wraps a position past its length; a one-shot
                // past its end starts from the top.
                let skip = match length {
                    Some(n) if n > 0 && looped => skip % n,
                    _ => skip,
                };
                // Half a second of output per stream.
                let capacity = (self.sample_rate / 2).max(1024) as usize;
                let (mut job, ring) =
                    Job::start_at(src, self.sample_rate, looped, capacity, skip).ok()?;
                // Prefill here, so the first buffer never runs dry.
                if job.fill() {
                    match &self.streamer {
                        Some(s) => {
                            if let Err(job) = s.send(job) {
                                self.inline_jobs.push(*job);
                            }
                        }
                        None => self.inline_jobs.push(job),
                    }
                }
                Some(Playable {
                    channels: ring.channels(),
                    clip: clip.clone(),
                    source: Source::Stream(ring),
                    length,
                })
            }
        }
    }

    /// Pull `out` (interleaved stereo) from the mixer — what the device
    /// callback does. Offline backends fill their streams first.
    pub fn render(&mut self, out: &mut [f32]) {
        self.inline_jobs.retain_mut(Job::fill);
        if let Ok(mut s) = self.shared.lock() {
            s.mixer.mix(out);
        }
    }

    /// The buses' volumes and mutes (what the runner persists).
    pub fn bus_settings(&self) -> BusSettings {
        self.shared
            .lock()
            .map(|s| s.mixer.buses.settings())
            .unwrap_or_default()
    }

    /// Replace the music by `layers`, the old set fading out over `fade`
    /// frames while the new one fades in (0: a cut), now or at a time of the
    /// mixer's clock, from the top or (`sync`) from where the old one is then.
    /// It replaces a change still waiting for its time.
    fn start_layers(
        &mut self,
        layers: &[MusicId],
        looped: bool,
        fade: usize,
        at: Option<f64>,
        sync: bool,
    ) {
        // A time that passed is now, and nothing waits for it.
        let start_of = |s: &Shared| {
            let start = at.map_or(0, |t| s.frame_at(t));
            if start > s.mixer.clock { start } else { 0 }
        };
        let then = self
            .with_mixer(|s| {
                s.drop_waiting();
                let start = start_of(s);
                if sync { s.music_at(start) } else { None }
            })
            .flatten();
        let skip = then.map_or(0, |(at, _)| at);
        let mut sources = Vec::new();
        for (i, id) in layers.iter().take(MAX_MUSIC_LAYERS).enumerate() {
            let Some(clip) = self.music.get(&id.0).cloned() else {
                continue;
            };
            if let Some(src) = self.source_at(&clip, looped, skip) {
                sources.push((i as u8, src, clip.bus));
            }
        }
        // One lock: every layer starts in the same buffer, sample-aligned.
        self.with_mixer(|s| {
            let start = start_of(s);
            let late = late(then, s.music_at(start));
            // A held track has nothing to fade, but until a change's time it
            // can still be let go, or the change called off.
            s.mixer.voices.retain(|v| {
                v.kind != Kind::Music
                    || if v.paused {
                        start > 0 && !v.leaving
                    } else {
                        fade > 0 || start > 0
                    }
            });
            let mut faded = false;
            for v in s.music() {
                v.leaving = true;
                if start > 0 {
                    v.leaves = Some((start, fade));
                } else {
                    v.level.to(0.0, fade);
                }
                faded = true;
            }
            for (i, src, bus) in sources {
                let gains = s.music_gains();
                let v = s.push(src, looped, Kind::Music, bus, gains);
                v.layer = i;
                v.start = start;
                v.start_from(skip, late);
                v.level = Ramp::at(if i == 0 && !faded { 1.0 } else { 0.0 });
                if i == 0 {
                    v.level.to(1.0, fade);
                }
            }
        });
    }

    /// A steerable voice over `clip`, at a time of the mixer's clock.
    fn start_voice(
        &mut self,
        clip: Clip,
        params: &SoundParams,
        looped: bool,
        at: f64,
    ) -> Option<VoiceId> {
        // As `play_sound_with`: with no device only a loop waits, or a time
        // still ahead on a clock that will move again. A voice that is over,
        // not a refusal: a `VoicePool` would stop a loop for it.
        let ahead = self.has_clock() && self.with_mixer(|s| s.frame_at(at) > s.mixer.clock)?;
        if !looped && !self.pulled() && !ahead {
            return self.with_mixer(|s| VoiceId(s.new_id()));
        }
        if self.with_mixer(|s| s.mixer.voices.len())? >= MAX_VOICES {
            return None;
        }
        let source = self.source(&clip, looped)?;
        let bus = params.bus.unwrap_or(clip.bus);
        self.with_mixer(|s| {
            let start = s.frame_at(at);
            let v = s.push(source, looped, Kind::Sfx, bus, params.gains());
            v.start = start;
            v.rate = params.rate_in(&FEATURES);
            VoiceId(v.id)
        })
    }

    /// Give a streamed `voice` its new source, `played` frames in. A decoder
    /// nobody reads any more is let go: the old one, or the new one when the
    /// voice ended meanwhile (false).
    fn swap_source(&self, voice: VoiceId, new: Source, played: u64) -> bool {
        self.with_mixer(|s| {
            let v = s.mixer.voices.iter_mut().find(|v| v.id == voice.0);
            let alive = v.is_some();
            let unread = match v {
                Some(v) => {
                    v.played = played;
                    std::mem::replace(&mut v.source, new)
                }
                None => new,
            };
            if let Source::Stream(ring) = unread {
                ring.close();
            }
            alive
        })
        .unwrap_or(false)
    }

    /// A device pulls the mix or will again; offline, [`PcAudio::render`]
    /// does. Without one the clock would never move.
    fn has_clock(&self) -> bool {
        self.output.is_some() || self.streamer.is_none()
    }

    fn with_mixer<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> Option<R> {
        self.shared.lock().ok().map(|mut s| f(&mut s))
    }
}

impl Default for PcAudio {
    fn default() -> Self {
        Self::new()
    }
}

/// Decode a `TSN2` payload to mono f32: `(rate, samples)`.
pub fn decode_blob(
    codec: SoundCodec,
    rate: u32,
    payload: &[u8],
) -> Result<(u32, Vec<f32>), String> {
    decode_blob_limit(codec, rate, 1, payload, usize::MAX)
}

/// [`decode_blob`] to `channels` channels (interleaved: a [`SoundBlob`]'s own
/// count) that stops once `limit` samples are out (the last
/// packet's may pass it): the `tsn2_decode` fuzz target decodes a bounded
/// prefix of every payload (issue #121), so its time goes to the parsers,
/// not to minutes of valid audio.
pub fn decode_blob_limit(
    codec: SoundCodec,
    rate: u32,
    channels: usize,
    payload: &[u8],
    limit: usize,
) -> Result<(u32, Vec<f32>), String> {
    match codec {
        SoundCodec::Pcm16 => {
            let n = payload.len().min(limit.saturating_mul(2));
            Ok((rate, pcm16(&payload[..n])))
        }
        SoundCodec::Vorbis => {
            use lewton::inside_ogg::OggStreamReader;
            use lewton::samples::InterleavedSamples;
            // lewton reserves what a codebook's header says before reading
            // it: a damaged file asked for 40 GB (`tsn2_decode`, #121).
            trino_core::vorbis::check(payload).map_err(|e| format!("Vorbis: {e:?}"))?;
            // lewton does its floor arithmetic in plain integers: a damaged
            // file overflows or indexes out of range there (the fuzzer's
            // `tsn2_decode` finds), which is a refused sound, not a crash.
            std::panic::catch_unwind(|| {
                let mut r = OggStreamReader::new(std::io::Cursor::new(payload))
                    .map_err(|e| format!("Vorbis: {e}"))?;
                let rate = r.ident_hdr.audio_sample_rate;
                let mut out = Vec::new();
                while out.len() < limit
                    && let Some(p) = r
                        .read_dec_packet_generic::<InterleavedSamples<f32>>()
                        .map_err(|e| format!("Vorbis: {e}"))?
                {
                    stream::remix_into(&p.samples, p.channel_count, channels, &mut out);
                }
                Ok((rate, out))
            })
            .unwrap_or_else(|_| Err("Vorbis: the decoder failed on a damaged file".into()))
        }
    }
}

fn pcm16(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b) as f32 / 32767.0)
        .collect()
}

/// Linear resample of mono samples (load time).
pub fn resample(samples: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let out_len = (samples.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let src = i as f64 * ratio;
            let idx = src as usize;
            let frac = (src - idx as f64) as f32;
            let a = samples[idx.min(samples.len() - 1)];
            let b = samples[(idx + 1).min(samples.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// `samples` in 16 bits, and what one unit is worth: the whole range for a
/// peak of 1, stretched to the peak of a clip that goes past it (a lossy
/// codec's decode does), so nothing is cut. Off by at most half a unit. A
/// sample that is no number (NaN, an infinity: a damaged file's) is silence,
/// and isn't the peak: one would silence the rest of the clip.
fn to_16(samples: &[f32]) -> (Vec<i16>, f32) {
    let finite = |s: &f32| if s.is_finite() { *s } else { 0.0 };
    let peak = samples.iter().fold(1.0f32, |p, s| p.max(finite(s).abs()));
    let k = 32767.0 / peak;
    let out = samples
        .iter()
        .map(|s| (finite(s) * k).round() as i16)
        .collect();
    (out, peak / 32767.0)
}

/// [`resample`] of `channels` interleaved channels.
pub fn resample_channels(
    samples: &[f32],
    channels: usize,
    from_rate: u32,
    to_rate: u32,
) -> Vec<f32> {
    if channels <= 1 || from_rate == to_rate {
        return resample(samples, from_rate, to_rate);
    }
    let each: Vec<Vec<f32>> = (0..channels)
        .map(|c| {
            let one: Vec<f32> = samples.iter().skip(c).step_by(channels).copied().collect();
            resample(&one, from_rate, to_rate)
        })
        .collect();
    (0..each[0].len())
        .flat_map(|i| each.iter().map(move |ch| ch[i]))
        .collect()
}

/// `<save_name>.audio`: one line per bus, `<bus> <volume>` and `muted` when
/// it is (comments with `#`).
pub fn settings_to_text(s: &BusSettings) -> String {
    let mut out = String::from("# Trino audio: bus volume (0..1), `muted` when muted\n");
    for b in Bus::ALL {
        out.push_str(&format!("{} {:.2}", b.label(), s.volumes[b.index()]));
        if s.muted.contains(b) {
            out.push_str(" muted");
        }
        out.push('\n');
    }
    out
}

/// Reads [`settings_to_text`]'s file; unknown or broken lines keep the
/// defaults (a hand-edited file never stops the game).
pub fn settings_from_text(text: &str) -> BusSettings {
    let mut s = BusSettings::default();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(bus), Some(vol)) = (words.next(), words.next()) else {
            continue;
        };
        let (Some(bus), Ok(vol)) = (Bus::from_label(bus), vol.parse::<f32>()) else {
            continue;
        };
        s.volumes[bus.index()] = vol.clamp(0.0, 1.0);
        s.muted.set(bus, words.next() == Some("muted"));
    }
    s
}

impl Audio for PcAudio {
    fn play_sound(&mut self, sound: SoundId) {
        self.play_sound_with(sound, &SoundParams::DEFAULT);
    }

    fn play_sound_with(&mut self, sound: SoundId, params: &SoundParams) {
        // A one-shot belongs to its moment: with no device it isn't born.
        if !self.pulled() {
            return;
        }
        let Some(clip) = self.sounds.get(&sound.0).cloned() else {
            return;
        };
        let Some(source) = self.source(&clip, false) else {
            return;
        };
        let bus = params.bus.unwrap_or(clip.bus);
        self.with_mixer(|s| {
            s.push(source, false, Kind::Sfx, bus, params.gains()).rate = params.rate_in(&FEATURES);
        });
    }

    fn play_voice(
        &mut self,
        sound: SoundId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        self.schedule_voice(sound, params, looped, 0.0)
    }

    fn audio_clock(&self) -> Option<f64> {
        if !self.has_clock() {
            return None;
        }
        self.with_mixer(|s| s.mixer.clock as f64 / s.mixer.rate as f64)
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
        let clip = self.sounds.get(&sound.0)?.clone();
        self.start_voice(clip, params, looped, at)
    }

    fn play_music_voice(
        &mut self,
        music: MusicId,
        params: &SoundParams,
        looped: bool,
    ) -> Option<VoiceId> {
        let clip = self.music.get(&music.0)?.clone();
        self.start_voice(clip, params, looped, 0.0)
    }

    fn set_voice(&mut self, voice: VoiceId, params: &SoundParams) {
        self.with_mixer(|s| {
            if let Some(v) = s.mixer.voices.iter_mut().find(|v| v.id == voice.0) {
                v.gains = params.gains();
                v.rate = params.rate_in(&FEATURES);
            }
        });
    }

    fn set_voice_pitch(&mut self, voice: VoiceId, pitch: f32) {
        self.with_mixer(|s| {
            if let Some(v) = s.mixer.voices.iter_mut().find(|v| v.id == voice.0) {
                v.rate = FEATURES.clamp_pitch(pitch);
            }
        });
    }

    fn stop_voice(&mut self, voice: VoiceId) {
        self.with_mixer(|s| s.mixer.voices.retain(|v| v.id != voice.0));
    }

    fn voice_playing(&self, voice: VoiceId) -> bool {
        self.with_mixer(|s| s.mixer.voices.iter().any(|v| v.id == voice.0))
            .unwrap_or(false)
    }

    fn voice_position(&self, voice: VoiceId) -> Option<f64> {
        let rate = self.sample_rate.max(1) as f64;
        self.with_mixer(|s| {
            let v = s.mixer.voices.iter().find(|v| v.id == voice.0)?;
            Some(v.at() as f64 / rate)
        })
        .flatten()
    }

    fn set_voice_position(&mut self, voice: VoiceId, seconds: f64) -> bool {
        if seconds.is_infinite() {
            return false;
        }
        // NaN and before the start: the start.
        let frame = (seconds.max(0.0) * self.sample_rate as f64).round() as u64;
        let found = self
            .with_mixer(|s| {
                let v = s.mixer.voices.iter_mut().find(|v| v.id == voice.0)?;
                if !matches!(v.source, Source::Stream(_)) {
                    v.seek(frame);
                    return Some(None);
                }
                Some(v.clip.clone().map(|c| (c, v.looped, v.length)))
            })
            .flatten();
        let (clip, looped, length) = match found {
            None => return false,
            Some(None) => return true,
            Some(Some(stream)) => stream,
        };
        if !looped && length.is_some_and(|n| frame >= n) {
            self.stop_voice(voice);
            return true;
        }
        // A stream decodes from there into a new ring, outside the lock.
        let Some(at) = self.source_at(&clip, looped, frame) else {
            return false;
        };
        let played = match length {
            Some(n) if n > 0 && looped => frame % n,
            _ => frame,
        };
        self.swap_source(voice, at.source, played)
    }

    fn play_music(&mut self, music: MusicId, looped: bool) {
        let Some(clip) = self.music.get(&music.0).cloned() else {
            return;
        };
        self.with_mixer(|s| s.mixer.voices.retain(|v| v.kind != Kind::Music));
        let Some(source) = self.source(&clip, looped) else {
            return;
        };
        self.with_mixer(|s| {
            let gains = s.music_gains();
            s.push(source, looped, Kind::Music, clip.bus, gains);
        });
    }

    fn stop_music(&mut self) {
        self.with_mixer(|s| s.mixer.voices.retain(|v| v.kind != Kind::Music));
    }

    fn play_stinger(&mut self, music: MusicId) {
        let Some(clip) = self.music.get(&music.0).cloned() else {
            return;
        };
        self.with_mixer(|s| s.mixer.voices.retain(|v| v.kind != Kind::Stinger));
        let Some(source) = self.source(&clip, false) else {
            return;
        };
        self.with_mixer(|s| {
            s.push(source, false, Kind::Stinger, clip.bus, (1.0, 1.0));
        });
    }

    fn stinger_playing(&self) -> bool {
        self.with_mixer(|s| s.mixer.voices.iter().any(|v| v.kind == Kind::Stinger))
            .unwrap_or(false)
    }

    fn set_music_volume(&mut self, volume: f32) {
        self.set_bus_volume(Bus::Music, volume);
    }

    fn set_master_volume(&mut self, volume: f32) {
        self.set_bus_volume(Bus::Master, volume);
    }

    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.with_mixer(|s| s.mixer.buses.set_volume(bus, volume));
    }

    fn bus_volume(&self, bus: Bus) -> f32 {
        self.with_mixer(|s| s.mixer.buses.volume(bus))
            .unwrap_or(1.0)
    }

    fn set_bus_muted(&mut self, bus: Bus, muted: bool) {
        self.with_mixer(|s| s.mixer.buses.set_muted(bus, muted));
    }

    fn bus_muted(&self, bus: Bus) -> bool {
        self.with_mixer(|s| s.mixer.buses.muted(bus))
            .unwrap_or(false)
    }

    fn set_duck(&mut self, rule: DuckRule) {
        self.with_mixer(|s| s.mixer.buses.set_duck(rule));
    }

    fn clear_ducks(&mut self) {
        self.with_mixer(|s| s.mixer.buses.clear_ducks());
    }

    fn bus_duck(&self, bus: Bus) -> f32 {
        self.with_mixer(|s| s.mixer.buses.duck(bus)).unwrap_or(1.0)
    }

    fn audio_features(&self) -> AudioFeatures {
        AudioFeatures {
            schedule: self.has_clock(),
            ..FEATURES
        }
    }

    fn pause_music(&mut self) {
        self.with_mixer(|s| {
            for v in s.mixer.voices.iter_mut().filter(|v| v.kind == Kind::Music) {
                v.paused = true;
            }
        });
    }

    fn resume_music(&mut self) {
        self.with_mixer(|s| {
            for v in s.mixer.voices.iter_mut().filter(|v| v.kind == Kind::Music) {
                v.paused = false;
            }
        });
    }

    fn music_paused(&self) -> bool {
        self.with_mixer(|s| s.music().next().is_some_and(|v| v.paused))
            .unwrap_or(false)
    }

    fn music_position(&self) -> Option<f32> {
        let rate = self.sample_rate;
        self.with_mixer(|s| s.music().min_by_key(|v| v.layer).map(|v| v.seconds(rate)))
            .flatten()
    }

    fn crossfade_music(&mut self, music: MusicId, looped: bool, fade_ms: u32, sync: bool) {
        let Some(clip) = self.music.get(&music.0).cloned() else {
            return;
        };
        let rate = self.sample_rate;
        let fade = frames_of(fade_ms, rate);
        // The old track's sample now; the device may mix a buffer more
        // before the swap below, and the new track catches up by as much.
        let then = self
            .with_mixer(|s| {
                s.drop_waiting();
                if sync { s.music_at(0) } else { None }
            })
            .flatten();
        let skip = then.map_or(0, |(at, _)| at);
        let Some(source) = self.source_at(&clip, looped, skip) else {
            return;
        };
        self.with_mixer(|s| {
            let late = late(then, s.music_at(0));
            let paused = s.music().next().is_some_and(|v| v.paused);
            // The old track (every layer) fades out and goes; one already
            // leaving keeps its own fade.
            s.mixer
                .voices
                .retain(|v| !(v.kind == Kind::Music && v.leaving && fade == 0));
            for v in s.music() {
                v.leaving = true;
                v.level.to(0.0, fade);
            }
            s.mixer
                .voices
                .retain(|v| !(v.kind == Kind::Music && v.leaving && v.level.value <= 0.0));
            let gains = s.music_gains();
            let v = s.push(source, looped, Kind::Music, clip.bus, gains);
            v.start_from(skip, late);
            v.paused = paused;
            v.level = Ramp::at(if fade == 0 { 1.0 } else { 0.0 });
            v.level.to(1.0, fade);
        });
    }

    fn play_music_layers(&mut self, layers: &[MusicId], looped: bool) {
        self.start_layers(layers, looped, 0, None, false);
    }

    fn crossfade_music_layers(&mut self, layers: &[MusicId], looped: bool, fade_ms: u32) {
        let fade = frames_of(fade_ms, self.sample_rate);
        self.start_layers(layers, looped, fade, None, false);
    }

    fn schedule_music_crossfade(
        &mut self,
        layers: &[MusicId],
        looped: bool,
        at: f64,
        fade_ms: u32,
        sync: bool,
    ) {
        if at.is_infinite() {
            return;
        }
        let fade = frames_of(fade_ms, self.sample_rate);
        self.start_layers(layers, looped, fade, Some(at), sync);
    }

    fn cancel_music_change(&mut self) {
        self.with_mixer(Shared::drop_waiting);
    }

    fn set_music_layer(&mut self, layer: usize, gain: f32, fade_ms: u32) {
        let fade = frames_of(fade_ms, self.sample_rate);
        let gain = if gain.is_nan() {
            0.0
        } else {
            gain.clamp(0.0, 1.0)
        };
        self.with_mixer(|s| {
            for v in s.music().filter(|v| v.layer as usize == layer) {
                v.level.to(gain, fade);
            }
        });
    }

    fn music_layer(&self, layer: usize) -> Option<f32> {
        self.with_mixer(|s| {
            s.music()
                .find(|v| v.layer as usize == layer)
                .map(|v| v.level.value)
        })
        .flatten()
    }

    fn set_music_pan(&mut self, pan: f32) {
        let pan = if pan.is_nan() {
            0.0
        } else {
            pan.clamp(-1.0, 1.0)
        };
        self.with_mixer(|s| {
            s.music_pan = pan;
            let gains = s.music_gains();
            for v in s.mixer.voices.iter_mut().filter(|v| v.kind == Kind::Music) {
                v.gains = gains;
            }
        });
    }

    fn music_pan(&self) -> f32 {
        self.with_mixer(|s| s.music_pan).unwrap_or(0.0)
    }

    fn set_music_width(&mut self, width: f32) {
        let width = if width.is_nan() {
            1.0
        } else {
            width.clamp(0.0, 1.0)
        };
        let glide = frames_of(mixer::WIDTH_GLIDE_MS, self.sample_rate);
        self.with_mixer(|s| {
            // Asked for again on every frame, a glide keeps its pace.
            if s.music_width == width {
                return;
            }
            s.music_width = width;
            let Mixer {
                voices,
                buses,
                clock,
                ..
            } = &mut s.mixer;
            for v in voices.iter_mut().filter(|v| v.kind == Kind::Music) {
                // One that waits or is held comes in at the new width.
                let silent = v.paused || buses.held(v.bus) || v.start > *clock;
                v.width.to(width, if silent { 0 } else { glide });
            }
        });
    }

    fn music_width(&self) -> f32 {
        self.with_mixer(|s| s.music_width).unwrap_or(1.0)
    }

    fn pause_bus(&mut self, bus: Bus) {
        self.with_mixer(|s| s.mixer.buses.set_paused(bus, true));
    }

    fn resume_bus(&mut self, bus: Bus) {
        self.with_mixer(|s| s.mixer.buses.set_paused(bus, false));
    }

    fn bus_paused(&self, bus: Bus) -> bool {
        self.with_mixer(|s| s.mixer.buses.paused(bus))
            .unwrap_or(false)
    }

    fn set_bus_filter(&mut self, bus: Bus, filter: Option<BusFilter>) {
        self.with_mixer(|s| s.mixer.set_filter(bus, filter));
    }

    fn bus_filter(&self, bus: Bus) -> Option<BusFilter> {
        self.with_mixer(|s| s.mixer.filters[bus.index()].as_ref().and_then(|f| f.filter))
            .flatten()
    }

    fn audio_stats(&self) -> AudioStats {
        let resident: usize = self
            .sounds
            .values()
            .chain(self.music.values())
            .map(Clip::bytes)
            .sum();
        self.with_mixer(|s| {
            let (mut streams, mut stream_bytes) = (0u16, 0usize);
            for v in &s.mixer.voices {
                if let Source::Stream(r) = &v.source {
                    streams += 1;
                    stream_bytes += r.bytes();
                }
            }
            AudioStats {
                voices: s.mixer.voices.len() as u16,
                streams,
                resident_bytes: resident as u32,
                stream_bytes: stream_bytes as u32,
                underruns: s.mixer.underruns,
                streamed_frames: s.mixer.streamed as u32,
            }
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::mixer::{DUCK, Kind, Mixer, Ramp, Voice};
    use std::sync::Arc;
    use trino_core::{Bus, BusFilter, DuckRule};

    fn voice(data: Vec<f32>, looped: bool) -> Voice {
        kind_voice(data, looped, Kind::Sfx)
    }

    fn kind_voice(data: Vec<f32>, looped: bool, kind: Kind) -> Voice {
        let bus = if kind == Kind::Sfx {
            Bus::Sfx
        } else {
            Bus::Music
        };
        Voice::pcm(1, Arc::new(data), looped, kind, bus, (1.0, 1.0))
    }

    fn mixer(voices: Vec<Voice>) -> Mixer {
        let mut m = Mixer::new(1000);
        m.voices = voices;
        m
    }

    /// Left channel of an interleaved buffer.
    fn left(out: &[f32]) -> Vec<f32> {
        out.as_chunks::<2>().0.iter().map(|f| f[0]).collect()
    }

    /// One sample that is no number doesn't take the clip with it.
    #[test]
    fn a_sample_that_is_no_number_is_silence_in_16_bits() {
        for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let (got, unit) = super::to_16(&[0.5, bad, -2.0, 1.0]);
            assert!(unit.is_finite(), "{bad}");
            let back: Vec<f32> = got.iter().map(|&s| s as f32 * unit).collect();
            for (a, b) in back.iter().zip([0.5, 0.0, -2.0, 1.0]) {
                assert!((a - b).abs() <= unit * 0.51, "{bad}: {back:?}");
            }
        }
    }

    #[test]
    fn mixes_and_advances() {
        let mut m = mixer(vec![
            voice(vec![0.5; 4], false),
            voice(vec![0.25; 2], false),
        ]);
        let mut out = [0.0f32; 8];
        m.mix(&mut out);
        assert_eq!(left(&out), [0.75, 0.75, 0.5, 0.5]);
        assert!(m.voices.is_empty(), "both played to completion");
    }

    #[test]
    fn clamps_to_unit_range() {
        let mut m = mixer(vec![voice(vec![0.9; 2], false), voice(vec![0.9; 2], false)]);
        let mut out = [0.0f32; 4];
        m.mix(&mut out);
        assert_eq!(out, [1.0; 4]);
    }

    #[test]
    fn master_volume_scales() {
        let mut m = mixer(vec![voice(vec![0.8; 2], false)]);
        m.buses.set_volume(Bus::Master, 0.5);
        let mut out = [0.0f32; 4];
        m.mix(&mut out);
        assert_eq!(out, [0.4; 4]);
    }

    #[test]
    fn looped_voice_wraps_and_survives() {
        let mut m = mixer(vec![voice(vec![0.1, 0.2], true)]);
        let mut out = [0.0f32; 10];
        m.mix(&mut out);
        assert_eq!(left(&out), [0.1, 0.2, 0.1, 0.2, 0.1]);
        assert_eq!(m.voices.len(), 1);
    }

    #[test]
    fn empty_looped_voice_does_not_hang() {
        let mut m = mixer(vec![voice(vec![], true)]);
        let mut out = [0.0f32; 8];
        m.mix(&mut out);
        assert_eq!(out, [0.0; 8]);
    }

    #[test]
    fn pan_gains_split_channels() {
        let mut v = voice(vec![1.0; 2], false);
        v.gains = trino_core::SoundParams {
            volume: 0.5,
            pan: 1.0,
            ..trino_core::SoundParams::DEFAULT
        }
        .gains();
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 4];
        m.mix(&mut out);
        assert_eq!(out, [0.0, 0.5, 0.0, 0.5], "fully right");
    }

    #[test]
    fn music_ducks_under_a_stinger_and_follows_music_volume() {
        let mut m = mixer(vec![
            kind_voice(vec![0.5; 4], true, Kind::Music),
            kind_voice(vec![0.1; 2], false, Kind::Stinger),
        ]);
        let mut out = [0.0f32; 8];
        m.mix(&mut out);
        let l = left(&out);
        assert!((l[0] - (0.5 * DUCK + 0.1)).abs() < 1e-6, "{l:?}");
        // Stinger done -> next buffer is back to full music.
        m.mix(&mut out);
        assert!((left(&out)[0] - 0.5).abs() < 1e-6);
        m.buses.set_volume(Bus::Music, 0.5);
        m.mix(&mut out);
        assert!((left(&out)[0] - 0.25).abs() < 1e-6, "music volume");
    }

    #[test]
    fn buses_scale_mute_and_duck_their_voices() {
        let mut ui = voice(vec![0.5; 400], true);
        ui.bus = Bus::Ui;
        let mut talk = voice(vec![0.25; 100], false);
        talk.bus = Bus::Voice;
        let music = kind_voice(vec![0.5; 400], true, Kind::Music);
        let mut m = mixer(vec![ui, music]);
        m.buses.set_volume(Bus::Ui, 0.5);
        // 1 kHz here: 10 frames = 10 ms per buffer.
        let mut out = [0.0f32; 20];
        m.mix(&mut out);
        assert!(
            (left(&out)[0] - (0.25 + 0.5)).abs() < 1e-6,
            "ui at half, music full"
        );
        m.buses.set_muted(Bus::Ui, true);
        m.mix(&mut out);
        assert!((left(&out)[0] - 0.5).abs() < 1e-6, "ui muted");
        // Dialogue ducks the music to 0.4 at once.
        assert!(
            m.buses
                .set_duck(DuckRule::new(Bus::Voice, Bus::Music, 0.4, 0, 20))
        );
        m.voices.push(talk);
        m.mix(&mut out);
        let l = left(&out);
        assert!((l[0] - (0.5 * 0.4 + 0.25)).abs() < 1e-6, "{l:?}");
        // Talk over after 100 frames: the music comes back over 20 ms.
        for _ in 0..9 {
            m.mix(&mut out);
        }
        assert!(m.voices.iter().all(|v| v.bus != Bus::Voice));
        m.mix(&mut out);
        let half_back = left(&out)[0];
        assert!(half_back > 0.2 && half_back < 0.5, "ramping: {half_back}");
        m.mix(&mut out);
        m.mix(&mut out);
        assert!((left(&out)[0] - 0.5).abs() < 1e-6, "back: {:?}", left(&out));
    }

    /// Frames until `m`'s voices are all over, mixing `step` at a time.
    fn frames_to_end(m: &mut Mixer, step: usize) -> usize {
        let mut out = vec![0.0f32; step * 2];
        let mut n = 0;
        while !m.voices.is_empty() {
            m.mix(&mut out);
            n += step;
            assert!(n < 1_000_000, "never ends");
        }
        n
    }

    /// Bongo-Kart #175: a voice's pitch is its own. Twice the rate ends in
    /// half the frames; the voice beside it keeps its length and level.
    #[test]
    fn pitch_changes_one_voices_length_only() {
        let mut fast = voice(vec![0.25; 100], false);
        fast.rate = 2.0;
        let mut m = mixer(vec![fast]);
        assert_eq!(frames_to_end(&mut m, 1), 50);
        let mut slow = voice(vec![0.25; 100], false);
        slow.rate = 0.5;
        let mut m = mixer(vec![slow]);
        assert_eq!(frames_to_end(&mut m, 1), 200);
        // Together: the plain voice is heard alone from frame 50 to 100,
        // and ends at 100 as it would alone.
        let mut fast = voice(vec![0.25; 100], false);
        fast.rate = 2.0;
        let mut m = mixer(vec![fast, voice(vec![0.5; 100], false)]);
        let mut out = [0.0f32; 240];
        m.mix(&mut out);
        let l = left(&out);
        assert_eq!(l[..50], [0.75; 50]);
        assert_eq!(l[50..100], [0.5; 50]);
        assert_eq!(l[100..], [0.0; 20]);
        assert!(m.voices.is_empty());
    }

    #[test]
    fn half_pitch_reads_between_samples() {
        let mut v = voice(vec![0.0, 1.0, 0.0, -1.0], false);
        v.rate = 0.5;
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 20];
        m.mix(&mut out);
        assert_eq!(
            left(&out),
            [0.0, 0.5, 1.0, 0.5, 0.0, -0.5, -1.0, -1.0, 0.0, 0.0]
        );
        // A loop reads its first sample after its last.
        let mut v = voice(vec![0.0, 1.0], true);
        v.rate = 0.5;
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 12];
        m.mix(&mut out);
        assert_eq!(left(&out), [0.0, 0.5, 1.0, 0.5, 0.0, 0.5]);
    }

    /// Pitch 1 reads whole samples, as before #175, even after a pitched
    /// stretch left the cursor between two.
    #[test]
    fn pitch_one_after_a_bend_reads_on() {
        let mut v = voice((0..10).map(|i| i as f32 / 10.0).collect(), false);
        v.rate = 1.5;
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 4];
        m.mix(&mut out);
        assert_eq!(m.voices[0].pos, 3.0);
        m.voices[0].rate = 1.0;
        m.mix(&mut out);
        assert_eq!(left(&out), [0.3, 0.4]);
    }

    #[test]
    fn a_paused_voice_holds_its_place() {
        let mut m = mixer(vec![kind_voice(
            vec![0.1, 0.2, 0.3, 0.4],
            false,
            Kind::Music,
        )]);
        let mut out = [0.0f32; 4];
        m.mix(&mut out);
        assert_eq!(left(&out), [0.1, 0.2]);
        m.voices[0].paused = true;
        m.mix(&mut out);
        assert_eq!(out, [0.0; 4], "silent while paused");
        assert_eq!(m.voices.len(), 1, "and kept");
        m.voices[0].paused = false;
        m.mix(&mut out);
        let l = left(&out);
        assert!(
            (l[0] - 0.3).abs() < 1e-6 && (l[1] - 0.4).abs() < 1e-6,
            "{l:?}"
        );
    }

    #[test]
    fn a_level_ramp_glides_and_a_leaving_voice_goes_at_silence() {
        let mut v = kind_voice(vec![1.0; 100], true, Kind::Music);
        v.level = Ramp::at(0.0);
        v.level.to(1.0, 10);
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 20];
        m.mix(&mut out);
        let l = left(&out);
        for (i, x) in l.iter().enumerate() {
            assert!((x - i as f32 / 10.0).abs() < 1e-5, "{l:?}");
        }
        assert_eq!(m.voices[0].level.value, 1.0);
        m.voices[0].leaving = true;
        m.voices[0].level.to(0.0, 20);
        m.mix(&mut out);
        assert_eq!(m.voices.len(), 1, "still fading");
        m.mix(&mut out);
        assert!(m.voices.is_empty(), "gone at silence");
    }

    fn sine(hz: f32, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| 0.5 * (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin())
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// Bongo-Kart #177: a bus's low-pass keeps what is under its cutoff and
    /// cuts what is far above; other buses are untouched, and taking it off
    /// gives the unfiltered mix sample for sample.
    #[test]
    fn a_bus_low_pass_cuts_high_tones_and_only_on_its_bus() {
        let rate = 48_000;
        let run = |hz: f32, bus: Bus, filter: Option<BusFilter>| {
            let mut v = voice(sine(hz, rate, 9600), false);
            v.bus = bus;
            let mut m = Mixer::new(rate);
            m.voices = vec![v];
            m.set_filter(Bus::Sfx, filter);
            let mut out = vec![0.0f32; 9600 * 2];
            m.mix(&mut out);
            // After the filter settles.
            rms(&left(&out)[2400..])
        };
        let lp = Some(BusFilter::LowPass { cutoff_hz: 800.0 });
        let plain_low = run(100.0, Bus::Sfx, None);
        let plain_high = run(8000.0, Bus::Sfx, None);
        assert!(run(100.0, Bus::Sfx, lp) > 0.95 * plain_low);
        assert!(run(8000.0, Bus::Sfx, lp) < 0.02 * plain_high, "cut ~40 dB");
        assert_eq!(run(8000.0, Bus::Ui, lp), plain_high, "another bus");
        // On and off again: the old path, bit for bit.
        let mut a = mixer(vec![voice(sine(3000.0, 1000, 300), false)]);
        let mut b = mixer(vec![voice(sine(3000.0, 1000, 300), false)]);
        b.set_filter(Bus::Sfx, lp);
        b.set_filter(Bus::Sfx, None);
        let (mut oa, mut ob) = ([0.0f32; 600], [0.0f32; 600]);
        a.mix(&mut oa);
        b.mix(&mut ob);
        assert_eq!(oa, ob);
        // A filter on the master filters everything.
        let mut m = Mixer::new(rate);
        let mut v = voice(sine(8000.0, rate, 9600), false);
        v.bus = Bus::Ui;
        m.voices = vec![v];
        m.set_filter(Bus::Master, lp);
        let mut out = vec![0.0f32; 9600 * 2];
        m.mix(&mut out);
        assert!(rms(&left(&out)[2400..]) < 0.02 * plain_high);
    }

    /// RMS of `hz` through `filter` on the effects bus, after it settles.
    fn through(rate: u32, hz: f32, filter: Option<BusFilter>) -> f32 {
        let mut v = voice(sine(hz, rate, 9600), false);
        v.bus = Bus::Sfx;
        let mut m = Mixer::new(rate);
        m.voices = vec![v];
        m.set_filter(Bus::Sfx, filter);
        let mut out = vec![0.0f32; 9600 * 2];
        m.mix(&mut out);
        rms(&left(&out)[2400..])
    }

    /// #198: a high-pass keeps what is over its corner and cuts what is far
    /// under it; a band-pass cuts both ends and keeps the middle.
    #[test]
    fn a_high_pass_and_a_band_pass_cut_their_sides() {
        let rate = 48_000;
        let plain = |hz| through(rate, hz, None);
        let hp = Some(BusFilter::HighPass { cutoff_hz: 2000.0 });
        assert!(through(rate, 10_000.0, hp) > 0.95 * plain(10_000.0));
        assert!(through(rate, 100.0, hp) < 0.01 * plain(100.0), "cut ~52 dB");
        // The corner is 12 dB/octave Butterworth: -3 dB at the corner.
        let at_corner = through(rate, 2000.0, hp) / plain(2000.0);
        assert!(
            (at_corner - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02,
            "{at_corner}"
        );
        let bp = Some(BusFilter::BandPass {
            low_hz: 400.0,
            high_hz: 4000.0,
        });
        assert!(through(rate, 1500.0, bp) > 0.93 * plain(1500.0));
        assert!(through(rate, 50.0, bp) < 0.02 * plain(50.0));
        assert!(
            through(rate, 16_000.0, bp) < 0.08 * plain(16_000.0),
            "-24 dB two octaves up"
        );
        // The low-pass still cuts above and passes below.
        let lp = Some(BusFilter::LowPass { cutoff_hz: 800.0 });
        assert!(through(rate, 100.0, lp) > 0.95 * plain(100.0));
        // Each edge is its own 12 dB/octave stage.
        let low_edge = through(rate, 400.0, bp) / plain(400.0);
        let high_edge = through(rate, 4000.0, bp) / plain(4000.0);
        assert!(
            (low_edge - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.03,
            "{low_edge}"
        );
        assert!(
            (high_edge - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.03,
            "{high_edge}"
        );
    }

    fn max_step(x: &[f32]) -> f32 {
        x.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    /// The issue's acceptance: retuning a filter doesn't click. A looped
    /// chord, mostly bass, runs through every change a game can make — a
    /// cutoff that jumps, a low-pass that becomes a high-pass or a
    /// band-pass, a filter that goes on and off — and no step between two
    /// samples is larger than the chord's own. Taking a high-pass off puts
    /// the bass back at once unless it fades: that is the step that clicks.
    #[test]
    fn retuning_a_filter_never_clicks() {
        let rate = 48_000u32;
        // 100 Hz + 200 Hz + 5 kHz: 480 samples hold whole cycles of all three.
        let chord: Vec<f32> = (0..480)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let tone = |hz: f32| (std::f32::consts::TAU * hz * t).sin();
                0.3 * tone(100.0) + 0.2 * tone(200.0) + 0.05 * tone(5000.0)
            })
            .collect();
        let natural = max_step(&chord);
        let lp = |hz| Some(BusFilter::LowPass { cutoff_hz: hz });
        let hp = |hz| Some(BusFilter::HighPass { cutoff_hz: hz });
        let bp = |low_hz, high_hz| Some(BusFilter::BandPass { low_hz, high_hz });
        let changes = [
            lp(20_000.0),
            lp(150.0),
            hp(2000.0),
            None,
            lp(300.0),
            bp(1000.0, 6000.0),
            hp(150.0),
            lp(20_000.0),
            hp(2000.0),
            lp(120.0),
            None,
            bp(300.0, 3000.0),
            None,
        ];
        let mut m = Mixer::new(rate);
        m.voices = vec![voice(chord, true)];
        let mut heard = Vec::new();
        let mut buf = vec![0.0f32; 128 * 2];
        m.mix(&mut buf);
        // Change every 3 buffers: 8 ms, enough for a fade to end.
        for change in changes {
            m.set_filter(Bus::Sfx, change);
            for _ in 0..3 {
                m.mix(&mut buf);
                heard.extend(left(&buf));
            }
        }
        let worst = max_step(&heard);
        assert!(
            worst <= natural * 1.3,
            "a click: the largest step {worst} against the chord's own {natural}"
        );
    }

    #[test]
    fn a_held_bus_is_not_mixed_and_keeps_its_cursor() {
        let mut held = voice(vec![0.1, 0.2, 0.3, 0.4], true);
        held.bus = Bus::Sfx;
        let mut other = voice(vec![0.5], true);
        other.bus = Bus::Ui;
        let mut m = mixer(vec![held, other]);
        m.buses.set_paused(Bus::Sfx, true);
        let mut out = [0.0f32; 6];
        m.mix(&mut out);
        assert_eq!(left(&out), [0.5, 0.5, 0.5], "only the UI");
        assert_eq!(m.voices[0].pos, 0.0, "the cursor stayed");
        assert!(m.sounding().contains(Bus::Ui) && !m.sounding().contains(Bus::Sfx));
        m.buses.set_paused(Bus::Sfx, false);
        m.mix(&mut out);
        assert_eq!(left(&out), [0.6, 0.7, 0.8], "from its first sample");
    }

    /// A streamed voice sent elsewhere lets its old decoder go, and one that
    /// ended while the new one opened lets that go.
    #[test]
    fn a_moved_stream_leaves_no_decoder_behind() {
        use super::{Clip, ClipData, PcAudio, StreamSource};
        use trino_core::{Audio, SoundId, SoundParams, VoiceId};
        let mut a = PcAudio::new_offline(1000);
        let clip = Clip {
            data: ClipData::Stream(StreamSource::Pcm {
                rate: 1000,
                data: Arc::new(vec![0.1; 60_000]),
                channels: 1,
            }),
            bus: Bus::Sfx,
        };
        a.sounds.insert(1, clip.clone());
        let v = a.play_voice(SoundId(1), &SoundParams::DEFAULT, true);
        let mut out = [0.0f32; 64];
        for i in 0..8 {
            assert!(a.set_voice_position(v.unwrap(), i as f64));
            a.render(&mut out);
            assert_eq!(a.inline_jobs.len(), 1, "after move {i}");
        }
        let late = a.source_at(&clip, true, 5).unwrap();
        assert!(!a.swap_source(VoiceId(999), late.source, 5));
        a.render(&mut out);
        assert_eq!(a.inline_jobs.len(), 1, "the voice had ended");
    }

    /// Between a stereo loop's last frame and its first, each side reads its
    /// own two samples.
    #[test]
    fn a_pitched_stereo_loop_blends_its_seam() {
        let mut v = voice(vec![0.0, 0.8, 0.4, 0.0], true).with_channels(2);
        v.rate = 0.5;
        let mut m = mixer(vec![v]);
        let mut out = [0.0f32; 10];
        m.mix(&mut out);
        let want = [0.0, 0.8, 0.2, 0.4, 0.4, 0.0, 0.2, 0.4, 0.0, 0.8];
        for (g, w) in out.iter().zip(want) {
            assert!((g - w).abs() < 1e-6, "{out:?}");
        }
    }

    #[test]
    fn settings_text_round_trips_and_forgives() {
        let mut s = trino_core::BusSettings::default();
        s.volumes[Bus::Music.index()] = 0.25;
        s.muted.insert(Bus::Ui);
        let text = super::settings_to_text(&s);
        assert!(text.contains("music 0.25\n") && text.contains("ui 1.00 muted\n"));
        assert_eq!(super::settings_from_text(&text), s);
        let odd = super::settings_from_text("# hi\nmusic loud\ndrums 0.5\nsfx 7\n");
        assert_eq!(odd.volumes[Bus::Sfx.index()], 1.0, "clamped");
        assert_eq!(odd.volumes[Bus::Music.index()], 1.0, "unparsed: default");
    }
}
