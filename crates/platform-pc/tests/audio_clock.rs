//! The mixer's clock and starts scheduled on it (issue #269, ADR 0076),
//! rendered offline: the sample each thing begins on is counted.

use trino_core::{Audio, AudioFeatures, Bus, DuckRule, MusicId, SoundId, SoundParams};
use trino_platform_pc::PcAudio;

const RATE: u32 = 48_000;

/// `frames` frames, in device buffers of a size that lines up with nothing.
fn render(a: &mut PcAudio, frames: usize) -> Vec<[f32; 2]> {
    let mut got = Vec::with_capacity(frames);
    let mut out = [0.0f32; 441 * 2];
    while got.len() < frames {
        let n = (frames - got.len()).min(441);
        a.render(&mut out[..n * 2]);
        got.extend(out[..n * 2].as_chunks::<2>().0);
    }
    got
}

/// The first frame a side sounds in.
fn first(got: &[[f32; 2]], side: usize) -> usize {
    got.iter().position(|f| f[side] != 0.0).unwrap()
}

fn panned(pan: f32) -> SoundParams {
    SoundParams {
        pan,
        ..SoundParams::DEFAULT
    }
}

fn seconds(frame: usize) -> f64 {
    frame as f64 / RATE as f64
}

/// The clock counts the frames that were mixed, playing or not.
#[test]
fn the_clock_counts_what_was_mixed() {
    let mut a = PcAudio::new_offline(RATE);
    assert!(a.audio_features().schedule);
    assert_eq!(a.audio_features(), AudioFeatures::ALL);
    assert_eq!(a.audio_clock(), Some(0.0));
    render(&mut a, 12_345);
    assert_eq!(a.audio_clock(), Some(seconds(12_345)));
    a.pause_bus(Bus::Master);
    render(&mut a, 55);
    assert_eq!(a.audio_clock(), Some(seconds(12_400)));
}

/// The issue's acceptance: two voices given one time start on the same
/// sample, asked for in different frames; and on the sample of that time.
#[test]
fn voices_at_one_time_start_on_one_sample() {
    for at in [2_000usize, 2_205, 2_206, 30_001] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_sound(SoundId(1), vec![0.5; 700]);
        a.upload_sound(SoundId(2), vec![0.25; 900]);
        let mut got = render(&mut a, 100);
        let v = a
            .schedule_voice(SoundId(1), &panned(-1.0), false, seconds(at))
            .unwrap();
        got.extend(render(&mut a, 1_000));
        let w = a
            .schedule_voice(SoundId(2), &panned(1.0), false, seconds(at))
            .unwrap();
        // Waiting: it plays, at its start, and holds nothing back.
        assert!(a.voice_playing(v) && a.voice_playing(w));
        assert_eq!(a.voice_position(v), Some(0.0));
        got.extend(render(&mut a, 32_000));
        assert_eq!((first(&got, 0), first(&got, 1)), (at, at));
        let len = |side: usize| got.iter().filter(|f| f[side] != 0.0).count();
        assert_eq!((len(0), len(1)), (700, 900), "whole, from the first sample");
        assert!(!a.voice_playing(v) && !a.voice_playing(w));
    }
}

/// A time that passed, or none at all, is now.
#[test]
fn a_time_that_passed_is_now() {
    for at in [0.0, -1.0, f64::NAN, seconds(499), seconds(500)] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_sound(SoundId(1), vec![0.5; 700]);
        render(&mut a, 500);
        a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, false, at)
            .unwrap();
        assert_eq!(first(&render(&mut a, 600), 0), 0, "{at}");
    }
}

/// Stopped before its time, a voice never sounds; and one that waits doesn't
/// duck a bus.
#[test]
fn a_waiting_voice_can_be_stopped() {
    let mut a = PcAudio::new_offline(RATE);
    a.upload_sound(SoundId(1), vec![0.5; 700]);
    let v = a
        .schedule_voice(SoundId(1), &SoundParams::DEFAULT, true, seconds(2_000))
        .unwrap();
    a.set_duck(DuckRule {
        trigger: Bus::Sfx,
        target: Bus::Music,
        level: 0.2,
        attack_ms: 0,
        release_ms: 0,
    });
    render(&mut a, 1_000);
    assert_eq!(a.bus_duck(Bus::Music), 1.0);
    a.stop_voice(v);
    assert!(render(&mut a, 4_000).iter().all(|f| *f == [0.0, 0.0]));
}

/// A set of layers takes over on its sample: the old one's last is the one
/// before, and every new layer starts together.
#[test]
fn layers_take_over_on_the_sample() {
    let n = 5_000;
    let one = |side: usize| -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let s = 0.1 + i as f32 / n as f32 * 0.1;
                if side == 0 { [s, 0.0] } else { [0.0, s] }
            })
            .collect()
    };
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music(MusicId(1), vec![-0.5; 3_000]);
    a.upload_music_stereo(MusicId(2), one(0));
    a.upload_music_stereo(MusicId(3), one(1));
    a.play_music(MusicId(1), true);
    let mut got = render(&mut a, 1_000);
    let at = 7_777;
    a.schedule_music_layers(&[MusicId(2), MusicId(3)], true, seconds(at));
    // From the call on the controls are the new set's.
    a.set_music_layer(1, 1.0, 0);
    got.extend(render(&mut a, 10_000));
    for (i, f) in got.iter().enumerate() {
        let want = if i < at {
            [-0.5; 2]
        } else {
            [one(0)[((i - at) % n) * 2]; 2]
        };
        if i > at + 40 && i < got.len() - 40 && i % 97 != 0 {
            continue; // `one` is slow: the seam whole, the rest by samples
        }
        assert!(
            (f[0] - want[0]).abs() < 1e-6 && (f[1] - want[1]).abs() < 1e-6,
            "frame {i}: {f:?}, not {want:?}"
        );
    }
    let late = got[at + 100];
    assert!(late[0] > 0.1 && late[1] > 0.1);
}

/// Held through its time, a voice starts when it is let go, from the top;
/// let go before it, on its sample.
#[test]
fn a_held_bus_holds_a_scheduled_voice() {
    for (hold, want) in [(1_000, 3_000), (4_000, 4_000)] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_sound(SoundId(1), vec![0.5; 700]);
        a.pause_bus(Bus::Sfx);
        let params = SoundParams::DEFAULT.on(Bus::Sfx);
        a.schedule_voice(SoundId(1), &params, false, seconds(3_000))
            .unwrap();
        let mut got = render(&mut a, hold);
        a.resume_bus(Bus::Sfx);
        got.extend(render(&mut a, 6_000));
        assert_eq!(first(&got, 0), want);
        assert_eq!(got.iter().filter(|f| f[0] != 0.0).count(), 700);
    }
}
