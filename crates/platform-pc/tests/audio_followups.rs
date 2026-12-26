//! The audio follow-ups (#198) through the `Audio` trait on the PC backend,
//! rendered offline: a wider pitch range, holding a bus, the music's pan and
//! the high-pass and band-pass bus filters.

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{AudioSettings, Codec, Master};
use trino_core::{
    Audio, Bus, BusFilter, DuckRule, MusicId, PITCH_WIDE_MAX, PITCH_WIDE_MIN, SoundId, SoundParams,
    VoiceId,
};
use trino_platform_pc::PcAudio;

const RATE: u32 = 8_000;
const STEP: usize = 64;

fn offline() -> PcAudio {
    PcAudio::new_offline(RATE)
}

/// Left and right channels of `frames` rendered frames, a device buffer at
/// a time (offline streams refill between buffers).
fn render_lr(a: &mut PcAudio, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
    let mut out = vec![0.0f32; 256 * 2];
    while l.len() < frames {
        let n = (frames - l.len()).min(256);
        a.render(&mut out[..n * 2]);
        for f in out[..n * 2].chunks(2) {
            l.push(f[0]);
            r.push(f[1]);
        }
    }
    (l, r)
}

fn render(a: &mut PcAudio, frames: usize) -> Vec<f32> {
    render_lr(a, frames).0
}

fn at(pitch: f32) -> SoundParams {
    SoundParams {
        pitch,
        ..SoundParams::DEFAULT
    }
}

/// Frames until `voice` stops playing, `STEP` at a time.
fn length_of(a: &mut PcAudio, voice: VoiceId) -> usize {
    let mut n = 0;
    while a.voice_playing(voice) {
        render(a, STEP);
        n += STEP;
        assert!(n < RATE as usize * 60, "never ends");
    }
    n
}

/// The issue's acceptance: a voice at 0.3 and at 3 lasts the expected time.
#[test]
fn a_voice_at_0_3_and_at_3_lasts_the_expected_time() {
    let mut a = offline();
    let one_second = RATE as usize;
    a.upload_sound(SoundId(1), vec![0.2; one_second]);
    let lone = {
        let v = a.play_voice(SoundId(1), &at(1.0), false).unwrap();
        length_of(&mut a, v)
    };
    assert!(lone.abs_diff(one_second) <= STEP);
    for (pitch, expected) in [
        (0.3f32, one_second as f32 / 0.3),
        (3.0, one_second as f32 / 3.0),
        (PITCH_WIDE_MIN, one_second as f32 * 4.0),
        (PITCH_WIDE_MAX, one_second as f32 / 4.0),
    ] {
        let v = a.play_voice(SoundId(1), &at(pitch), false).unwrap();
        let n = length_of(&mut a, v);
        assert!(
            (n as f32 - expected).abs() <= 2.0 * STEP as f32,
            "pitch {pitch}: {n} frames, wanted {expected}"
        );
    }
    // Past the PC's ends: held there, never stuck.
    let slow = a.play_voice(SoundId(1), &at(0.01), false).unwrap();
    assert!(length_of(&mut a, slow).abs_diff(one_second * 4) <= 2 * STEP);
    let fast = a.play_voice(SoundId(1), &at(99.0), false).unwrap();
    assert!(length_of(&mut a, fast).abs_diff(one_second / 4) <= 2 * STEP);
    // The same through `set_voice_pitch` and `set_voice`, and a one-shot.
    let v = a.play_voice(SoundId(1), &at(1.0), false).unwrap();
    a.set_voice_pitch(v, 3.0);
    assert!(length_of(&mut a, v).abs_diff(one_second / 3) <= 2 * STEP);
    let v = a.play_voice(SoundId(1), &at(1.0), false).unwrap();
    a.set_voice(v, &at(0.3));
    assert!(length_of(&mut a, v).abs_diff((one_second as f32 / 0.3) as usize) <= 2 * STEP);
    a.play_sound_with(SoundId(1), &at(3.0));
    let shot = render(&mut a, one_second);
    let last = shot.iter().rposition(|&s| s != 0.0).unwrap();
    assert!(last.abs_diff(one_second / 3) <= 2 * STEP, "{last}");
}

/// A ramp 0..1 over `n` samples: a sample's value says where it was read.
fn ramp(n: usize) -> Vec<f32> {
    (0..n).map(|i| i as f32 / n as f32).collect()
}

/// The issue's acceptance: `pause_bus(Bus::Sfx)` holds every voice on that
/// bus, loops included, `resume_bus` continues from the same sample, and the
/// other buses play on.
#[test]
fn pause_bus_holds_every_voice_and_resume_continues_from_the_same_sample() {
    let setup = |a: &mut PcAudio| {
        a.upload_sound(SoundId(1), ramp(1000)); // a one-shot
        a.upload_sound(SoundId(2), ramp(300).iter().map(|v| v * 0.2).collect()); // a loop
        a.upload_sound(SoundId(3), vec![0.1; 64]); // the UI's
        a.upload_music(MusicId(1), vec![0.2; 64]);
        a.play_voice(SoundId(1), &SoundParams::DEFAULT, false)
            .unwrap();
        a.play_voice(SoundId(2), &SoundParams::DEFAULT, true)
            .unwrap();
        a.play_voice(SoundId(3), &SoundParams::DEFAULT.on(Bus::Ui), true)
            .unwrap();
        a.play_music(MusicId(1), true);
    };
    let (mut held, mut control) = (offline(), offline());
    setup(&mut held);
    setup(&mut control);
    let before = render(&mut held, 100);
    held.pause_bus(Bus::Sfx);
    assert!(held.bus_paused(Bus::Sfx) && !held.bus_paused(Bus::Ui));
    let during = render(&mut held, 50);
    // Only the UI's 0.1 and the music's 0.2 sound while the effects wait.
    assert!(during.iter().all(|&s| (s - 0.3).abs() < 1e-6), "{during:?}");
    held.resume_bus(Bus::Sfx);
    assert!(!held.bus_paused(Bus::Sfx));
    let after = render(&mut held, 100);
    let reference = render(&mut control, 200);
    assert_eq!(before, reference[..100], "before the pause: as the control");
    assert_eq!(after, reference[100..], "the same sample, the same mix");
}

#[test]
fn a_held_voice_stays_alive_a_sound_started_held_waits_and_the_master_holds_all() {
    let mut a = offline();
    a.upload_sound(SoundId(1), ramp(400));
    let v = a
        .play_voice(SoundId(1), &SoundParams::DEFAULT, false)
        .unwrap();
    a.pause_bus(Bus::Sfx);
    render(&mut a, 1000);
    assert!(a.voice_playing(v), "held, not ended");
    // Started while held: silent until resumed, then from its first sample.
    a.play_sound(SoundId(1));
    assert!(render(&mut a, 100).iter().all(|&s| s == 0.0));
    a.resume_bus(Bus::Sfx);
    let s = render(&mut a, 3);
    assert!(s[0].abs() < 1e-6, "from its first sample: {s:?}");
    assert!(
        (s[1] - 2.0 / 400.0).abs() < 1e-5,
        "both start together: {s:?}"
    );
    // The master holds every bus.
    let mut m = offline();
    m.upload_sound(SoundId(1), vec![0.3; 100]);
    m.upload_music(MusicId(1), vec![0.2; 100]);
    m.play_sound(SoundId(1));
    m.play_music(MusicId(1), true);
    m.pause_bus(Bus::Master);
    assert!(render(&mut m, 50).iter().all(|&s| s == 0.0));
    assert!(m.bus_paused(Bus::Master) && !m.bus_paused(Bus::Sfx));
    m.resume_bus(Bus::Master);
    let s = render(&mut m, 4);
    assert!((s[0] - 0.5).abs() < 1e-6, "{s:?}");
}

/// A held bus sounds nothing, so it ducks nothing.
#[test]
fn a_held_bus_ducks_nothing() {
    let mut a = offline();
    a.upload_sound(SoundId(1), vec![0.1; RATE as usize * 4]);
    a.upload_music(MusicId(1), vec![0.2; 64]);
    a.set_duck(DuckRule::new(Bus::Voice, Bus::Music, 0.2, 0, 0));
    a.play_music(MusicId(1), true);
    a.play_voice(SoundId(1), &SoundParams::DEFAULT.on(Bus::Voice), false)
        .unwrap();
    render(&mut a, 64);
    assert!((a.bus_duck(Bus::Music) - 0.2).abs() < 1e-6);
    a.pause_bus(Bus::Voice);
    render(&mut a, 64);
    assert_eq!(
        a.bus_duck(Bus::Music),
        1.0,
        "the held dialogue ducks nothing"
    );
    a.resume_bus(Bus::Voice);
    render(&mut a, 64);
    assert!((a.bus_duck(Bus::Music) - 0.2).abs() < 1e-6);
}

/// A streamed sound on a held bus waits too: its decoder isn't drained and
/// the stream picks up where it stopped.
#[test]
fn a_streamed_sound_on_a_held_bus_stops_pulling_samples() {
    let n = RATE as usize * 6;
    let samples: Vec<f32> = (0..n)
        .map(|i| 0.4 * (i as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin())
        .collect();
    let settings = AudioSettings {
        codec: Codec::Vorbis,
        auto: false,
        quality: 4.0,
        stereo: false,
        sample_rate: None,
        stream: true,
        looped: true,
        bus: Bus::Sfx,
    };
    let master = Master::new(RATE, samples);
    let blob = trino_asset_pipeline::audio::encode(Platform::Pc, &settings, &master, 1)
        .unwrap()
        .blob
        .unwrap();
    let mut a = offline();
    a.upload_sound_blob(SoundId(1), &blob).unwrap();
    let v = a
        .play_voice(SoundId(1), &SoundParams::DEFAULT, true)
        .unwrap();
    render(&mut a, 2000);
    let streamed = a.audio_stats().streamed_frames;
    assert!(streamed >= 2000, "playing: {streamed}");
    a.pause_bus(Bus::Sfx);
    assert!(render(&mut a, 2000).iter().all(|&s| s == 0.0));
    assert_eq!(a.audio_stats().streamed_frames, streamed, "held");
    assert!(a.voice_playing(v));
    a.resume_bus(Bus::Sfx);
    let s = render(&mut a, 2000);
    assert!(s.iter().any(|&x| x.abs() > 0.1), "plays on");
    assert!(a.audio_stats().streamed_frames >= streamed + 2000);
}

#[test]
fn music_pan_places_the_music_and_new_tracks_start_there() {
    let mut a = offline();
    a.upload_music(MusicId(1), vec![0.5; 64]);
    a.upload_music(MusicId(2), vec![0.25; 64]);
    assert_eq!(a.music_pan(), 0.0);
    a.play_music(MusicId(1), true);
    let (l, r) = render_lr(&mut a, 8);
    assert!(
        l.iter().chain(&r).all(|&s| (s - 0.5).abs() < 1e-6),
        "centered"
    );
    a.set_music_pan(1.0);
    assert_eq!(a.music_pan(), 1.0);
    let (l, r) = render_lr(&mut a, 8);
    assert!(l.iter().all(|&s| s == 0.0), "hard right: {l:?}");
    assert!(r.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    a.set_music_pan(-0.5);
    let (l, r) = render_lr(&mut a, 8);
    assert!(
        (l[0] - 0.5).abs() < 1e-6 && (r[0] - 0.25).abs() < 1e-6,
        "{l:?} {r:?}"
    );
    // A track started later (a new one, a crossfade's, layers) starts there.
    a.play_music(MusicId(2), true);
    let (l, r) = render_lr(&mut a, 4);
    assert!((l[0] - 0.25).abs() < 1e-6 && (r[0] - 0.125).abs() < 1e-6);
    a.crossfade_music(MusicId(1), true, 0, false);
    let (l, r) = render_lr(&mut a, 4);
    assert!((l[0] - 0.5).abs() < 1e-6 && (r[0] - 0.25).abs() < 1e-6);
    a.play_music_layers(&[MusicId(2), MusicId(1)], true);
    a.set_music_layer(1, 1.0, 0);
    let (l, r) = render_lr(&mut a, 4);
    assert!((l[0] - 0.75).abs() < 1e-6 && (r[0] - 0.375).abs() < 1e-6);
    // A stinger stays centered; out of range and NaN are kept in range.
    a.upload_music(MusicId(3), vec![0.1; 64]);
    a.set_music_pan(1.0);
    a.play_stinger(MusicId(3));
    let (l, _) = render_lr(&mut a, 4);
    assert!(l[0] > 0.0, "the stinger's left ear: {l:?}");
    a.set_music_pan(7.0);
    assert_eq!(a.music_pan(), 1.0);
    a.set_music_pan(f32::NAN);
    assert_eq!(a.music_pan(), 0.0);
}

fn tone(hz: f32, n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 * (i as f32 * hz * std::f32::consts::TAU / 48_000.0).sin())
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// The high-pass and the band-pass through the trait: read back as set, cut
/// what they should, and taking them off restores the bus sample for sample.
#[test]
fn high_pass_and_band_pass_filters_through_the_trait() {
    let rate = 48_000u32;
    let run = |hz: f32, filter: Option<BusFilter>| {
        let mut a = PcAudio::new_offline(rate);
        a.upload_sound(SoundId(1), tone(hz, rate as usize / 2));
        a.set_bus_filter(Bus::Sfx, filter);
        assert_eq!(a.bus_filter(Bus::Sfx), filter);
        a.play_sound(SoundId(1));
        let mut out = vec![0.0f32; rate as usize / 2 * 2];
        for chunk in out.chunks_mut(512) {
            a.render(chunk);
        }
        let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
        rms(&left[4800..])
    };
    let plain = |hz| run(hz, None);
    let hp = Some(BusFilter::HighPass { cutoff_hz: 1000.0 });
    assert!(
        run(8000.0, hp) > 0.95 * plain(8000.0),
        "the high pass passes"
    );
    assert!(
        run(100.0, hp) < 0.02 * plain(100.0),
        "and cuts a decade below"
    );
    let bp = Some(BusFilter::BandPass {
        low_hz: 300.0,
        high_hz: 3000.0,
    });
    assert!(run(1000.0, bp) > 0.9 * plain(1000.0), "the band passes");
    assert!(run(40.0, bp) < 0.05 * plain(40.0), "its low end is cut");
    assert!(
        run(15_000.0, bp) < 0.05 * plain(15_000.0),
        "its high end too"
    );
    // Edges given the other way round make the same band.
    let flipped = Some(BusFilter::BandPass {
        low_hz: 3000.0,
        high_hz: 300.0,
    });
    assert!((run(40.0, flipped) - run(40.0, bp)).abs() < 1e-6);
    // Off again: sample for sample (after the 5 ms fade).
    let mut a = PcAudio::new_offline(rate);
    a.upload_sound(SoundId(1), vec![0.3; rate as usize]);
    a.set_bus_filter(Bus::Sfx, bp);
    a.play_voice(SoundId(1), &SoundParams::DEFAULT, true)
        .unwrap();
    let mut buf = vec![0.0f32; 512 * 2];
    a.render(&mut buf);
    a.set_bus_filter(Bus::Sfx, None);
    assert_eq!(a.bus_filter(Bus::Sfx), None);
    for _ in 0..2 {
        a.render(&mut buf);
    }
    assert!(buf.iter().all(|&s| s == 0.3), "dry again");
}
