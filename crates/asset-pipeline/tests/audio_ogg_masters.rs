//! Ogg Vorbis masters shipped as they are on the PC and the Web (#198): a
//! project whose sources are already lossy isn't encoded a second time, and
//! every other platform and setting still bakes from the decoded samples.

mod common;

use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Master, vorbis};
use trino_asset_pipeline::{Platform, bake_all, decode_master};
use trino_core::{Bus, SoundBlob, SoundCodec};

const RATE: u32 = 22_050;

fn tone(seconds: f32) -> Vec<f32> {
    (0..(RATE as f32 * seconds) as usize)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            0.4 * (t * 440.0 * std::f32::consts::TAU).sin()
                + 0.2 * (t * 1320.0 * std::f32::consts::TAU).sin()
        })
        .collect()
}

/// An Ogg Vorbis file as a game's lossy source would be: not what the
/// bake's own encoder would make again.
fn source_ogg() -> Vec<u8> {
    vorbis::encode(&tone(1.2), RATE, 3.0, 99).unwrap()
}

fn settings(codec: Codec, auto: bool) -> AudioSettings {
    AudioSettings {
        codec,
        auto,
        quality: 6.0,
        stereo: false,
        sample_rate: None,
        stream: false,
        looped: false,
        bus: Bus::Sfx,
    }
}

fn payload_of(enc: &audio::Encoded) -> Vec<u8> {
    let blob = enc.blob.as_ref().unwrap();
    SoundBlob::parse(blob).unwrap().payload.to_vec()
}

/// The issue's acceptance: an Ogg master's baked bytes equal the source.
#[test]
fn an_ogg_masters_baked_bytes_equal_the_source() {
    let ogg = source_ogg();
    let master = Master::from_ogg(ogg.clone()).unwrap();
    assert_eq!(master.rate, RATE);
    assert_eq!(master.samples.len(), tone(1.2).len(), "cut at the granule");
    for platform in [Platform::Pc, Platform::Web] {
        let enc = audio::encode(platform, &settings(Codec::Vorbis, true), &master, 7).unwrap();
        assert!(enc.source_ogg, "{platform:?}");
        let blob = SoundBlob::parse(enc.blob.as_ref().unwrap()).unwrap();
        assert_eq!(blob.codec, SoundCodec::Vorbis);
        assert_eq!(
            blob.payload,
            ogg.as_slice(),
            "{platform:?}: the file as it is"
        );
        assert_eq!(
            (blob.sample_rate, blob.frames as usize),
            (RATE, master.samples.len())
        );
        assert_eq!(enc.bytes, enc.blob.as_ref().unwrap().len());
        // What plays is what the master decodes to: no second loss.
        assert_eq!(enc.snr_db(&master), Some(f64::INFINITY));
        assert_eq!(enc.decoded.as_ref().unwrap(), &master.samples);
    }
}

/// Only `auto`, only at the master's rate: an author who names a codec or a
/// rate gets what was asked, and the consoles bake from the decoded samples.
#[test]
fn only_auto_at_the_masters_rate_ships_the_file() {
    let ogg = source_ogg();
    let master = Master::from_ogg(ogg.clone()).unwrap();
    // Asked for Vorbis by name (a quality to hit): encoded again.
    let again = audio::encode(Platform::Pc, &settings(Codec::Vorbis, false), &master, 7).unwrap();
    assert!(!again.source_ogg);
    assert_ne!(payload_of(&again), ogg);
    // PCM: the decoded samples.
    let pcm = audio::encode(Platform::Pc, &settings(Codec::Pcm, false), &master, 7).unwrap();
    assert!(!pcm.source_ogg);
    assert_eq!(
        SoundBlob::parse(pcm.blob.as_ref().unwrap()).unwrap().codec,
        SoundCodec::Pcm16
    );
    // Another rate: resampled, so no longer the file.
    let mut lower = settings(Codec::Vorbis, true);
    lower.sample_rate = Some(11_025);
    let low = audio::encode(Platform::Web, &lower, &master, 7).unwrap();
    assert!(!low.source_ogg && low.rate == 11_025);
    // The same rate asked for explicitly keeps the file.
    let mut same = settings(Codec::Vorbis, true);
    same.sample_rate = Some(RATE);
    assert!(
        audio::encode(Platform::Pc, &same, &master, 7)
            .unwrap()
            .source_ogg
    );
    // A WAV master never has a file to ship.
    let wav = Master::new(RATE, tone(0.5));
    let enc = audio::encode(Platform::Pc, &settings(Codec::Vorbis, true), &wav, 7).unwrap();
    assert!(!enc.source_ogg && enc.snr_db(&wav).unwrap().is_finite());
    // The consoles decode it and bake their own codecs.
    for (platform, codec) in [
        (Platform::N64, Codec::Vadpcm),
        (Platform::N3ds, Codec::DspAdpcm),
    ] {
        let enc = audio::encode(platform, &settings(codec, true), &master, 7).unwrap();
        assert!(!enc.source_ogg, "{platform:?}");
        assert!(enc.snr_db(&master).unwrap() > 20.0, "{platform:?}");
    }
}

#[test]
fn a_stereo_or_damaged_ogg_is_decoded_or_refused() {
    // Stereo averages to mono in the samples; the file still ships whole.
    let src = tone(0.4);
    let mut other = src.clone();
    other.iter_mut().for_each(|s| *s *= -0.5);
    let mut out = Vec::new();
    {
        use std::num::{NonZeroU8, NonZeroU32};
        let mut enc = vorbis_rs::VorbisEncoderBuilder::new_with_serial(
            NonZeroU32::new(RATE).unwrap(),
            NonZeroU8::new(2).unwrap(),
            &mut out,
            5,
        )
        .build()
        .unwrap();
        enc.encode_audio_block([src.as_slice(), other.as_slice()])
            .unwrap();
        enc.finish().unwrap();
    }
    let master = Master::from_ogg(out.clone()).unwrap();
    assert_eq!(master.samples.len(), src.len());
    let enc = audio::encode(Platform::Pc, &settings(Codec::Vorbis, true), &master, 7).unwrap();
    assert_eq!(payload_of(&enc), out);
    // Not an Ogg Vorbis file at all.
    assert!(Master::from_ogg(b"RIFF....WAVE".to_vec()).is_err());
    assert!(Master::from_ogg(Vec::new()).is_err());
}

/// Through the manifest: `.ogg` sources bake into the PC's and the Web's
/// `.sound` files with the file inside, music and sounds alike.
#[test]
fn the_bake_ships_ogg_sources_as_they_are() {
    let ogg = source_ogg();
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let shared = assets.join("shared");
    std::fs::create_dir_all(shared.join("sounds")).unwrap();
    std::fs::create_dir_all(shared.join("music")).unwrap();
    std::fs::write(shared.join("sounds/radio.ogg"), &ogg).unwrap();
    std::fs::write(shared.join("music/theme.ogg"), &ogg).unwrap();
    common::write_wav_i16(&shared.join("sounds/beep.wav"), 22_050, 1, &[16_384; 64]);
    std::fs::write(
        assets.join("manifest.toml"),
        r#"
version = 1

[sounds.radio]
file = "sounds/radio.ogg"

[sounds.beep]
file = "sounds/beep.wav"

[music.theme]
file = "music/theme.ogg"
"#,
    )
    .unwrap();
    for platform in [Platform::Pc, Platform::Web] {
        let out = dir.path().join(format!("out-{}", platform.key()));
        let report = bake_all(&assets, platform, &out).unwrap();
        for logical in ["sounds/radio", "music/theme"] {
            let id = trino_core::asset_id(logical);
            let entry = report.entries.iter().find(|e| e.id == id).unwrap();
            let bytes = std::fs::read(out.join(&entry.file)).unwrap();
            let blob = SoundBlob::parse(&bytes).unwrap();
            assert_eq!(
                blob.payload,
                ogg.as_slice(),
                "{logical} on {}",
                platform.key()
            );
            assert_eq!(blob.stream, logical.starts_with("music/"));
        }
        // A WAV next to them still encodes (not the file).
        let beep = report
            .entries
            .iter()
            .find(|e| e.id == trino_core::asset_id("sounds/beep"))
            .unwrap();
        let bytes = std::fs::read(out.join(&beep.file)).unwrap();
        assert_ne!(SoundBlob::parse(&bytes).unwrap().payload, ogg.as_slice());
    }
    // A console bake of the same project still works from the decoded samples.
    for platform in [Platform::N64, Platform::N3ds] {
        bake_all(
            &assets,
            platform,
            &dir.path().join(format!("out-{}", platform.key())),
        )
        .unwrap();
    }
    // And `decode_master` hands back the file.
    let m = decode_master(&shared.join("sounds/radio.ogg")).unwrap();
    assert_eq!(m.ogg.as_deref(), Some(&ogg));
}
