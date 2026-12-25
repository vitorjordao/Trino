//! Decoded clips kept in 16 bits (issue #269, ADR 0077): half the memory, the
//! same mix within a 16-bit step a voice.

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master};
use trino_core::{Audio, Bus, MusicId, SoundId, SoundParams};
use trino_platform_pc::PcAudio;
use trino_platform_pc::audio::{decode_blob_limit, resample_channels};

const RATE: u32 = 22_050;
/// The device's.
const OUT: u32 = 48_000;
const STEP: f32 = 1.0 / 32_767.0;

fn render(a: &mut PcAudio, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    out.chunks_mut(1024).for_each(|b| a.render(b));
    out
}

/// A tone with overtones, `gain` loud, `channels` interleaved.
fn tone(n: usize, channels: usize, gain: f32) -> Vec<f32> {
    (0..n * channels)
        .map(|i| {
            let t = (i / channels) as f32 / RATE as f32 * std::f32::consts::TAU;
            let hz = 330.0 + 170.0 * (i % channels) as f32;
            ((t * hz).sin() * 0.7 + (t * hz * 3.1).sin() * 0.3) * gain
        })
        .collect()
}

fn bake(samples: &[f32], channels: usize, codec: Codec) -> Vec<u8> {
    let master = if channels == 2 {
        Master::from_stereo(RATE, samples.to_vec())
    } else {
        Master::new(RATE, samples.to_vec())
    };
    let settings = AudioSettings {
        codec,
        auto: false,
        quality: 6.0,
        stereo: channels == 2,
        sample_rate: None,
        stream: false,
        looped: false,
        bus: Bus::Sfx,
    };
    audio::encode(Platform::Pc, &settings, &master, 1)
        .unwrap()
        .blob
        .unwrap()
}

/// The clip as it was kept before: decoded and resampled, in f32.
fn as_f32(blob: &[u8]) -> Vec<f32> {
    let b = trino_core::SoundBlob::parse(blob).unwrap();
    let c = b.channels as usize;
    let (rate, mut s) =
        decode_blob_limit(b.codec, b.sample_rate, c, b.payload, usize::MAX).unwrap();
    s.truncate(b.frames as usize * c);
    resample_channels(&s, c, rate, OUT)
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |w, (x, y)| w.max((x - y).abs()))
}

/// The issue's acceptance: the memory is half, and the mix differs from the
/// f32 one by at most a 16-bit step for each voice: eight at once, at their
/// own volumes and pitches.
#[test]
fn a_decoded_effect_takes_half_the_memory_and_mixes_the_same() {
    for codec in [Codec::Pcm, Codec::Vorbis] {
        let blob = bake(&tone(RATE as usize, 1, 0.1), 1, codec);
        let full = as_f32(&blob);
        let mut old = PcAudio::new_offline(OUT);
        old.upload_sound(SoundId(1), full.clone());
        let mut new = PcAudio::new_offline(OUT);
        new.upload_sound_blob(SoundId(1), &blob).unwrap();
        assert_eq!(old.audio_stats().resident_bytes as usize, full.len() * 4);
        assert_eq!(new.audio_stats().resident_bytes as usize, full.len() * 2);
        let voices = 8;
        for a in [&mut old, &mut new] {
            for i in 0..voices {
                let params = SoundParams {
                    volume: 1.0 - i as f32 * 0.1,
                    pan: i as f32 * 0.25 - 1.0,
                    pitch: 0.5 + i as f32 * 0.25,
                    ..SoundParams::DEFAULT
                };
                a.play_voice(SoundId(1), &params, i % 2 == 0).unwrap();
            }
        }
        let (a, b) = (render(&mut old, 60_000), render(&mut new, 60_000));
        assert!(a.iter().any(|s| s.abs() > 0.2));
        let w = worst(&a, &b);
        assert!(w <= voices as f32 * STEP, "{codec:?}: {} steps", w / STEP);
        assert!(w > 0.0, "it isn't kept in f32");
    }
}

/// A clip that goes past full scale isn't cut at it: turned down, it plays
/// its peaks.
#[test]
fn a_clip_past_full_scale_keeps_its_peaks() {
    // A square wave at full scale: the codec rounds its edges past it.
    let square: Vec<f32> = (0..RATE as usize / 2)
        .map(|i| if i / 40 % 2 == 0 { 1.0 } else { -1.0 })
        .collect();
    let blob = bake(&square, 1, Codec::Vorbis);
    let full = as_f32(&blob);
    let peak = full.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(peak > 1.0, "the fixture must overshoot: {peak}");
    let mut a = PcAudio::new_offline(OUT);
    a.upload_sound_blob(SoundId(1), &blob).unwrap();
    let params = SoundParams {
        volume: 0.5,
        ..SoundParams::DEFAULT
    };
    a.play_voice(SoundId(1), &params, false).unwrap();
    let got = render(&mut a, full.len());
    for (i, f) in got.as_chunks::<2>().0.iter().enumerate() {
        assert!((f[0] - full[i] * 0.5).abs() <= STEP, "frame {i}");
    }
}

/// A stereo track loaded whole is kept the same way, sides in place.
#[test]
fn a_whole_stereo_track_keeps_its_sides() {
    let blob = bake(&tone(RATE as usize, 2, 0.5), 2, Codec::Vorbis);
    let full = as_f32(&blob);
    let mut a = PcAudio::new_offline(OUT);
    a.upload_music_blob(MusicId(1), &blob).unwrap();
    assert_eq!(a.audio_stats().resident_bytes as usize, full.len() * 2);
    a.play_music(MusicId(1), true);
    let got = render(&mut a, full.len() / 2);
    // Rounded, not cut: half a step.
    assert!(worst(&got, &full) <= STEP * 0.51);
    assert!(worst(&got, &vec![0.0; full.len()]) > 0.4);
}
