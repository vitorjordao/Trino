//! Stereo music on the PC (issue #197, ADR 0074), rendered offline and read
//! back sample by sample on **both** sides: what a hard-panned track plays,
//! where a loop joins, when a layer starts, what a pan does.

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master};
use trino_core::{Audio, Bus, BusFilter, MusicId, SoundId, SoundParams};
use trino_platform_pc::PcAudio;

const RATE: u32 = 8_000;
const N: usize = RATE as usize;

/// `frames` rendered frames as (left, right), a device buffer at a time.
fn render(a: &mut PcAudio, frames: usize) -> Vec<[f32; 2]> {
    let mut got = Vec::with_capacity(frames);
    let mut out = vec![0.0f32; 256 * 2];
    while got.len() < frames {
        let n = (frames - got.len()).min(256);
        a.render(&mut out[..n * 2]);
        got.extend(out[..n * 2].as_chunks::<2>().0);
    }
    got
}

fn settings(codec: Codec, auto: bool, stream: bool) -> AudioSettings {
    AudioSettings {
        codec,
        auto,
        quality: 8.0,
        stereo: true,
        sample_rate: None,
        stream,
        looped: true,
        bus: Bus::Music,
    }
}

fn bake(master: &Master, codec: Codec, auto: bool, stream: bool) -> Vec<u8> {
    audio::encode(Platform::Pc, &settings(codec, auto, stream), master, 1)
        .unwrap()
        .blob
        .unwrap()
}

/// Left and right that share nothing: a ramp up, and its square turned down.
/// A sample's value says which side it is and where it was read.
fn sides(n: usize) -> Vec<f32> {
    (0..n)
        .flat_map(|i| {
            let t = i as f32 / n as f32;
            [0.1 + 0.5 * t, -0.1 - 0.4 * t * t]
        })
        .collect()
}

/// A sine on one side only (0 left, 1 right).
fn one_side(side: usize, n: usize) -> Vec<f32> {
    (0..n)
        .flat_map(|i| {
            let s = 0.4 * (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin();
            if side == 0 { [s, 0.0] } else { [0.0, s] }
        })
        .collect()
}

fn peak(got: &[[f32; 2]], side: usize) -> f32 {
    got.iter().map(|f| f[side].abs()).fold(0.0, f32::max)
}

fn worst(got: &[[f32; 2]], want: impl Fn(usize) -> [f32; 2]) -> f32 {
    got.iter().enumerate().fold(0.0, |w, (i, f)| {
        let e = want(i);
        w.max((f[0] - e[0]).abs()).max((f[1] - e[1]).abs())
    })
}

/// The issue's acceptance: a track panned hard in its file plays on that side
/// only — loaded and streamed, PCM and Vorbis, a WAV and an Ogg source, on a
/// device at the file's rate and at another (the resamplers).
#[test]
fn a_hard_panned_track_plays_on_its_side_only() {
    for side in [0, 1] {
        let wav = Master::from_stereo(RATE, one_side(side, N));
        let ogg = audio::vorbis::encode_channels(&one_side(side, N), 2, RATE, 8.0, 3).unwrap();
        let ogg = Master::from_ogg(ogg).unwrap();
        for (name, master, codec, auto) in [
            ("wav as pcm", &wav, Codec::Pcm, false),
            ("wav as vorbis", &wav, Codec::Vorbis, true),
            ("the ogg file", &ogg, Codec::Vorbis, true),
        ] {
            for (stream, rate) in [(false, RATE), (true, RATE), (false, 11_025), (true, 11_025)] {
                let mut a = PcAudio::new_offline(rate);
                a.upload_music_blob(MusicId(1), &bake(master, codec, auto, stream))
                    .unwrap();
                a.play_music(MusicId(1), true);
                let got = render(&mut a, N / 2);
                let (on, off) = (peak(&got, side), peak(&got, 1 - side));
                assert!(
                    on > 0.38 && off < 2e-3,
                    "side {side}, {name}, stream {stream}, {rate} Hz: on {on}, off {off}"
                );
            }
        }
    }
}

/// A stereo file under a mono header (a sound effect shipped as its Ogg)
/// plays the average of its sides on both, loaded and streamed.
#[test]
fn a_stereo_file_under_a_mono_header_plays_its_average() {
    let master = Master::from_stereo(RATE, one_side(1, N));
    for stream in [false, true] {
        let mut blob = bake(&master, Codec::Vorbis, false, stream);
        assert_eq!(blob[7], 2);
        blob[7] = 1;
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_blob(MusicId(1), &blob).unwrap();
        a.play_music(MusicId(1), true);
        let got = render(&mut a, N / 2);
        assert!(got.iter().all(|f| f[0] == f[1]));
        let p = peak(&got, 0);
        assert!((p - 0.2).abs() < 0.01, "stream {stream}: {p}");
    }
}

/// Every sample of three turns of a loop, both sides, at the master's place:
/// no frame lost or repeated at the seam, streamed (the ring, the decoder)
/// and loaded.
#[test]
fn a_stereo_loop_joins_to_the_sample() {
    // Not a multiple of any buffer, chunk or packet.
    let n = N / 2 + 123;
    let src = sides(n);
    let master = Master::from_stereo(RATE, src.clone());
    for stream in [false, true] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_blob(MusicId(1), &bake(&master, Codec::Pcm, false, stream))
            .unwrap();
        a.play_music(MusicId(1), true);
        let got = render(&mut a, 3 * n + 17);
        let w = worst(&got, |i| [src[(i % n) * 2], src[(i % n) * 2 + 1]]);
        assert!(w < 1.0 / 16_000.0, "stream {stream}: off by {w}");
    }
}

/// The Vorbis loop too: each turn is the first one again, to the bit.
#[test]
fn a_stereo_vorbis_loop_repeats_exactly() {
    let n = N / 2 + 123;
    let master = Master::from_stereo(RATE, sides(n));
    for stream in [false, true] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_blob(MusicId(1), &bake(&master, Codec::Vorbis, true, stream))
            .unwrap();
        a.play_music(MusicId(1), true);
        let got = render(&mut a, 3 * n);
        assert_eq!(got[..n], got[n..2 * n], "stream {stream}");
        assert_eq!(got[..n], got[2 * n..], "stream {stream}");
        assert!(peak(&got, 0) > 0.5 && peak(&got, 1) > 0.4);
    }
}

/// A pan is a balance: it turns one side down and leaves the other alone. It
/// never carries a side into the other.
#[test]
fn music_pan_is_a_balance_on_a_stereo_track() {
    let src = sides(N);
    let play = |pan: f32| {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_stereo(MusicId(1), src.clone());
        a.set_music_pan(pan);
        a.play_music(MusicId(1), true);
        // Past the pan's own ramp.
        let got = render(&mut a, 2048);
        got[1024..].to_vec()
    };
    for (pan, l, r) in [
        (0.0, 1.0, 1.0),
        (-1.0, 1.0, 0.0),
        (1.0, 0.0, 1.0),
        (0.5, 0.5, 1.0),
        (-0.25, 1.0, 0.75),
    ] {
        let w = worst(&play(pan), |i| {
            let k = (i + 1024) * 2;
            [src[k] * l, src[k + 1] * r]
        });
        assert!(w < 1e-5, "pan {pan}: off by {w}");
    }
    // The other side of a one-sided track stays silent at the far pan.
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music_stereo(MusicId(1), one_side(0, N));
    a.set_music_pan(1.0);
    a.play_music(MusicId(1), true);
    let got = render(&mut a, 2048);
    assert_eq!(peak(&got[1024..], 1), 0.0, "nothing moves across");
    assert_eq!(peak(&got[1024..], 0), 0.0);
}

/// A mono track sounds as it always did: the same value on both sides, equal
/// to the stereo track that holds it twice.
#[test]
fn a_mono_track_is_the_same_on_both_sides() {
    let mono: Vec<f32> = one_side(0, N).iter().step_by(2).copied().collect();
    let twice: Vec<f32> = mono.iter().flat_map(|&s| [s, s]).collect();
    let run = |stereo: bool, pan: f32| {
        let mut a = PcAudio::new_offline(RATE);
        if stereo {
            a.upload_music_stereo(MusicId(1), twice.clone());
        } else {
            a.upload_music(MusicId(1), mono.clone());
        }
        a.set_music_pan(pan);
        a.play_music(MusicId(1), true);
        render(&mut a, 3000)
    };
    for pan in [0.0, 0.6, -1.0] {
        assert_eq!(run(false, pan), run(true, pan), "pan {pan}");
    }
    assert!(run(false, 0.0).iter().all(|f| f[0] == f[1]));
}

/// A synced crossfade between stereo tracks lands on the old track's frame,
/// on both sides, from a stream too.
#[test]
fn a_synced_crossfade_keeps_both_sides_in_place() {
    let n = N * 5;
    let (one, two) = (sides(n), {
        let mut s = sides(n);
        for f in s.as_chunks_mut::<2>().0 {
            f.swap(0, 1);
        }
        s
    });
    for (codec, auto, limit) in [(Codec::Pcm, false, 1e-4), (Codec::Vorbis, true, 1e-4)] {
        let blobs: Vec<Vec<u8>> = [&one, &two]
            .iter()
            .map(|s| bake(&Master::from_stereo(RATE, s.to_vec()), codec, auto, true))
            .collect();
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_blob(MusicId(1), &blobs[0]).unwrap();
        a.upload_music_blob(MusicId(2), &blobs[1]).unwrap();
        a.play_music(MusicId(2), true);
        let whole = render(&mut a, n);
        a.play_music(MusicId(1), true);
        let at = N * 3 + 77;
        render(&mut a, at);
        a.crossfade_music(MusicId(2), true, 0, true);
        let got = render(&mut a, 1024);
        let w = worst(&got, |i| whole[at + i]);
        assert!(w < limit, "{codec:?}: off by {w}");
        let p = a.music_position().unwrap();
        assert!((p - (at + 1024) as f32 / RATE as f32).abs() < 1e-3, "{p}");
    }
}

/// Layers of any channel count run on one clock: opposite tracks cancel on
/// both sides from the first sample to the last, stereo beside mono, loaded
/// beside streamed.
#[test]
fn stereo_layers_start_on_the_same_sample() {
    let src = sides(N);
    let negated: Vec<f32> = src.iter().map(|s| -s).collect();
    let pcm = |s: &[f32], stream| {
        bake(
            &Master::from_stereo(RATE, s.to_vec()),
            Codec::Pcm,
            false,
            stream,
        )
    };
    for (first, second) in [(false, false), (true, true), (false, true)] {
        let mut a = PcAudio::new_offline(RATE);
        a.upload_music_blob(MusicId(1), &pcm(&src, first)).unwrap();
        a.upload_music_blob(MusicId(2), &pcm(&negated, second))
            .unwrap();
        a.upload_music(MusicId(3), vec![0.25; N]);
        a.play_music_layers(&[MusicId(1), MusicId(2), MusicId(3)], true);
        a.set_music_layer(1, 1.0, 0);
        a.set_music_layer(2, 1.0, 0);
        let got = render(&mut a, 2 * N + 99);
        let w = worst(&got, |_| [0.25, 0.25]);
        assert!(w < 1.0 / 10_000.0, "streams {first}/{second}: off by {w}");
    }
}

/// The music bus's filter and pause treat the sides apart: a filtered side
/// stays on its side, and a held bus goes on at the same frame.
#[test]
fn filters_and_bus_pause_keep_the_sides_apart() {
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music_stereo(MusicId(1), one_side(1, N));
    a.set_bus_filter(Bus::Music, Some(BusFilter::LowPass { cutoff_hz: 1500.0 }));
    a.play_music(MusicId(1), true);
    let got = render(&mut a, N / 2);
    assert!(peak(&got, 1) > 0.35, "440 Hz passes: {}", peak(&got, 1));
    assert_eq!(peak(&got, 0), 0.0, "nothing crosses");

    let src = sides(N);
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music_stereo(MusicId(1), src.clone());
    a.play_music(MusicId(1), true);
    render(&mut a, 500);
    a.pause_bus(Bus::Music);
    let held = render(&mut a, 700);
    assert_eq!(peak(&held, 0) + peak(&held, 1), 0.0);
    a.resume_bus(Bus::Music);
    let got = render(&mut a, 700);
    let w = worst(&got, |i| [src[(500 + i) * 2], src[(500 + i) * 2 + 1]]);
    assert!(w < 1e-6, "off by {w}");
}

/// A stereo stinger keeps its sides over the ducked track, and ends.
#[test]
fn a_stereo_stinger_keeps_its_sides() {
    let mut a = PcAudio::new_offline(RATE);
    a.upload_music_stereo(MusicId(1), one_side(0, N / 4));
    a.play_stinger(MusicId(1));
    let got = render(&mut a, N / 4);
    assert!(peak(&got, 0) > 0.38 && peak(&got, 1) == 0.0);
    let after = render(&mut a, 512);
    assert_eq!(peak(&after, 0), 0.0, "it plays once");
}

/// A stereo clip through a voice: any pitch reads both sides at the same
/// place, and one bake of a sound effect stays mono.
#[test]
fn a_pitched_stereo_voice_reads_both_sides_together() {
    let src = sides(N);
    let mut a = PcAudio::new_offline(RATE);
    a.insert_sound(
        SoundId(1),
        trino_platform_pc::audio::DecodedClip::pcm(src.clone(), 2, Bus::Sfx),
    );
    for pitch in [2.0f32, 0.5, 1.5] {
        let params = SoundParams {
            pitch,
            ..SoundParams::DEFAULT
        };
        let v = a.play_voice(SoundId(1), &params, false).unwrap();
        let got = render(&mut a, 2000);
        let at = |k: f32, side: usize| {
            let (i, f) = (k as usize, k.fract());
            src[i * 2 + side] * (1.0 - f) + src[i * 2 + 2 + side] * f
        };
        let w = worst(&got, |i| {
            let k = i as f32 * pitch;
            [at(k, 0), at(k, 1)]
        });
        assert!(w < 1e-4, "pitch {pitch}: off by {w}");
        a.stop_voice(v);
        render(&mut a, 1024);
    }
}
