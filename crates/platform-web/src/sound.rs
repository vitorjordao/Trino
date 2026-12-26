//! Baked sounds for the Web (issue #53), browser-free so the host tests
//! run it: a `TSN2` blob ([`trino_core::SoundBlob`]: PCM16 or Ogg Vorbis)
//! decoded whole ([`decode`], sound effects at load), or pulled a chunk at
//! a time ([`StreamDecoder`], music as it plays) by lewton — the same
//! pure-Rust decoder the PC uses, so both play the same samples.
//!
//! lewton plays a Vorbis stream's padded last block; both paths stop at the
//! blob's frame count, so a loop's seam never hears the padding.

use std::io::Cursor;
use std::rc::Rc;

use lewton::inside_ogg::OggStreamReader;
use lewton::samples::InterleavedSamples;
use trino_core::{SoundBlob, SoundCodec};

/// A sound decoded whole: samples (-1..1, interleaved when `channels` is 2)
/// at `rate`.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub rate: u32,
    pub channels: usize,
    pub samples: Vec<f32>,
}

/// Channel `c` of `channels` interleaved channels (what an `AudioBuffer`
/// takes, one plane at a time).
pub fn plane(samples: &[f32], channels: usize, c: usize) -> Vec<f32> {
    samples.iter().skip(c).step_by(channels).copied().collect()
}

/// What a stereo track's balance is worth in the browser at the center. The
/// `StereoPannerNode` a mono sound goes through is equal-power: it plays a
/// centered sound at cos(45°) on each side, where the PC plays it at full
/// gain. A stereo track takes the same factor, so it is as loud against the
/// mono sounds in a page as it is on the PC (ADR 0074).
pub const STEREO_CENTER: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Left and right gains of a stereo track at `pan`: the PC's balance (each
/// side only turns down, neither is moved into the other) at
/// [`STEREO_CENTER`].
pub fn balance(pan: f32) -> (f32, f32) {
    let (l, r) = trino_core::SoundParams {
        pan,
        ..trino_core::SoundParams::DEFAULT
    }
    .gains();
    (l * STEREO_CENTER, r * STEREO_CENTER)
}

/// What each output side takes of a stereo track at `pan` and `width`
/// ([`trino_core::Audio::set_music_width`]), as (its own side, the other
/// one): the sides close in on their average first, then the [`balance`]. At
/// width 1 nothing crosses.
pub fn sides(pan: f32, width: f32) -> [(f32, f32); 2] {
    let (l, r) = balance(pan);
    let (own, other) = ((1.0 + width) * 0.5, (1.0 - width) * 0.5);
    [(l * own, l * other), (r * own, r * other)]
}

/// Decode `blob` whole (cut at its frame count).
pub fn decode(blob: &SoundBlob<'_>) -> Result<Decoded, String> {
    let mut dec = StreamDecoder::open(
        blob.codec,
        blob.sample_rate,
        blob.frames,
        blob.channels,
        blob.payload.into(),
    )?;
    let mut samples = Vec::with_capacity(blob.payload.len());
    while dec.read(&mut samples, usize::MAX) > 0 {}
    Ok(Decoded {
        rate: dec.rate(),
        channels: dec.channels(),
        samples,
    })
}

/// A decoded packet as `channels` interleaved channels: as it is, or its
/// average on each (a stereo file played mono).
fn remix(p: &InterleavedSamples<f32>, channels: usize, out: &mut Vec<f32>) {
    let from = p.channel_count.max(1);
    if from == channels {
        out.extend_from_slice(&p.samples);
        return;
    }
    for f in p.samples.chunks(from) {
        let avg = f.iter().sum::<f32>() / from as f32;
        out.extend(std::iter::repeat_n(avg, channels));
    }
}

/// PCM16 little-endian bytes as f32.
fn pcm16(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b) as f32 / 32767.0)
}

/// How far before a seek's target lewton's page seek lands (a page's
/// granularity, and the first packet after it only primes the decoder).
const SEEK_MARGIN: u64 = 8192;

enum Source {
    Vorbis(Box<OggStreamReader<Cursor<Rc<[u8]>>>>),
    /// PCM16 bytes: the next one's offset.
    Pcm(usize),
}

/// A sound's samples (whole frames, interleaved) a block at a time, from its encoded bytes (what a
/// streamed track keeps in memory): Vorbis packet by packet, PCM by slices.
pub struct StreamDecoder {
    bytes: Rc<[u8]>,
    codec: SoundCodec,
    source: Source,
    rate: u32,
    /// Channels it gives: 1 (a stereo file averaged) or 2.
    channels: usize,
    /// Frames the blob holds, and those not yet delivered.
    frames: usize,
    left: usize,
    /// Decoded samples past the last read's `max` frames.
    carry: Vec<f32>,
}

impl StreamDecoder {
    /// A decoder over a `TSN2` payload: `codec`, the header's rate, frame
    /// count and channels.
    pub fn open(
        codec: SoundCodec,
        rate: u32,
        frames: u32,
        channels: u8,
        bytes: Rc<[u8]>,
    ) -> Result<Self, String> {
        let source = Self::source(codec, &bytes)?;
        let rate = match &source {
            Source::Vorbis(r) => r.ident_hdr.audio_sample_rate,
            Source::Pcm(_) => rate,
        };
        if rate == 0 {
            return Err("sound: sample rate 0".into());
        }
        Ok(StreamDecoder {
            bytes,
            codec,
            source,
            rate,
            channels: channels.max(1) as usize,
            frames: frames as usize,
            left: frames as usize,
            carry: Vec::new(),
        })
    }

    fn source(codec: SoundCodec, bytes: &Rc<[u8]>) -> Result<Source, String> {
        Ok(match codec {
            SoundCodec::Vorbis => Source::Vorbis(Box::new(
                // lewton reserves what a codebook's header says first (#121).
                trino_core::vorbis::check(bytes)
                    .map_err(|e| format!("Vorbis: {e:?}"))
                    .and_then(|()| {
                        OggStreamReader::new(Cursor::new(bytes.clone()))
                            .map_err(|e| format!("Vorbis: {e}"))
                    })?,
            )),
            SoundCodec::Pcm16 => Source::Pcm(0),
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Frames in the whole sound.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Decoded samples held between reads (memory).
    pub fn held(&self) -> usize {
        self.carry.len()
    }

    /// Append up to `max` frames to `out`; how many (0 at the end, or on
    /// a damaged packet: a broken stream ends rather than the page).
    pub fn read(&mut self, out: &mut Vec<f32>, max: usize) -> usize {
        let ch = self.channels;
        let max = max.min(self.left) * ch;
        if max == 0 {
            return 0;
        }
        let start = out.len();
        let take = self.carry.len().min(max);
        out.extend(self.carry.drain(..take));
        while out.len() - start < max {
            match &mut self.source {
                Source::Pcm(at) => {
                    let want = max - (out.len() - start);
                    let whole = self.bytes.len() / (2 * ch) * (2 * ch);
                    let end = (*at + want * 2).min(whole);
                    let before = out.len();
                    out.extend(pcm16(&self.bytes[*at..end]));
                    *at = end;
                    if out.len() == before {
                        break;
                    }
                }
                Source::Vorbis(reader) => {
                    let packet = match reader.read_dec_packet_generic::<InterleavedSamples<f32>>() {
                        Ok(Some(p)) => p,
                        Ok(None) | Err(_) => break,
                    };
                    let want = max - (out.len() - start);
                    let before = out.len();
                    remix(&packet, ch, out);
                    let keep = (before + want).min(out.len());
                    self.carry.extend(out.drain(keep..));
                }
            }
        }
        let n = (out.len() - start) / ch;
        self.left -= n;
        if self.left == 0 {
            self.carry.clear();
        }
        n
    }

    /// Go to frame `frame`: the next read starts there exactly (a synced
    /// crossfade, Bongo-Kart #177). Vorbis seeks by page, then decodes and
    /// drops the few packets up to it; near the start (a page seek can land
    /// on the headers) or the end (the padded last packet can't be placed)
    /// it seeks a page further back, else decodes from the top. False past
    /// the end or on a damaged stream (the decoder is then at its start).
    pub fn seek(&mut self, frame: usize) -> bool {
        if frame >= self.frames || self.rewind().is_err() {
            return false;
        }
        if let Source::Pcm(at) = &mut self.source {
            *at = frame * 2 * self.channels;
            self.left = self.frames - frame;
            return true;
        }
        let mut back = (frame as u64).saturating_sub(SEEK_MARGIN);
        for _ in 0..2 {
            if back == 0 {
                break;
            }
            let landed = match &mut self.source {
                Source::Vorbis(r) => r.seek_absgp_pg(back).is_ok(),
                Source::Pcm(_) => false,
            };
            if landed && self.drop_to(None, frame) {
                return true;
            }
            back = back.saturating_sub(1 << 16);
            if self.rewind().is_err() {
                return false;
            }
        }
        if self.rewind().is_ok() && self.drop_to(Some(0), frame) {
            return true;
        }
        let _ = self.rewind();
        false
    }

    /// Decode and drop up to `frame`, keeping the rest of its packet in the
    /// carry. `known` is the position when known (the start); after a page
    /// seek it is learned when a packet ends a page (lewton's last granule).
    fn drop_to(&mut self, mut known: Option<usize>, frame: usize) -> bool {
        let Source::Vorbis(reader) = &mut self.source else {
            return false;
        };
        let mut buf: Vec<f32> = Vec::new();
        loop {
            let packet = match reader.read_dec_packet_generic::<InterleavedSamples<f32>>() {
                Ok(Some(p)) => p,
                Ok(None) | Err(_) => return false,
            };
            let ch = self.channels;
            remix(&packet, ch, &mut buf);
            let have = buf.len() / ch;
            let end = match known {
                Some(at) => at + have,
                None => match reader.get_last_absgp() {
                    Some(g) if g as usize >= self.frames => return false,
                    Some(g) => g as usize,
                    None => continue,
                },
            };
            if end > frame {
                let start = end.saturating_sub(have);
                let from = frame.saturating_sub(start).min(have);
                let to = have.min(self.frames.saturating_sub(start)).max(from);
                self.carry.clear();
                self.carry.extend_from_slice(&buf[from * ch..to * ch]);
                self.left = self.frames.saturating_sub(start + from);
                return true;
            }
            known = Some(end);
            buf.clear();
        }
    }

    /// Back to the first sample (a loop).
    pub fn rewind(&mut self) -> Result<(), String> {
        self.source = Self::source(self.codec, &self.bytes)?;
        self.left = self.frames;
        self.carry.clear();
        Ok(())
    }

    /// Fill `out` up to `want` frames, rewinding at the end when `looped`
    /// (seamless: the loop's first sample follows its last in the same
    /// block). False once the sound is over (not looped, or it can't
    /// rewind).
    pub fn fill(&mut self, out: &mut Vec<f32>, want: usize, looped: bool) -> bool {
        let mut stalled = false;
        while out.len() / self.channels < want {
            let n = self.read(out, want - out.len() / self.channels);
            if n > 0 {
                stalled = false;
                continue;
            }
            // An empty sound, or one that yields nothing after a rewind,
            // must not spin.
            if !looped || stalled || self.frames == 0 || self.rewind().is_err() {
                return false;
            }
            stalled = true;
        }
        true
    }
}

/// The player's bus volumes as `localStorage` text (`trino-audio:<save>`):
/// six volumes by bus index and the mute bits
/// (`1.000,0.800,1.000,1.000,1.000,1.000;0`).
pub fn settings_to_text(s: &trino_core::BusSettings) -> String {
    let vols: Vec<String> = s.volumes.iter().map(|v| format!("{v:.3}")).collect();
    format!("{};{}", vols.join(","), s.muted.0)
}

/// Reads [`settings_to_text`]; `None` for anything else (a damaged entry
/// keeps the project's mix).
pub fn settings_from_text(text: &str) -> Option<trino_core::BusSettings> {
    let (vols, muted) = text.trim().split_once(';')?;
    let mut s = trino_core::BusSettings::default();
    let vols: Vec<&str> = vols.split(',').collect();
    if vols.len() != trino_core::Bus::COUNT {
        return None;
    }
    for (slot, v) in s.volumes.iter_mut().zip(vols) {
        *slot = v.parse::<f32>().ok()?.clamp(0.0, 1.0);
    }
    s.muted = trino_core::BusSet(muted.parse::<u8>().ok()? & 0x3F);
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(codec: SoundCodec, rate: u32, frames: u32, payload: &[u8]) -> Vec<u8> {
        let h = SoundBlob {
            codec,
            bus: trino_core::Bus::Music,
            looped: true,
            stream: true,
            channels: 1,
            sample_rate: rate,
            frames,
            payload,
        }
        .header();
        let mut b = h.to_vec();
        b.extend_from_slice(payload);
        b
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn pcm_decodes_whole_and_by_blocks_with_seamless_loops() {
        let data: Vec<i16> = (0..100).map(|i| i * 100).collect();
        let b = blob(SoundCodec::Pcm16, 8000, 100, &pcm(&data));
        let parsed = SoundBlob::parse(&b).unwrap();
        let whole = decode(&parsed).unwrap();
        assert_eq!((whole.rate, whole.samples.len()), (8000, 100));
        assert!((whole.samples[99] - 9900.0 / 32767.0).abs() < 1e-6);

        let mut d =
            StreamDecoder::open(SoundCodec::Pcm16, 8000, 100, 1, parsed.payload.into()).unwrap();
        let mut out = Vec::new();
        assert!(d.fill(&mut out, 64, true));
        assert!(d.fill(&mut out, 250, true), "a loop never ends");
        assert_eq!(out.len(), 250);
        // Sample 100 is the loop's first again, 200 too.
        assert_eq!(out[100], out[0]);
        assert_eq!(out[199], out[99]);
        assert_eq!(out[200], out[0]);
        let mut once = Vec::new();
        let mut d =
            StreamDecoder::open(SoundCodec::Pcm16, 8000, 100, 1, parsed.payload.into()).unwrap();
        assert!(!d.fill(&mut once, 1000, false), "a one-shot ends");
        assert_eq!(once.len(), 100);

        // An empty looped sound does not spin.
        let mut e = StreamDecoder::open(SoundCodec::Pcm16, 8000, 0, 1, Rc::from(&[][..])).unwrap();
        assert!(!e.fill(&mut Vec::new(), 10, true));
    }

    #[test]
    fn bus_settings_round_trip_through_storage_text() {
        use trino_core::{Bus, BusSettings};
        let mut s = BusSettings::default();
        s.volumes[Bus::Music.index()] = 0.25;
        s.volumes[Bus::Ui.index()] = 0.5;
        s.muted.insert(Bus::Voice);
        let text = settings_to_text(&s);
        assert_eq!(settings_from_text(&text), Some(s));
        assert_eq!(
            settings_from_text(" 1,1,1,1,1,2;0\n").unwrap().volumes[5],
            1.0
        );
        for bad in [
            "",
            "1,1,1;0",
            "1,1,1,1,1,1",
            "a,1,1,1,1,1;0",
            "1,1,1,1,1,1;x",
        ] {
            assert_eq!(settings_from_text(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn damaged_vorbis_fails_to_open_or_ends_early() {
        assert!(
            StreamDecoder::open(SoundCodec::Vorbis, 0, 10, 1, Rc::from(&b"OggS junk"[..])).is_err()
        );
        let b = blob(SoundCodec::Vorbis, 22050, 10, b"not ogg at all");
        assert!(decode(&SoundBlob::parse(&b).unwrap()).is_err());
    }

    /// Stereo PCM (ADR 0074): interleaved, a loop's seam and a seek land on
    /// whole frames, and each side is its own plane.
    #[test]
    fn stereo_streams_loop_and_seek_by_whole_frames() {
        let data: Vec<i16> = (0..100).flat_map(|i| [i * 100, -i * 50]).collect();
        let open =
            || StreamDecoder::open(SoundCodec::Pcm16, 8000, 100, 2, pcm(&data).into()).unwrap();
        let mut d = open();
        let mut out = Vec::new();
        assert!(d.fill(&mut out, 250, true));
        assert_eq!((d.channels(), out.len()), (2, 500));
        let (l, r) = (plane(&out, 2, 0), plane(&out, 2, 1));
        for i in 0..250 {
            let v = (i % 100) as f32;
            assert!((l[i] - v * 100.0 / 32767.0).abs() < 1e-6, "left {i}");
            assert!((r[i] + v * 50.0 / 32767.0).abs() < 1e-6, "right {i}");
        }
        let mut d = open();
        assert!(d.seek(37));
        let mut out = Vec::new();
        d.fill(&mut out, 1, true);
        assert!((out[0] - 3700.0 / 32767.0).abs() < 1e-6, "{out:?}");
        assert!((out[1] + 1850.0 / 32767.0).abs() < 1e-6, "{out:?}");
    }

    /// The PC's balance, at the level a mono sound has in the browser.
    #[test]
    fn a_balance_only_turns_a_side_down() {
        let c = STEREO_CENTER;
        for (pan, l, r) in [
            (0.0, 1.0, 1.0),
            (-1.0, 1.0, 0.0),
            (1.0, 0.0, 1.0),
            (0.5, 0.5, 1.0),
            (-7.0, 1.0, 0.0),
        ] {
            assert_eq!(balance(pan), (l * c, r * c), "pan {pan}");
        }
    }

    /// A width of 1 is the balance alone, 0 the average on both sides, and a
    /// pan comes after it.
    #[test]
    fn a_width_moves_the_sides_to_their_average() {
        let c = STEREO_CENTER;
        for (pan, width, want) in [
            (0.0, 1.0, [(1.0, 0.0), (1.0, 0.0)]),
            (0.5, 1.0, [(0.5, 0.0), (1.0, 0.0)]),
            (0.0, 0.0, [(0.5, 0.5), (0.5, 0.5)]),
            (0.0, 0.5, [(0.75, 0.25), (0.75, 0.25)]),
            (-1.0, 0.0, [(0.5, 0.5), (0.0, 0.0)]),
        ] {
            let want = want.map(|(own, other)| (own * c, other * c));
            assert_eq!(sides(pan, width), want, "pan {pan}, width {width}");
        }
    }
}

/// What the bake writes: a tone through the asset pipeline's Vorbis
/// encoder, decoded here as the browser does.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod vorbis_tests {
    use super::*;
    use trino_asset_pipeline::audio as ap;

    fn tone(rate: u32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| {
                let t = i as f32 / rate as f32;
                0.4 * (t * 440.0 * std::f32::consts::TAU).sin()
                    + 0.2 * (t * 1320.0 * std::f32::consts::TAU).sin()
            })
            .collect()
    }

    fn tsn2(ogg: &[u8], rate: u32, frames: usize) -> Vec<u8> {
        let h = SoundBlob {
            codec: SoundCodec::Vorbis,
            bus: trino_core::Bus::Music,
            looped: true,
            stream: true,
            channels: 1,
            sample_rate: rate,
            frames: frames as u32,
            payload: ogg,
        }
        .header();
        let mut b = h.to_vec();
        b.extend_from_slice(ogg);
        b
    }

    #[test]
    fn vorbis_decodes_like_the_pc_whole_and_in_stream_chunks() {
        let pcm = tone(22_050, 2.0);
        let ogg = ap::vorbis::encode(&pcm, 22_050, 6.0, 1).unwrap();
        let blob = tsn2(&ogg, 22_050, pcm.len());
        let b = SoundBlob::parse(&blob).unwrap();
        let whole = decode(&b).unwrap();
        assert_eq!((whole.rate, whole.samples.len()), (22_050, pcm.len()));
        // The PC's decode (the bake's preview) is the same samples.
        let (_, pc) = ap::vorbis::decode(&ogg).unwrap();
        assert_eq!(whole.samples, pc);
        let snr = ap::snr_db(&pcm, &whole.samples);
        assert!(snr >= 30.0, "q6: {snr:.1} dB");

        // Streamed in 8192-sample chunks: the same samples, and a loop's
        // seam goes straight back to the first sample (no padding).
        let mut d = StreamDecoder::open(
            b.codec,
            b.sample_rate,
            b.frames,
            b.channels,
            b.payload.into(),
        )
        .unwrap();
        let mut streamed = Vec::new();
        let mut chunk = Vec::new();
        while streamed.len() < pcm.len() + 8192 {
            chunk.clear();
            assert!(d.fill(&mut chunk, 8192, true));
            assert!(d.held() < 4096, "carry stays under a packet");
            streamed.extend_from_slice(&chunk);
        }
        assert_eq!(&streamed[..pcm.len()], &whole.samples[..]);
        assert_eq!(&streamed[pcm.len()..pcm.len() + 100], &whole.samples[..100]);
    }

    /// A synced crossfade's seek (Bongo-Kart #177) lands on the exact sample:
    /// from there the stream reads what the whole decode holds, at the
    /// start (headers), mid-way (a page seek) and in the last page; a PCM
    /// seek too; past the end it is refused and reads from the top.
    #[test]
    fn a_stream_seeks_to_the_exact_sample() {
        let pcm = tone(16_000, 12.0);
        let ogg = ap::vorbis::encode(&pcm, 16_000, 4.0, 1).unwrap();
        let vblob = tsn2(&ogg, 16_000, pcm.len());
        let b = SoundBlob::parse(&vblob).unwrap();
        let whole = decode(&b).unwrap().samples;
        let n = whole.len();
        for at in [1usize, 777, 8_193, 20_000, 50_000, 123_457, n - 300] {
            let mut d = StreamDecoder::open(
                b.codec,
                b.sample_rate,
                b.frames,
                b.channels,
                b.payload.into(),
            )
            .unwrap();
            assert!(d.seek(at), "{at}");
            let mut got = Vec::new();
            d.fill(&mut got, 4096, false);
            let want = &whole[at..(at + 4096).min(n)];
            assert_eq!(got.len(), want.len(), "{at}");
            let worst = got
                .iter()
                .zip(want)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 1e-5, "{at}: off by {worst}");
        }
        let mut d = StreamDecoder::open(
            b.codec,
            b.sample_rate,
            b.frames,
            b.channels,
            b.payload.into(),
        )
        .unwrap();
        assert!(!d.seek(n));
        let mut got = Vec::new();
        d.fill(&mut got, 64, false);
        assert_eq!(got, whole[..64]);
        // PCM.
        let bytes: Vec<u8> = (0..1000i16).flat_map(|s| s.to_le_bytes()).collect();
        let mut pb = SoundBlob {
            codec: SoundCodec::Pcm16,
            bus: trino_core::Bus::Music,
            looped: false,
            stream: true,
            channels: 1,
            sample_rate: 8000,
            frames: 1000,
            payload: &bytes,
        }
        .header()
        .to_vec();
        pb.extend_from_slice(&bytes);
        let p = SoundBlob::parse(&pb).unwrap();
        let mut d = StreamDecoder::open(
            p.codec,
            p.sample_rate,
            p.frames,
            p.channels,
            p.payload.into(),
        )
        .unwrap();
        assert!(d.seek(990));
        let mut got = Vec::new();
        d.fill(&mut got, 64, false);
        assert_eq!(got.len(), 10);
        assert!((got[0] - 990.0 / 32767.0).abs() < 1e-6);
    }

    /// A stereo Ogg (ADR 0074): whole, streamed and sought, both sides are the
    /// bake's own decode; under a mono header it plays as the average.
    #[test]
    fn a_stereo_ogg_streams_and_seeks_both_sides() {
        let left = tone(16_000, 6.0);
        let both: Vec<f32> = left
            .iter()
            .enumerate()
            .flat_map(|(i, &s)| [s, 0.3 * (i as f32 * 0.05).cos()])
            .collect();
        let n = left.len();
        let ogg = ap::vorbis::encode_channels(&both, 2, 16_000, 6.0, 1).unwrap();
        let (rate, channels, bake) = ap::vorbis::decode_channels(&ogg).unwrap();
        assert_eq!((rate, channels, bake.len()), (16_000, 2, n * 2));
        let open = |channels| {
            StreamDecoder::open(
                SoundCodec::Vorbis,
                16_000,
                n as u32,
                channels,
                ogg[..].into(),
            )
            .unwrap()
        };
        let mut got = Vec::new();
        open(2).fill(&mut got, n + 500, true);
        assert_eq!(got[..n * 2], bake[..], "whole");
        assert_eq!(got[n * 2..], bake[..1000], "the seam");
        for at in [777usize, 50_001, n - 300] {
            let mut d = open(2);
            assert!(d.seek(at), "{at}");
            let mut got = Vec::new();
            d.fill(&mut got, 200, false);
            let worst = got
                .iter()
                .zip(&bake[at * 2..])
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max);
            assert!(got.len() == 400 && worst < 1e-5, "{at}: off by {worst}");
        }
        let mut mono = Vec::new();
        open(1).fill(&mut mono, n, false);
        assert_eq!(mono.len(), n);
        for (i, s) in mono.iter().enumerate() {
            assert!(
                (s - (bake[i * 2] + bake[i * 2 + 1]) * 0.5).abs() < 1e-6,
                "{i}"
            );
        }
    }
}
