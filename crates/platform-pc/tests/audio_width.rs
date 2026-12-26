//! A stereo track as a voice, with a volume and no duck, and the music's
//! width (issue #297, ADR 0074 §8): rendered offline and read back sample by
//! sample on both sides.

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master};
use trino_core::{Audio, Bus, MusicId, SoundParams};
use trino_platform_pc::PcAudio;

const RATE: u32 = 8_000;
const N: usize = RATE as usize;
/// Frames the music takes to a new width (`mixer::WIDTH_GLIDE_MS`).
const GLIDE: usize = 80;
const THEME: MusicId = MusicId(1);
const OTHER: MusicId = MusicId(2);

/// `frames` frames, `buffer` at a time.
fn render_by(a: &mut PcAudio, frames: usize, buffer: usize) -> Vec<[f32; 2]> {
    let mut got = Vec::with_capacity(frames);
    let mut out = vec![0.0f32; buffer * 2];
    while got.len() < frames {
        let n = (frames - got.len()).min(buffer);
        a.render(&mut out[..n * 2]);
        got.extend(out[..n * 2].as_chunks::<2>().0);
    }
    got
}

fn render(a: &mut PcAudio, frames: usize) -> Vec<[f32; 2]> {
    render_by(a, frames, 256)
}

/// Left and right that share nothing; `k` tells two tracks apart.
fn sides(k: f32) -> Vec<f32> {
    (0..N)
        .flat_map(|i| {
            let t = i as f32 / N as f32;
            [k * (0.1 + 0.5 * t), k * (-0.1 - 0.4 * t * t)]
        })
        .collect()
}

fn average(stereo: &[f32]) -> Vec<f32> {
    let frames = stereo.as_chunks::<2>().0.iter();
    frames.map(|[l, r]| (l + r) / 2.0).collect()
}

fn volume(volume: f32) -> SoundParams {
    SoundParams {
        volume,
        ..SoundParams::DEFAULT
    }
}

/// The ways a track is held in memory.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Held {
    Floats,
    Bits16,
    Stream,
}
const WAYS: [Held; 3] = [Held::Floats, Held::Bits16, Held::Stream];

fn upload(a: &mut PcAudio, id: MusicId, samples: &[f32], how: Held) {
    if how == Held::Floats {
        a.upload_music_stereo(id, samples.to_vec());
        return;
    }
    let settings = AudioSettings {
        codec: Codec::Pcm,
        auto: false,
        quality: 8.0,
        stereo: true,
        sample_rate: None,
        stream: how == Held::Stream,
        looped: true,
        bus: Bus::Music,
    };
    let master = Master::from_stereo(RATE, samples.to_vec());
    let baked = audio::encode(Platform::Pc, &settings, &master, 1).unwrap();
    a.upload_music_blob(id, &baked.blob.unwrap()).unwrap();
}

#[track_caller]
fn close(what: &str, got: &[[f32; 2]], want: impl Fn(usize) -> [f32; 2]) {
    for (i, f) in got.iter().enumerate() {
        let w = want(i);
        for side in 0..2 {
            let off = (f[side] - w[side]).abs();
            assert!(off < 1e-4, "{what}: frame {i}, side {side} off by {off}");
        }
    }
}

/// The issue's first part: both sides at the game's volume over music that
/// keeps its own, to the frame the voice ends on.
#[test]
fn a_music_voice_plays_both_sides_at_its_volume_and_ducks_nothing() {
    let src = sides(1.0);
    for how in WAYS {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music(OTHER, vec![0.25; 100]);
        upload(&mut a, THEME, &src, how);
        a.play_music(OTHER, true);
        let v = a.play_music_voice(THEME, &volume(0.5), false).unwrap();
        assert!(a.voice_playing(v) && !a.stinger_playing());
        let got = render(&mut a, N + 500);
        close(&format!("{how:?}"), &got, |i| match src.get(i * 2) {
            Some(l) => [0.25 + 0.5 * l, 0.25 + 0.5 * src[i * 2 + 1]],
            None => [0.25; 2],
        });
        assert!(!a.voice_playing(v), "{how:?}: it plays once");
    }
    let mut a = PcAudio::new_offline(RATE);
    assert_eq!(a.play_music_voice(THEME, &volume(1.0), false), None);
}

/// It follows its bus and the voice calls, and none of the music's controls.
#[test]
fn a_music_voice_is_steered_as_a_voice() {
    let src = sides(1.0);
    let at = |i: usize, k: f32| [src[i * 2] * k, src[i * 2 + 1] * k];
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music_stereo(THEME, src.clone());
    let v = a.play_music_voice(THEME, &volume(1.0), false).unwrap();
    a.set_music_width(0.0);
    a.set_music_pan(1.0);
    a.pause_music();
    a.stop_music();
    close("the music's controls", &render(&mut a, 500), |i| at(i, 1.0));
    a.set_voice(v, &volume(0.25));
    close("its volume", &render(&mut a, 500), |i| at(500 + i, 0.25));
    a.set_bus_volume(Bus::Music, 0.5);
    close("its bus", &render(&mut a, 500), |i| at(1000 + i, 0.125));
    a.pause_bus(Bus::Music);
    close("held", &render(&mut a, 500), |_| [0.0; 2]);
    assert!(a.voice_playing(v));
    a.resume_bus(Bus::Music);
    close("let go", &render(&mut a, 500), |i| at(1500 + i, 0.125));
    a.stop_voice(v);
    close("stopped", &render(&mut a, 500), |_| [0.0; 2]);
    // On another bus the music's volume is not its own.
    let on_ui = volume(1.0).on(Bus::Ui);
    a.play_music_voice(THEME, &on_ui, true).unwrap();
    close("another bus", &render(&mut a, 500), |i| at(i, 1.0));
}

/// The stinger is the one before: gain 1, its own sides, the music at 0.3.
#[test]
fn the_plain_stinger_is_unchanged_by_the_width() {
    let src = sides(1.0);
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music(OTHER, vec![0.25; 100]);
    a.upload_music_stereo(THEME, src.clone());
    a.set_music_width(0.0);
    a.play_music(OTHER, true);
    a.play_stinger(THEME);
    for (i, f) in render(&mut a, N).iter().enumerate() {
        let music = 0.25f32 * 0.3;
        assert_eq!(*f, [music + src[i * 2], music + src[i * 2 + 1]]);
    }
}

/// Each side at each width, however the track is held: 0 is the average.
#[test]
fn the_width_turns_the_sides_difference_down() {
    let src = sides(1.0);
    for how in WAYS {
        for (asked, width) in [(1.0, 1.0), (0.5, 0.5), (0.0, 0.0), (-3.0, 0.0), (9.0, 1.0)] {
            let mut a = PcAudio::new_offline(RATE);
            upload(&mut a, THEME, &src, how);
            a.set_music_width(asked);
            assert_eq!(a.music_width(), width);
            a.play_music(THEME, true);
            close(&format!("{how:?}, {asked}"), &render(&mut a, N), |i| {
                let (l, r) = (src[i * 2], src[i * 2 + 1]);
                let (mid, side) = ((l + r) / 2.0, (l - r) / 2.0 * width);
                [mid + side, mid - side]
            });
        }
    }
    let mut a = PcAudio::new_offline(RATE);
    a.set_music_width(0.5);
    a.set_music_width(f32::NAN);
    assert_eq!(a.music_width(), 1.0);
}

/// Width 1 is the file to the bit: never asked for, asked for, and come back
/// to once the glide is over.
#[test]
fn width_one_changes_no_sample() {
    for how in WAYS {
        let run = |set: fn(&mut PcAudio)| {
            let mut a = PcAudio::new_offline(RATE);
            upload(&mut a, THEME, &sides(1.0), how);
            a.set_music_pan(0.3);
            a.play_music(THEME, true);
            set(&mut a);
            render(&mut a, 2 * 256);
            a.set_music_width(1.0);
            render(&mut a, 256);
            render(&mut a, N)
        };
        let plain = run(|_| {});
        assert!(plain == run(|a| a.set_music_width(1.0)), "{how:?}");
        assert!(plain == run(|a| a.set_music_width(0.2)), "{how:?}: back");
    }
}

/// A change glides: no step larger than its share of the glide, whatever the
/// device's buffer, and asking again on every buffer doesn't hold it back.
#[test]
fn a_new_width_glides_without_a_step() {
    for buffer in [16, 64, 256] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_stereo(THEME, [0.5, -0.5].repeat(N));
        a.play_music(THEME, true);
        let mut got = render_by(&mut a, buffer, buffer);
        while got.len() < 2 * GLIDE + 2 * buffer {
            a.set_music_width(0.0);
            got.extend(render_by(&mut a, buffer, buffer));
        }
        for side in 0..2 {
            let step = got
                .windows(2)
                .map(|w| (w[1][side] - w[0][side]).abs())
                .fold(0.0, f32::max);
            let share = 0.5 / GLIDE as f32;
            assert!(step < share * 1.01, "{buffer}: a step of {step}");
        }
        assert_eq!(got.last(), Some(&[0.0, 0.0]), "{buffer}: it arrives");
    }
}

/// Music held while the width changes comes back at it: nothing was heard to
/// glide from.
#[test]
fn held_music_comes_back_at_the_new_width() {
    for bus in [false, true] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_stereo(THEME, [0.5, -0.25].repeat(N));
        a.play_music(THEME, true);
        render(&mut a, 100);
        if bus {
            a.pause_bus(Bus::Music);
        } else {
            a.pause_music();
        }
        a.set_music_width(0.0);
        render(&mut a, 100);
        a.resume_bus(Bus::Music);
        a.resume_music();
        close("let go", &render(&mut a, 100), |_| [0.125; 2]);
    }
}

/// At width 0 stereo music is the mono music of its average in all it does:
/// layers with their gains, both sides of a crossfade begun before the width
/// or after, a scheduled change, a pan.
#[test]
fn layers_and_crossfades_follow_the_width() {
    type Play = fn(&mut PcAudio);
    let ways: [(&str, Play); 5] = [
        ("one track", |a| a.play_music(THEME, true)),
        ("layers", |a| {
            a.play_music_layers(&[THEME, OTHER], true);
            a.set_music_layer(1, 0.6, 50);
        }),
        ("a crossfade", |a| {
            a.play_music(THEME, true);
            render(a, 300);
            a.crossfade_music(OTHER, true, 200, true);
        }),
        ("a crossfade of layers", |a| {
            a.play_music_layers(&[THEME, OTHER], true);
            render(a, 300);
            a.crossfade_music_layers(&[OTHER, THEME], true, 200);
        }),
        ("a scheduled change", |a| {
            a.play_music(THEME, true);
            a.schedule_music_crossfade(&[OTHER], true, 0.1, 100, false);
        }),
    ];
    let (one, other) = (sides(1.0), sides(-0.5));
    for (name, play) in ways {
        for pan in [0.0, -0.4] {
            for first in [true, false] {
                let run = |stereo: bool| {
                    let mut a = PcAudio::new_offline(RATE);
                    for (id, s) in [(THEME, &one), (OTHER, &other)] {
                        if stereo {
                            a.upload_music_stereo(id, s.clone());
                        } else {
                            a.upload_music(id, average(s));
                        }
                    }
                    a.set_music_pan(pan);
                    if stereo && first {
                        a.set_music_width(0.0);
                    }
                    play(&mut a);
                    if stereo && !first {
                        a.set_music_width(0.0);
                    }
                    // Past the glide of a width set after the start.
                    let skip = if first { 0 } else { 256 };
                    render(&mut a, skip);
                    render(&mut a, 2000)
                };
                let mono = run(false);
                let what = format!("{name}, pan {pan}, width first {first}");
                close(&what, &run(true), |i| mono[i]);
            }
        }
    }
}
