//! The mixer's clock and starts scheduled on it (issue #269, ADR 0076),
//! rendered offline: the sample each thing begins on is counted.

use trino_core::{Audio, AudioFeatures, Bus, DuckRule, MusicId, SoundId, SoundParams};
use trino_platform_pc::PcAudio;
use trino_platform_pc::audio::output::{Feed, Lost, OpenDevice, OutputDevice};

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

/// Three constant tracks of 0.1, 0.2 and 0.4: what sounds says which play.
fn three() -> PcAudio {
    let mut a = PcAudio::new_offline(RATE);
    for (id, v) in [(1, 0.1f32), (2, 0.2), (3, 0.4)] {
        a.upload_music(MusicId(id), vec![v; 3_000]);
    }
    a.play_music(MusicId(1), true);
    a
}

const A: f32 = 0.1;
const B: MusicId = MusicId(2);
const C: MusicId = MusicId(3);

fn near(got: f32, want: f32) -> bool {
    (got - want).abs() < 1e-5
}

/// One change waits at a time: a new one takes its place, and what plays goes
/// on until the new one's time.
#[test]
fn a_new_change_replaces_the_one_that_waits() {
    // Scheduled over scheduled, sooner and later.
    for (first, then) in [(20_000, 5_000), (5_000, 20_000)] {
        let mut a = three();
        a.schedule_music_layers(&[B], true, seconds(first));
        render(&mut a, 1_000);
        a.schedule_music_layers(&[C], true, seconds(then));
        let got = render(&mut a, 29_000);
        for (i, f) in got.iter().enumerate() {
            let want = if i + 1_000 < then { A } else { 0.4 };
            assert!(near(f[0], want), "{first}, {then}: frame {i}: {}", f[0]);
        }
        assert_eq!(a.audio_stats().voices, 1);
    }
    // A crossfade now over a scheduled change.
    for layers in [true, false] {
        let mut a = three();
        a.schedule_music_layers(&[B], true, seconds(20_000));
        render(&mut a, 1_000);
        if layers {
            a.crossfade_music_layers(&[C], true, 20);
        } else {
            a.crossfade_music(C, true, 20, false);
        }
        let got = render(&mut a, 29_000);
        assert!(near(got[0][0], A), "{layers}: no jump: {}", got[0][0]);
        for (i, f) in got.iter().enumerate().skip(960 + 441) {
            assert!(near(f[0], 0.4), "{layers}: frame {i}: {}", f[0]);
        }
        assert_eq!(a.audio_stats().voices, 1);
    }
}

/// Called off, a change leaves the music as it was: every layer, the silent
/// ones too, and their controls.
#[test]
fn a_waiting_change_can_be_called_off() {
    let mut a = three();
    a.play_music_layers(&[MusicId(1), B], true);
    render(&mut a, 500);
    a.schedule_music_crossfade(&[C], true, seconds(5_000), 20, true);
    assert_eq!(a.music_layer(1), None);
    render(&mut a, 1_000);
    a.cancel_music_change();
    assert_eq!((a.music_layer(0), a.music_layer(1)), (Some(1.0), Some(0.0)));
    assert!(render(&mut a, 9_000).iter().all(|f| near(f[0], A)));
    a.set_music_layer(1, 1.0, 0);
    assert!(near(render(&mut a, 100)[99][0], 0.3));
    // With none waiting, nothing: one whose time came stays.
    a.cancel_music_change();
    a.schedule_music_layers(&[C], true, seconds(11_000));
    render(&mut a, 1_000);
    a.cancel_music_change();
    assert!(near(render(&mut a, 100)[0][0], 0.4));
}

/// Paused while a change waits, the music goes on when let go before its
/// time; let go after, the new one plays.
#[test]
fn a_pause_keeps_the_music_a_change_waits_for() {
    for (held, want) in [(1_000, A), (8_000, 0.4)] {
        let mut a = three();
        a.schedule_music_layers(&[C], true, seconds(5_000));
        render(&mut a, 500);
        a.pause_music();
        render(&mut a, held);
        a.resume_music();
        let got = render(&mut a, 8_000);
        assert!(near(got[0][0], want), "{held}: {}", got[0][0]);
        assert!(near(got[7_999][0], 0.4));
        assert_eq!(a.audio_stats().voices, 1);
    }
}

/// A scheduled change with a fade starts it on its sample, and in sync takes
/// over where the music is then: one track fading into itself doesn't show.
#[test]
fn a_scheduled_crossfade_starts_on_its_sample_and_in_sync() {
    let at = 7_777;
    let saw = |i: usize| 0.1 + (i % 6_000) as f32 / 6_000.0 * 0.5;
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music(MusicId(1), (0..6_000).map(saw).collect());
    a.play_music(MusicId(1), true);
    let mut got = render(&mut a, 1_000);
    a.schedule_music_crossfade(&[MusicId(1)], true, seconds(at), 20, true);
    got.extend(render(&mut a, 20_000));
    for (i, f) in got.iter().enumerate() {
        assert!((f[0] - saw(i)).abs() < 1e-4, "frame {i}: {}", f[0]);
    }
    // Two tracks: the first whole up to the sample, then both sides move.
    let mut a = three();
    a.schedule_music_crossfade(&[C], true, seconds(at), 20, false);
    let got = render(&mut a, 12_000);
    assert!(got[..at].iter().all(|f| near(f[0], A)));
    for (i, f) in got.iter().enumerate().skip(at) {
        let k = ((i - at) as f32 / 960.0).min(1.0);
        // A ramp's last buffer is drawn to its end.
        if !(960 - 441..960 + 441).contains(&(i - at)) {
            assert!((f[0] - (A + k * 0.3)).abs() < 2e-3, "frame {i}: {}", f[0]);
        }
    }
}

/// A layer faded in while its set still waits ramps from the set's start, at
/// the rate it was asked for, wherever in a buffer that falls.
#[test]
fn a_waiting_layer_ramps_from_its_start() {
    let at = 4_600; // 190 frames into a buffer
    let mut a = three();
    a.schedule_music_layers(&[B, C], true, seconds(at));
    a.set_music_layer(1, 1.0, 100);
    let got = render(&mut a, 12_000);
    assert!(got[..at].iter().all(|f| near(f[0], A)));
    for (i, f) in got.iter().enumerate().skip(at).take(4_500) {
        let want = 0.2 + 0.4 * (i - at) as f32 / 4_800.0;
        assert!(
            (f[0] - want).abs() < 1e-3,
            "frame {i}: {}, not {want}",
            f[0]
        );
    }
}

/// Held music waits for the change's time as playing music does: silent, and
/// gone then. The new set isn't held.
#[test]
fn a_scheduled_change_keeps_held_music_until_its_time() {
    let mut a = three();
    render(&mut a, 100);
    a.pause_music();
    a.schedule_music_layers(&[C], true, seconds(2_000));
    assert_eq!(a.audio_stats().voices, 2);
    assert!(!a.music_paused());
    let got = render(&mut a, 4_000);
    assert_eq!(first(&got, 0), 1_900);
    assert!(near(got[1_900][0], 0.4));
    assert_eq!(a.audio_stats().voices, 1);
    a.resume_music();
    assert!(near(render(&mut a, 100)[99][0], 0.4), "it stays gone");
}

/// A menu's case: the music is held, a change is scheduled (over another that
/// waited, or not) and called off. Let go, the music goes on from its sample;
/// let go without calling it off, it plays to the change's time.
#[test]
fn held_music_comes_back_from_a_change_called_off() {
    let saw = |i: usize| 0.1 + (i % 6_000) as f32 / 6_000.0 * 0.5;
    for (waited, cancel, fade) in [
        (false, true, 0),
        (true, true, 0),
        (false, true, 20),
        (true, false, 0),
        (false, false, 0),
    ] {
        let what = format!("{waited}, {cancel}, {fade}");
        let mut a = three();
        a.upload_music(MusicId(4), (0..6_000).map(saw).collect());
        a.play_music(MusicId(4), true);
        render(&mut a, 1_000);
        if waited {
            a.schedule_music_layers(&[B], true, seconds(9_000));
        }
        a.pause_music();
        a.schedule_music_crossfade(&[C], true, seconds(5_000), fade, false);
        assert!(render(&mut a, 500).iter().all(|f| f[0] == 0.0), "{what}");
        if cancel {
            a.cancel_music_change();
            assert!(a.music_paused(), "{what}");
        }
        a.resume_music();
        let got = render(&mut a, 12_000);
        // Frame 0 is the clock's 1 500.
        let until = if cancel { got.len() } else { 3_500 };
        for (i, f) in got.iter().enumerate() {
            let want = if i < until { saw(1_000 + i) } else { 0.4 };
            assert!((f[0] - want).abs() < 1e-4, "{what}: frame {i}: {}", f[0]);
        }
        assert_eq!(a.audio_stats().voices, 1, "{what}");
    }
}

/// With no device ever, no one-shot is kept, whatever its time: the clock it
/// would wait on never moves.
#[test]
fn a_scheduled_one_shot_without_a_device_waits_only_ahead() {
    let mut a = PcAudio::with_device(Unplugged);
    a.upload_sound(SoundId(1), vec![0.5; 700]);
    for at in [0.0, f64::NAN, 1.0] {
        let v = a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, false, at);
        assert!(!a.voice_playing(v.unwrap()), "{at}");
    }
    assert_eq!(a.audio_stats().voices, 0);
    assert!(
        a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, true, 0.0)
            .is_some_and(|v| a.voice_playing(v)),
        "a loop is held"
    );
}

struct Unplugged;
impl OutputDevice for Unplugged {
    fn open(&mut self, _: Feed, _: Lost) -> Option<OpenDevice> {
        None
    }
}

/// An infinite time is refused; without a device there is no clock, and the
/// backend says so.
#[test]
fn what_cannot_be_scheduled_is_refused() {
    let mut a = three();
    a.upload_sound(SoundId(1), vec![0.5; 700]);
    for at in [f64::INFINITY, f64::NEG_INFINITY] {
        let v = a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, true, at);
        assert_eq!(v, None);
        a.schedule_music_layers(&[C], true, at);
        a.schedule_music_crossfade(&[C], true, at, 20, true);
    }
    assert_eq!(a.audio_stats().voices, 1);
    assert!(render(&mut a, 2_000).iter().all(|f| near(f[0], A)));

    let a = PcAudio::with_device(Unplugged);
    assert!(!a.audio_features().schedule);
    assert_eq!(a.audio_clock(), None);
}
