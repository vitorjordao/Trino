//! Stereo tracks through the bake (issue #197, ADR 0074): two channels on the
//! PC and the Web for `[music.*]`, the very same mono bytes as before for the
//! consoles and for sound effects.

use std::collections::BTreeMap;
use std::path::Path;

use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master, vorbis, write_wav};
use trino_asset_pipeline::{Platform, bake_all, decode_master};
use trino_core::{Bus, MusicId, SoundBlob};

const RATE: u32 = 22_050;
const FRAMES: usize = RATE as usize + 77;

/// Two sides with nothing in common.
fn stereo() -> Vec<f32> {
    (0..FRAMES)
        .flat_map(|i| {
            let t = i as f32 / RATE as f32 * std::f32::consts::TAU;
            [0.5 * (t * 440.0).sin(), 0.3 * (t * 1250.0).sin()]
        })
        .collect()
}

/// What the bake always made of a stereo file.
fn average(samples: &[f32]) -> Vec<f32> {
    samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|f| (f[0] + f[1]) * 0.5)
        .collect()
}

fn settings(codec: Codec, stream: bool) -> AudioSettings {
    AudioSettings {
        codec,
        auto: true,
        quality: 6.0,
        stereo: true,
        sample_rate: None,
        stream,
        looped: true,
        bus: Bus::Music,
    }
}

/// The acceptance: the consoles bake the same bytes from a stereo master as
/// from its mono average — each codec, streamed or not, resampled or not.
#[test]
fn the_consoles_bake_a_stereo_master_byte_for_byte_as_its_average() {
    let both = Master::from_stereo(RATE, stereo());
    let mono = Master::new(RATE, average(&stereo()));
    assert_eq!(both.samples, mono.samples);
    for (platform, codec) in [
        (Platform::N64, Codec::Vadpcm),
        (Platform::N64, Codec::Pcm),
        (Platform::N3ds, Codec::DspAdpcm),
        (Platform::N3ds, Codec::Pcm),
    ] {
        for stream in [false, true] {
            for sample_rate in [None, Some(11_025)] {
                let mut s = settings(codec, stream);
                s.sample_rate = sample_rate;
                let a = audio::encode(platform, &s, &both, 1).unwrap();
                let b = audio::encode(platform, &s, &mono, 1).unwrap();
                assert_eq!(a.channels, 1, "{platform:?}");
                assert_eq!(a.decoded, b.decoded, "{platform:?} {codec:?}");
                assert_eq!(a.bytes, b.bytes, "{platform:?} {codec:?}");
                assert_eq!(a.blob, b.blob, "{platform:?} {codec:?}");
            }
        }
    }
}

/// The two sides keep their places on the PC and the Web, in every codec.
#[test]
fn a_stereo_track_keeps_its_sides_on_the_pc_and_the_web() {
    let master = Master::from_stereo(RATE, stereo());
    for platform in [Platform::Pc, Platform::Web] {
        for codec in [Codec::Pcm, Codec::Vorbis] {
            let e = audio::encode(platform, &settings(codec, true), &master, 1).unwrap();
            let blob = SoundBlob::parse(e.blob.as_ref().unwrap()).unwrap();
            assert_eq!((blob.channels, e.channels), (2, 2));
            assert_eq!(blob.frames as usize, FRAMES, "frames are per channel");
            let got = e.decoded.as_ref().unwrap();
            assert_eq!(got.len(), FRAMES * 2);
            // Each side against its own source: swapped or summed sides are
            // tens of dB under this.
            for side in 0..2 {
                let one =
                    |s: &[f32]| -> Vec<f32> { s.iter().skip(side).step_by(2).copied().collect() };
                let snr = audio::snr_db(&one(&stereo()), &one(got));
                assert!(snr > 20.0, "{platform:?} {codec:?} side {side}: {snr:.1}");
            }
        }
        // Another rate resamples each side by itself.
        let mut s = settings(Codec::Pcm, false);
        s.sample_rate = Some(11_025);
        let e = audio::encode(platform, &s, &master, 1).unwrap();
        let got = e.decoded.as_ref().unwrap();
        assert_eq!((e.rate, e.channels), (11_025, 2));
        assert_eq!(got.len(), e.frames * 2);
        for side in 0..2 {
            let one = |s: &[f32]| -> Vec<f32> { s.iter().skip(side).step_by(2).copied().collect() };
            let want = audio::from_pcm16(&audio::to_pcm16(&audio::resample(
                &one(&stereo()),
                RATE,
                11_025,
            )));
            assert_eq!(one(got), want, "side {side}");
        }
    }
}

/// Mono costs what it did: a mono master, and a stereo file whose sides are
/// equal, bake the bytes they always baked.
#[test]
fn mono_and_two_equal_sides_bake_the_old_bytes() {
    let mono = average(&stereo());
    let twice: Vec<f32> = mono.iter().flat_map(|&s| [s, s]).collect();
    let same = Master::from_stereo(RATE, twice);
    assert!(same.stereo.is_none(), "two equal sides are one");
    for platform in Platform::ALL {
        let codec = Codec::auto(platform);
        let mut old = settings(codec, true);
        old.stereo = false;
        let want = audio::encode(platform, &old, &Master::new(RATE, mono.clone()), 1).unwrap();
        for m in [&same, &Master::new(RATE, mono.clone())] {
            let e = audio::encode(platform, &settings(codec, true), m, 1).unwrap();
            assert_eq!((e.channels, &e.blob), (1, &want.blob), "{platform:?}");
        }
    }
}

/// A project on disk: `[music.*]` is stereo on the PC and the Web, the same
/// file under `[sounds.*]` stays mono (it has a place in the world), and an
/// Ogg source ships as it is.
#[test]
fn only_music_keeps_two_channels_and_an_ogg_ships_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("assets/shared");
    std::fs::create_dir_all(&shared).unwrap();
    write_wav(&shared.join("two.wav"), RATE, 2, &stereo()).unwrap();
    write_wav(&shared.join("one.wav"), RATE, 1, &average(&stereo())).unwrap();
    let ogg = vorbis::encode_channels(&stereo(), 2, RATE, 4.0, 9).unwrap();
    std::fs::write(shared.join("two.ogg"), &ogg).unwrap();
    std::fs::write(
        dir.path().join("assets/manifest.toml"),
        "version = 1\n[music.wav]\nfile = \"two.wav\"\n[music.ogg]\nfile = \"two.ogg\"\n\
         [music.mono]\nfile = \"one.wav\"\n[music.jingle]\nfile = \"two.wav\"\nloop = false\n\
         stream = false\n[sounds.fx]\nfile = \"two.wav\"\n[sounds.fx_ogg]\nfile = \"two.ogg\"\n",
    )
    .unwrap();
    for platform in [Platform::Pc, Platform::Web] {
        let out = dir.path().join(platform.key());
        bake_all(&dir.path().join("assets"), platform, &out).unwrap();
        let assets = trino_asset_pipeline::load_dir(&out, None).unwrap();
        let channels: BTreeMap<String, u8> = assets
            .sounds
            .iter()
            .chain(&assets.music)
            .map(|s| (s.logical.clone(), s.channels))
            .collect();
        let want = [
            ("music/jingle", 2),
            ("music/mono", 1),
            ("music/ogg", 2),
            ("music/wav", 2),
            ("sounds/fx", 1),
            ("sounds/fx_ogg", 1),
        ];
        assert_eq!(
            channels,
            want.map(|(k, c)| (k.to_string(), c)).into(),
            "{platform:?}"
        );
        for s in &assets.music {
            assert_eq!(s.frames, FRAMES, "{}", s.logical);
            if s.logical == "music/ogg" {
                assert_eq!(SoundBlob::parse(&s.blob).unwrap().payload, ogg);
            }
        }
        // The effect whose source is a stereo Ogg plays its average.
        let fx = assets.sounds.iter().find(|s| s.logical == "sounds/fx_ogg");
        let got = fx.unwrap().samples().unwrap();
        let snr = audio::snr_db(&average(&stereo()), &got);
        assert!(snr > 15.0 && got.len() == FRAMES, "{snr:.1}");
    }
}

/// `mono = true` on a track bakes what a mono master bakes, byte for byte: the
/// size it had before ADR 0074. A WAV and an Ogg, on the PC and the Web.
#[test]
fn a_track_can_ask_for_mono() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("assets/shared");
    std::fs::create_dir_all(&shared).unwrap();
    // Halves are exact: the WAV of the average is the average of the WAV.
    let pairs: Vec<f32> = (0..FRAMES)
        .flat_map(|i| {
            let s = (i % 101) as f32 / 256.0;
            [s, s / 2.0 - 0.125]
        })
        .collect();
    write_wav(&shared.join("two.wav"), RATE, 2, &pairs).unwrap();
    let ogg = vorbis::encode_channels(&stereo(), 2, RATE, 4.0, 9).unwrap();
    std::fs::write(shared.join("two.ogg"), &ogg).unwrap();
    std::fs::write(
        dir.path().join("assets/manifest.toml"),
        "version = 1\n[music.kept]\nfile = \"two.wav\"\n\
         [music.wav]\nfile = \"two.wav\"\nmono = true\n\
         [music.said]\nfile = \"two.wav\"\nmono = false\n\
         [music.ogg]\nfile = \"two.ogg\"\nmono = true\n",
    )
    .unwrap();
    let master = decode_master(&shared.join("two.wav")).unwrap();
    for platform in [Platform::Pc, Platform::Web] {
        let out = dir.path().join(platform.key());
        bake_all(&dir.path().join("assets"), platform, &out).unwrap();
        let assets = trino_asset_pipeline::load_dir(&out, None).unwrap();
        let track = |name: &str| assets.music.iter().find(|s| s.logical == name).unwrap();
        assert_eq!(track("music/kept").channels, 2, "the default is stereo");
        let size = |name: &str| (track(name).channels, track(name).blob.len());
        assert_eq!(size("music/kept"), size("music/said"));
        let one = track("music/wav");
        assert_eq!(one.channels, 1);
        assert!(one.blob.len() < track("music/kept").blob.len());
        let old = settings(Codec::auto(platform), true);
        let average = Master::new(RATE, master.samples.clone());
        // The Ogg's serial number is the track's handle.
        let serial = MusicId::from_path("music/wav").0;
        let want = audio::encode(platform, &old, &average, serial).unwrap();
        assert!(Some(&one.blob) == want.blob.as_ref(), "{platform:?}");
        let got = track("music/ogg");
        assert_eq!((got.channels, got.frames), (1, FRAMES));
    }
}

/// `decode_master` reads a WAV's sides in their order.
#[test]
fn a_wavs_first_channel_is_the_left_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    write_wav(&path, RATE, 2, &[0.5, 0.0, 0.5, 0.0, 0.5, -0.25]).unwrap();
    let m = decode_master(Path::new(&path)).unwrap();
    let got = m.stereo.unwrap();
    assert!((got[0] - 0.5).abs() < 1e-3 && got[1] == 0.0 && (got[5] + 0.25).abs() < 1e-3);
    assert!((m.samples[2] - 0.125).abs() < 1e-3);
}

/// The reports count both channels: PCM16 size, bytes held in memory.
#[test]
fn sizes_and_memory_count_both_channels() {
    let two = Master::from_stereo(RATE, stereo());
    let one = Master::new(RATE, average(&stereo()));
    for stream in [false, true] {
        let s = settings(Codec::Pcm, stream);
        let a = audio::encode(Platform::Pc, &s, &two, 1).unwrap();
        let b = audio::encode(Platform::Pc, &s, &one, 1).unwrap();
        assert_eq!(a.pcm16_bytes(), 2 * b.pcm16_bytes());
        assert_eq!(a.bytes - 20, 2 * (b.bytes - 20));
        let (fa, fb) = (a.footprint(), b.footprint());
        if stream {
            assert!(fa.playing > fb.playing);
        } else {
            assert_eq!(fa.resident, 2 * fb.resident);
        }
    }
}
