//! The output device lost and opened again (issue #269, ADR 0075), a voice's
//! position, and layers replaced with a fade: through `PcAudio`, with a
//! device the test holds instead of the sound card.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master};
use trino_core::math::Vec3;
use trino_core::{
    Audio, Bus, Listener, MusicId, SoundEmitter, SoundId, SoundParams, VoiceId, VoicePool,
};
use trino_platform_pc::PcAudio;
use trino_platform_pc::audio::output::{Feed, Lost, OpenDevice, OutputDevice};

const RATE: u32 = 8_000;
const N: usize = RATE as usize;
/// A device buffer.
const BUFFER: usize = 256;

/// What the test holds of an open device.
struct Line {
    feed: Feed,
    lost: Lost,
    rate: u32,
}

/// A device under the test's control: plugged or not, at a rate, pulled when
/// the test says.
#[derive(Clone)]
struct Bench {
    line: Arc<Mutex<Option<Line>>>,
    plugged: Arc<AtomicBool>,
    rate: Arc<Mutex<u32>>,
}

/// Dropped by the output thread when it closes the device.
struct Close(Arc<Mutex<Option<Line>>>);

impl Drop for Close {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

impl OutputDevice for Bench {
    fn open(&mut self, feed: Feed, lost: Lost) -> Option<OpenDevice> {
        if !self.plugged.load(Ordering::SeqCst) {
            return None;
        }
        let rate = *self.rate.lock().unwrap();
        *self.line.lock().unwrap() = Some(Line { feed, lost, rate });
        Some(OpenDevice {
            rate,
            keep: Box::new(Close(self.line.clone())),
        })
    }
}

impl Bench {
    fn new() -> Self {
        Bench {
            line: Arc::default(),
            plugged: Arc::new(AtomicBool::new(true)),
            rate: Arc::new(Mutex::new(RATE)),
        }
    }

    /// `frames` frames of what the device plays.
    fn pull(&self, frames: usize) -> Vec<[f32; 2]> {
        let mut line = self.line.lock().unwrap();
        let line = line.as_mut().expect("an open device");
        let mut got = Vec::new();
        let mut out = [0.0f32; BUFFER * 2];
        while got.len() < frames {
            let n = (frames - got.len()).min(BUFFER);
            line.feed.fill(&mut out[..n * 2], line.rate);
            got.extend(out[..n * 2].as_chunks::<2>().0);
        }
        got
    }

    /// The device goes away, and stays away until [`Bench::plug`].
    fn unplug(&self, audio: &PcAudio) {
        self.plugged.store(false, Ordering::SeqCst);
        let lost = self.line.lock().unwrap().as_ref().unwrap().lost.clone();
        // A dead device may say so more than once.
        lost.report();
        lost.report();
        wait("closed", || !audio.device_playing());
        wait("dropped", || self.line.lock().unwrap().is_none());
    }

    fn plug(&self, audio: &PcAudio) {
        self.plugged.store(true, Ordering::SeqCst);
        wait("opened again", || audio.device_playing());
    }
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "never {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A ramp up on the left, down on the right: a value says where it was read.
fn ramp(n: usize) -> Vec<f32> {
    (0..n)
        .flat_map(|i| {
            let t = i as f32 / n as f32;
            [t * 0.25, -t * 0.25]
        })
        .collect()
}

fn blob(samples: Vec<f32>, codec: Codec) -> Vec<u8> {
    let settings = AudioSettings {
        codec,
        auto: false,
        quality: 8.0,
        stereo: true,
        sample_rate: None,
        stream: true,
        looped: true,
        bus: Bus::Music,
    };
    let master = Master::from_stereo(RATE, samples);
    audio::encode(Platform::Pc, &settings, &master, 1)
        .unwrap()
        .blob
        .unwrap()
}

/// The issue's acceptance: after a loss, the sound comes back with every
/// voice, layer and stream at the very sample it had reached.
#[test]
fn everything_goes_on_where_it_was_when_the_device_comes_back() {
    let scene = |a: &mut PcAudio| {
        a.upload_sound(
            SoundId(1),
            (0..N).map(|i| (i as f32 * 0.01).sin() * 0.2).collect(),
        );
        a.upload_music_blob(MusicId(1), &blob(ramp(N * 2), Codec::Pcm))
            .unwrap();
        a.upload_music_stereo(MusicId(2), ramp(N * 2 + 700));
        a.play_music_layers(&[MusicId(1), MusicId(2)], true);
        a.set_music_layer(1, 1.0, 100);
        a.play_voice(SoundId(1), &SoundParams::DEFAULT, true)
            .unwrap();
        a.play_sound_with(
            SoundId(1),
            &SoundParams {
                pan: 0.5,
                pitch: 0.5,
                ..SoundParams::DEFAULT
            },
        );
    };
    // The same game with a device that never fails.
    let mut steady = PcAudio::new_offline(RATE);
    scene(&mut steady);
    let mut want = Vec::new();
    let mut out = [0.0f32; BUFFER * 2];
    for _ in 0..24 {
        steady.render(&mut out);
        want.extend_from_slice(out.as_chunks::<2>().0);
    }

    let bench = Bench::new();
    let mut a = PcAudio::with_device(bench.clone());
    assert!(a.device_playing() && a.device_reopened() == 0);
    scene(&mut a);
    let mut got = bench.pull(BUFFER * 5);
    for round in 1..=2 {
        bench.unplug(&a);
        let position = a.music_position();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            a.music_position(),
            position,
            "nothing moves without a device"
        );
        bench.plug(&a);
        assert_eq!(a.device_reopened(), round);
        got.extend(bench.pull(BUFFER * 5));
    }
    assert_eq!(got.len(), BUFFER * 15);
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        let off = (g[0] - w[0]).abs().max((g[1] - w[1]).abs());
        assert!(off < 1e-6, "sample {i}: {g:?}, not {w:?}");
    }
}

/// The new device may run at another rate: the mix is resampled for it, at
/// the same pitch, across its buffers, and what plays keeps its place.
#[test]
fn a_new_device_at_another_rate_plays_the_same_music() {
    for to in [11_025u32, 6_000, 16_000] {
        let bench = Bench::new();
        let mut a = PcAudio::with_device(bench.clone());
        let src = ramp(N * 4);
        a.upload_music_stereo(MusicId(1), src.clone());
        a.play_music(MusicId(1), true);
        bench.pull(1000);
        bench.unplug(&a);
        *bench.rate.lock().unwrap() = to;
        bench.plug(&a);
        assert_eq!(a.sample_rate(), RATE, "the mixer keeps its rate");
        let got = bench.pull(to as usize);
        for (i, g) in got.iter().enumerate() {
            let at = 1000.0 + i as f64 * RATE as f64 / to as f64;
            let value = (at / (N * 4) as f64 * 0.25) as f32;
            let off = (g[0] - value).abs().max((g[1] + value).abs());
            assert!(off < 1e-5, "{to} Hz, sample {i}: {g:?}, not ±{value}");
        }
        // One second of the device is one second of music.
        let p = a.music_position().unwrap();
        assert!((p - (1000.0 / RATE as f32 + 1.0)).abs() < 2e-3, "{p}");
    }
}

/// No device at the start: silent, as before, with nothing left waiting.
#[test]
fn without_a_device_the_backend_is_silent() {
    let bench = Bench::new();
    bench.plugged.store(false, Ordering::SeqCst);
    let mut a = PcAudio::with_device(bench);
    assert!(!a.device_playing());
    a.upload_sound(SoundId(1), vec![0.1; 100]);
    a.play_sound(SoundId(1));
    for _ in 0..30 {
        let v = a.play_voice(SoundId(1), &SoundParams::DEFAULT, false);
        assert!(!a.voice_playing(v.unwrap()), "over at once");
    }
    assert_eq!(a.audio_stats().voices, 0, "nothing piles up");
}

/// Effects asked for while the device was gone don't wait for it to burst out
/// together, steered or not; a loop does wait.
#[test]
fn one_shots_without_a_device_are_not_born() {
    for streamed in [false, true] {
        let bench = Bench::new();
        let mut a = PcAudio::with_device(bench.clone());
        if streamed {
            a.upload_sound_blob(SoundId(1), &blob(vec![0.05; N * 2], Codec::Pcm))
                .unwrap();
        } else {
            a.upload_sound(SoundId(1), vec![0.05; N]);
        }
        a.play_sound(SoundId(1));
        let peak = |got: Vec<[f32; 2]>| got.iter().fold(0.0f32, |m, f| m.max(f[0].abs()));
        assert!((peak(bench.pull(BUFFER)) - 0.05).abs() < 1e-3);
        bench.unplug(&a);
        for _ in 0..200 {
            a.play_sound(SoundId(1));
            let v = a.play_voice(SoundId(1), &SoundParams::DEFAULT, false);
            assert!(!a.voice_playing(v.unwrap()), "over at once");
        }
        assert_eq!(a.audio_stats().voices, 1, "the one from before");
        let now = a.audio_clock().unwrap();
        for at in [now, now - 1.0, f64::NAN] {
            let v = a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, false, at);
            assert!(!a.voice_playing(v.unwrap()), "{at} is now");
        }
        // One ahead keeps its time on the clock, which stands still.
        let v = a.schedule_voice(SoundId(1), &SoundParams::DEFAULT, false, now + 60.0);
        assert!(a.voice_playing(v.unwrap()));
        a.stop_voice(v.unwrap());
        let held = a.play_voice(SoundId(1), &SoundParams::DEFAULT, true);
        assert!(held.is_some(), "200 one-shots took no voice");
        bench.plug(&a);
        let back = peak(bench.pull(BUFFER));
        assert!((back - 0.1).abs() < 1e-3, "two sounds, not 200: {back}");
        // With the device back a one-shot plays again.
        a.play_sound(SoundId(1));
        assert!((peak(bench.pull(BUFFER)) - 0.15).abs() < 1e-3);
    }
}

/// Without its device a pool's one-shot takes no loop's voice, however high
/// it ranks: the loop goes on from where it stood.
#[test]
fn a_pools_one_shot_without_a_device_steals_nothing() {
    let bench = Bench::new();
    let mut a = PcAudio::with_device(bench.clone());
    a.upload_sound(SoundId(1), vec![0.05; N]);
    let mut pool = VoicePool::<4>::new();
    let ears = Listener {
        pos: Vec3::ZERO,
        right: Vec3::new(1.0, 0.0, 0.0),
    };
    pool.set_listener(ears, Vec3::ZERO);
    let engine = SoundEmitter {
        looped: true,
        priority: 1,
        ..SoundEmitter::new(SoundId(1), Vec3::ZERO, 10.0)
    };
    pool.play_voice_at(&mut a, &engine).unwrap();
    bench.pull(BUFFER);
    bench.unplug(&a);
    for _ in 0..50 {
        let shot = SoundEmitter::new(SoundId(1), Vec3::ZERO, 10.0);
        pool.play_voice_at(&mut a, &shot);
        pool.update(&mut a);
    }
    assert_eq!(pool.stats().stolen, 0);
    assert_eq!(a.audio_stats().voices, 1, "the loop");
}

/// A closed device that speaks late takes nothing from the open one.
#[test]
fn a_late_word_from_a_closed_device_is_ignored() {
    let bench = Bench::new();
    let a = PcAudio::with_device(bench.clone());
    let old = bench.line.lock().unwrap().as_ref().unwrap().lost.clone();
    bench.unplug(&a);
    bench.plug(&a);
    for _ in 0..3 {
        old.report();
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(200) {
        assert!(a.device_playing(), "the open device was closed");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(a.device_reopened(), 1);
}

/// A device that dies as it opens, every time, counting the tries.
struct Dying(Arc<AtomicU32>);

impl OutputDevice for Dying {
    fn open(&mut self, _: Feed, lost: Lost) -> Option<OpenDevice> {
        self.0.fetch_add(1, Ordering::SeqCst);
        lost.report();
        Some(OpenDevice {
            rate: RATE,
            keep: Box::new(()),
        })
    }
}

/// Tries wait longer and longer (250 ms, 500 ms, ...) instead of spinning.
#[test]
fn a_device_that_dies_as_it_opens_is_not_tried_without_pause() {
    let tries = Arc::new(AtomicU32::new(0));
    let a = PcAudio::with_device(Dying(tries.clone()));
    wait("tried again", || tries.load(Ordering::SeqCst) >= 2);
    std::thread::sleep(Duration::from_millis(400));
    let n = tries.load(Ordering::SeqCst);
    assert!(n <= 4, "{n} tries in under a second");
    drop(a);
}

fn render(a: &mut PcAudio, frames: usize) -> Vec<[f32; 2]> {
    let mut got = Vec::new();
    let mut out = [0.0f32; BUFFER * 2];
    while got.len() < frames {
        let n = (frames - got.len()).min(BUFFER);
        a.render(&mut out[..n * 2]);
        got.extend(out[..n * 2].as_chunks::<2>().0);
    }
    got
}

/// The issue's acceptance: a position reads back what was set within a
/// sample, and the sound plays from there — loaded and streamed.
#[test]
fn a_voice_position_reads_back_and_plays_from_there() {
    let n = N * 5;
    let src = ramp(n);
    let mono: Vec<f32> = src.iter().step_by(2).copied().collect();
    for streamed in [false, true] {
        for looped in [false, true] {
            let mut a = PcAudio::new_offline(RATE);
            if streamed {
                a.upload_sound_blob(SoundId(1), &blob(src.clone(), Codec::Pcm))
                    .unwrap();
            } else {
                a.upload_sound(SoundId(1), mono.clone());
            }
            let v = a
                .play_voice(SoundId(1), &SoundParams::DEFAULT, looped)
                .unwrap();
            assert_eq!(a.voice_position(v), Some(0.0));
            render(&mut a, 777);
            let at = a.voice_position(v).unwrap();
            assert!((at * RATE as f64 - 777.0).abs() < 1e-6, "{at}");
            for seconds in [3.21037, 0.0, 1.0 / 3.0, 4.999] {
                assert!(a.set_voice_position(v, seconds));
                let back = a.voice_position(v).unwrap();
                assert!(
                    (back - seconds).abs() <= 1.0 / RATE as f64,
                    "{seconds} reads back {back}"
                );
                let frame = (seconds * RATE as f64).round() as usize;
                let got = render(&mut a, 4);
                let off = (got[0][0] - src[frame * 2]).abs();
                assert!(
                    off < 1e-4,
                    "streamed {streamed}: sample {frame} off by {off}"
                );
            }
            // Past the end: a loop wraps, a one-shot is over.
            assert!(a.set_voice_position(v, 5.0 + 2.5));
            render(&mut a, 1);
            assert_eq!(a.voice_playing(v), looped);
            if looped {
                let at = a.voice_position(v).unwrap();
                // One frame played since.
                assert!((at - 2.5 - 1.0 / RATE as f64).abs() < 1e-6, "{at}");
                // What no clock says is the start.
                for bad in [f64::NAN, -3.0] {
                    assert!(a.set_voice_position(v, bad));
                    assert_eq!(a.voice_position(v), Some(0.0));
                }
            }
            // No place at all: refused, and it plays on.
            if looped {
                for no in [f64::INFINITY, f64::NEG_INFINITY] {
                    assert!(!a.set_voice_position(v, no));
                    assert_eq!(a.voice_position(v), Some(0.0));
                }
            }
            a.stop_voice(v);
            assert_eq!(a.voice_position(v), None);
            assert!(!a.set_voice_position(v, 0.0));
        }
    }
    assert_eq!(PcAudio::new_offline(RATE).voice_position(VoiceId(9)), None);
}

/// A pitched voice's position is its sound's own time.
#[test]
fn a_pitched_voice_passes_its_sound_faster() {
    let mut a = PcAudio::new_offline(RATE);
    a.upload_sound(SoundId(1), vec![0.1; N * 4]);
    let params = SoundParams {
        pitch: 2.0,
        ..SoundParams::DEFAULT
    };
    let v = a.play_voice(SoundId(1), &params, false).unwrap();
    render(&mut a, N);
    assert!((a.voice_position(v).unwrap() - 2.0).abs() < 1e-3);
}

/// The largest jump between two samples of `got`, on either side.
fn jump(got: &[[f32; 2]]) -> f32 {
    got.windows(2).fold(0.0, |m, w| {
        m.max((w[1][0] - w[0][0]).abs())
            .max((w[1][1] - w[0][1]).abs())
    })
}

/// The issue's acceptance: replacing layers with a fade never moves by more
/// than the fade's own step from one sample to the next.
#[test]
fn replaced_layers_fade_without_a_jump() {
    let mut a = PcAudio::new_offline(RATE);
    // Constant tracks: every change of a sample is a change of gain.
    for (id, v) in [(1, 0.3), (2, 0.2), (3, 0.1), (4, 0.4)] {
        a.upload_music(MusicId(id), vec![v; N]);
    }
    a.play_music_layers(&[MusicId(1), MusicId(2)], true);
    a.set_music_layer(1, 0.5, 0);
    let mut got = render(&mut a, 300);
    assert!((got[299][0] - 0.4).abs() < 1e-6, "0.3 and half of 0.2");
    a.crossfade_music_layers(&[MusicId(3), MusicId(4)], true, 500);
    // Not a whole number of buffers.
    let fade = N / 2;
    got.extend(render(&mut a, fade + 600));
    // Both sets move at once: at most the sum of their steps.
    let step = (0.4 + 0.1) / fade as f32;
    let worst = jump(&got);
    assert!(worst <= step * 1.01, "{worst} for a step of {step}");
    let last = got.last().unwrap()[0];
    assert!((last - 0.1).abs() < 1e-6, "only the new layer 0: {last}");
    assert_eq!((a.music_layer(0), a.music_layer(1)), (Some(1.0), Some(0.0)));
    assert_eq!(a.audio_stats().voices, 2, "the old set is gone");
    // The fade is there: half way, half of each.
    let mid = got[300 + fade / 2][0];
    assert!((mid - 0.25).abs() < 0.02, "{mid}");
    // Without a fade it cuts, as `play_music_layers` always did.
    a.crossfade_music_layers(&[MusicId(4)], true, 0);
    assert!((render(&mut a, 1)[0][0] - 0.4).abs() < 1e-6);
    // Paused music has nothing to fade: the new set starts at once.
    a.pause_music();
    render(&mut a, 10);
    a.crossfade_music_layers(&[MusicId(1)], true, 500);
    assert!(!a.music_paused());
    assert!((render(&mut a, 1)[0][0] - 0.3).abs() < 1e-6);
    assert_eq!(a.audio_stats().voices, 1);
}

/// A stereo track played as a voice (issue #297) goes on from its sample too,
/// at its volume and beside music that isn't ducked, loaded or streamed.
#[test]
fn a_music_voice_comes_back_where_it_was() {
    let src = ramp(N);
    for stream in [false, true] {
        let bench = Bench::new();
        let mut a = PcAudio::with_device(bench.clone());
        a.upload_music(MusicId(1), vec![0.5; N]);
        if stream {
            a.upload_music_blob(MusicId(2), &blob(src.clone(), Codec::Pcm))
                .unwrap();
        } else {
            a.upload_music_stereo(MusicId(2), src.clone());
        }
        a.play_music(MusicId(1), true);
        let half = SoundParams {
            volume: 0.5,
            ..SoundParams::DEFAULT
        };
        let v = a.play_music_voice(MusicId(2), &half, false).unwrap();
        let mut got = bench.pull(1000);
        bench.unplug(&a);
        assert!(a.voice_playing(v), "stream {stream}");
        // One asked for now is over, not refused: nothing plays it later.
        let late = a.play_music_voice(MusicId(2), &half, false).unwrap();
        assert!(!a.voice_playing(late));
        bench.plug(&a);
        got.extend(bench.pull(1000));
        for (i, f) in got.iter().enumerate() {
            for side in 0..2 {
                let want = 0.5 + 0.5 * src[i * 2 + side];
                let off = (f[side] - want).abs();
                assert!(off < 1e-4, "stream {stream}, frame {i}, side {side}: {off}");
            }
        }
    }
}
