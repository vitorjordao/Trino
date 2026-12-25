//! Sounds decoded in parallel at a start (issue #225): every clip has the
//! samples, rate and length the serial path gave it, in the baked order,
//! and a damaged file still fails with its logical name.

#[path = "../../platform-pc/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};

use trino_asset_pipeline::{LoadedAssets, LoadedSound, Platform as Target};

use trino_core::{Audio, MusicId, SoundBlob, SoundId};
use trino_platform_pc::audio::{decode_blob, resample};
use trino_platform_pc::{PcAudio, PcPlatform, SimProfile};
use trino_runner_pc::{decode_sounds, upload_assets};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The sounds and tracks of the engine's own assets, baked for the PC.
fn engine_sounds(assets: &str) -> LoadedAssets {
    let baked = tempfile::tempdir().unwrap();
    trino_asset_pipeline::bake_all(&repo().join(assets), Target::Pc, baked.path())
        .unwrap_or_else(|e| panic!("{e}"));
    trino_asset_pipeline::load_dir(baked.path(), None).unwrap()
}

/// What a clip must hold, written out from its blob: decoded, cut to the
/// baked length, resampled to the device. `None`: it streams.
fn expected(sound: &LoadedSound, rate: u32) -> Option<Vec<f32>> {
    let b = SoundBlob::parse(&sound.blob).unwrap();
    if b.stream {
        return None;
    }
    let (from, mut samples) = decode_blob(b.codec, b.sample_rate, b.payload).unwrap();
    samples.truncate(b.frames as usize);
    Some(resample(&samples, from, rate))
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|s| s.to_bits()).collect()
}

#[test]
fn every_clip_is_the_serial_ones_on_any_thread_count() {
    let assets = engine_sounds("assets");
    for rate in [44_100, 48_000] {
        let audio = PcAudio::new_offline(rate);
        for list in [&assets.sounds, &assets.music] {
            assert!(!list.is_empty());
            for threads in [1, 3, 8] {
                let clips = decode_sounds(audio.decoder(), list, threads);
                assert_eq!(clips.len(), list.len());
                for (sound, clip) in list.iter().zip(clips) {
                    let clip = clip.unwrap();
                    // Kept in 16 bits (ADR 0077): half a step off at most,
                    // of a range stretched to the clip's peak.
                    let same = match (clip.samples(), expected(sound, rate)) {
                        (None, None) => true,
                        (Some(got), Some(want)) => {
                            let peak = want.iter().fold(1.0f32, |p, s| p.max(s.abs()));
                            let close =
                                |(a, b): (&f32, &f32)| (a - b).abs() <= peak * 0.51 / 32_767.0;
                            got.len() == want.len() && got.iter().zip(&want).all(close)
                        }
                        _ => false,
                    };
                    assert!(same, "{} at {rate} Hz on {threads} threads", sound.logical);
                }
            }
        }
    }
}

/// The start's own path: the same bytes held and the same mix as uploading
/// each blob in turn.
#[test]
fn a_start_loads_what_uploading_in_turn_loads() {
    let Some(mut r) = common::headless(SimProfile::Native) else {
        return;
    };
    r.set_precompile_threads(8);
    let baked = tempfile::tempdir().unwrap();
    trino_asset_pipeline::bake_all(&repo().join("assets"), Target::Pc, baked.path())
        .unwrap_or_else(|e| panic!("{e}"));
    let assets = trino_asset_pipeline::load_boot(baked.path(), None).unwrap();

    let mut platform = PcPlatform::new(&SimProfile::Native.caps());
    let mut start = PcAudio::new_offline(48_000);
    upload_assets(baked.path(), &mut r, &mut start, &mut platform, None).unwrap();
    let mut serial = PcAudio::new_offline(48_000);
    if let Some(mix) = &assets.mixer {
        trino_core::MixerConfig::parse(mix)
            .unwrap()
            .apply(&mut serial);
    }
    for s in &assets.sounds {
        serial.upload_sound_blob(SoundId(s.id), &s.blob).unwrap();
    }
    for m in &assets.music {
        serial.upload_music_blob(MusicId(m.id), &m.blob).unwrap();
    }

    let mut total = 0;
    for (list, music) in [(&assets.sounds, false), (&assets.music, true)] {
        for s in list {
            let bytes = start.clip_bytes(s.id, music);
            assert_eq!(bytes, serial.clip_bytes(s.id, music), "{}", s.logical);
            total += bytes;
        }
    }
    assert_eq!(
        trino_core::Platform::memory(&platform).audio as usize,
        total
    );
    for s in &assets.sounds {
        let (mut a, mut b) = (vec![0.0; 9600], vec![0.0; 9600]);
        start.play_sound(SoundId(s.id));
        serial.play_sound(SoundId(s.id));
        start.render(&mut a);
        serial.render(&mut b);
        assert!(bits(&a) == bits(&b), "{}", s.logical);
    }
}

/// Two damaged files: the first in the baked order is the one reported, by
/// its logical name, whatever thread met which first.
#[test]
fn a_damaged_sound_fails_with_its_logical_name() {
    let mut sounds = engine_sounds("assets").sounds;
    let (first, last) = (1, sounds.len() - 1);
    assert!(first < last);
    for i in [first, last] {
        let keep = sounds[i].blob.len() - SoundBlob::parse(&sounds[i].blob).unwrap().payload.len();
        sounds[i].blob[keep..].fill(0x5a);
    }
    for threads in [1, 8] {
        let clips = decode_sounds(PcAudio::new_offline(48_000).decoder(), &sounds, threads);
        for (i, clip) in clips.iter().enumerate() {
            assert_eq!(
                clip.is_err(),
                i == first || i == last,
                "{}",
                sounds[i].logical
            );
        }
        let err = clips.into_iter().find_map(Result::err).unwrap();
        assert!(
            err.starts_with(&format!("`{}`: ", sounds[first].logical)),
            "{err}"
        );
    }
}

/// `cargo test --release -p trino-runner-pc --test sounds -- --ignored
/// --nocapture`: a start's sounds, uploaded in turn (the path before issue
/// #225) against decoded on workers, in five alternated pairs. The engine's
/// games are small (13 and 10 clips), so each is also measured as a game
/// with ten times its sounds. No run can beat its longest clip: `at most`
/// is the total over that clip.
#[test]
#[ignore = "a measurement"]
fn bench_decoding_a_games_sounds() {
    let ms = |f: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        f();
        t.elapsed().as_secs_f64() * 1e3
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let load = || std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("{cpus} CPUs, load {}", load().trim());
    for project in ["assets", "examples/solid-eleven/assets"] {
        let baked = tempfile::tempdir().unwrap();
        trino_asset_pipeline::bake_all(&repo().join(project), Target::Pc, baked.path())
            .unwrap_or_else(|e| panic!("{e}"));
        for copies in [1, 10] {
            let mut list = Vec::new();
            for _ in 0..copies {
                let a = trino_asset_pipeline::load_dir(baked.path(), None).unwrap();
                list.extend(a.sounds);
                list.extend(a.music);
            }
            let decoder = PcAudio::new_offline(48_000).decoder();
            let clips: Vec<f64> = list
                .iter()
                .map(|s| {
                    let one = || {
                        ms(&mut || {
                            std::hint::black_box(decoder.decode(&s.blob).unwrap());
                        })
                    };
                    median((0..5).map(|_| one()).collect())
                })
                .collect();
            let (total, longest) = (
                clips.iter().sum::<f64>(),
                clips.iter().copied().fold(0.0, f64::max),
            );
            println!(
                "{project}: {} clips, {total:.2} ms in all, the longest {longest:.2} ms, at most {:.2}x",
                list.len(),
                total / longest
            );
            for threads in [4, 8] {
                let (mut before, mut after) = (Vec::new(), Vec::new());
                for _ in 0..5 {
                    let mut audio = PcAudio::new_offline(48_000);
                    before.push(ms(&mut || {
                        for s in &list {
                            audio.upload_sound_blob(SoundId(s.id), &s.blob).unwrap();
                        }
                    }));
                    let mut audio = PcAudio::new_offline(48_000);
                    after.push(ms(&mut || {
                        let clips = decode_sounds(audio.decoder(), &list, threads);
                        for (s, clip) in list.iter().zip(clips) {
                            audio.insert_sound(SoundId(s.id), clip.unwrap());
                        }
                    }));
                }
                println!("  before {before:.2?}\n  after  {after:.2?}");
                let (b, a) = (median(before), median(after));
                println!(
                    "  {threads} threads: median {b:.2} -> {a:.2} ms ({:.2}x), load {}",
                    b / a,
                    load().trim()
                );
            }
        }
    }
}

/// `cargo test --release -p trino-runner-pc --test sounds two_hundred --
/// --ignored --nocapture`: issue #225's case, a game with a couple hundred
/// Ogg Vorbis files (generated here: 0.2 to 6 s, mono, 22 to 48 kHz), loaded
/// in turn against on 8 workers. Each load is a process of its own, as a
/// game's start is, so one's memory doesn't hide in what another freed: its
/// wall time and, on Linux, the peak it added. The time the clips take on
/// their own says what a machine with nothing else to do could reach.
#[test]
#[ignore = "a measurement"]
fn bench_two_hundred_ogg_clips() {
    const CLIPS: usize = 200;
    const THREADS: u32 = 8;
    const LOAD: &str = "TRINO_BENCH_SOUND_LOAD";
    const DIR: &str = "TRINO_BENCH_SOUND_DIR";
    if let (Ok(threads), Some(dir)) = (std::env::var(LOAD), std::env::var_os(DIR)) {
        let list: Vec<LoadedSound> = (0..CLIPS)
            .map(|i| {
                loaded(
                    i,
                    std::fs::read(Path::new(&dir).join(i.to_string())).unwrap(),
                )
            })
            .collect();
        return one_load(&list, threads.parse().unwrap());
    }
    let dir = tempfile::tempdir().unwrap();
    let list: Vec<LoadedSound> = generated_oggs(CLIPS)
        .into_iter()
        .enumerate()
        .map(|(i, blob)| {
            std::fs::write(dir.path().join(i.to_string()), &blob).unwrap();
            loaded(i, blob)
        })
        .collect();
    let load = || std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    println!(
        "{CLIPS} Ogg clips, {:.0} s of sound, {} KB; {} CPUs, load {}",
        list.iter()
            .map(|s| s.frames as f64 / s.sample_rate as f64)
            .sum::<f64>(),
        list.iter().map(|s| s.blob.len()).sum::<usize>() / 1024,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        load().trim()
    );
    let decoder = PcAudio::new_offline(48_000).decoder();
    // The least of five runs: what each clip takes when nothing interrupts.
    let own: Vec<f64> = list
        .iter()
        .map(|s| {
            let one = || {
                let t = std::time::Instant::now();
                std::hint::black_box(decoder.decode(&s.blob).unwrap());
                t.elapsed().as_secs_f64() * 1e3
            };
            (0..5).map(|_| one()).fold(f64::INFINITY, f64::min)
        })
        .collect();
    println!(
        "{:.0} ms of decoding, the longest clip {:.1} ms",
        own.iter().sum::<f64>(),
        own.iter().copied().fold(0.0, f64::max)
    );
    let run = |threads: u32| {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["bench_two_hundred_ogg_clips", "--exact", "--ignored"])
            .arg("--nocapture")
            .env(LOAD, threads.to_string())
            .env(DIR, dir.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "{text}");
        let at = text.find("load of").unwrap_or_else(|| panic!("{text}"));
        text[at..].lines().next().unwrap().to_string()
    };
    for pair in 0..7 {
        // Each side goes first as often as the other; 0 = uploaded in turn.
        let sides = if pair % 2 == 0 {
            [0, THREADS]
        } else {
            [THREADS, 0]
        };
        for threads in sides {
            println!("{}; machine load {}", run(threads), load().trim());
        }
    }
}

/// Load `sounds` as a start does and print what it took; `threads` 0 =
/// uploaded in turn, the path before issue #225.
fn one_load(sounds: &[LoadedSound], threads: u32) {
    let mut audio = PcAudio::new_offline(48_000);
    let before = peak_reset();
    let t = std::time::Instant::now();
    if threads == 0 {
        for s in sounds {
            audio.upload_sound_blob(SoundId(s.id), &s.blob).unwrap();
        }
    } else {
        let clips = decode_sounds(audio.decoder(), sounds, threads);
        for (s, clip) in sounds.iter().zip(clips) {
            audio.insert_sound(SoundId(s.id), clip.unwrap());
        }
    }
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let peak = status_kb("VmHWM:").zip(before).map(|(p, b)| p - b);
    let held: usize = sounds.iter().map(|s| audio.clip_bytes(s.id, false)).sum();
    println!(
        "\nload of {} clips on {threads} workers: {ms:.0} ms, peak {peak:?} KB, clips {} KB",
        sounds.len(),
        held / 1024
    );
}

/// `n` clips encoded as the PC bake encodes a WAV: a few partials under a
/// decay with some noise, of many lengths and rates.
fn generated_oggs(n: usize) -> Vec<Vec<u8>> {
    use trino_asset_pipeline::audio::{AudioSettings, Codec, Master, encode};
    let mut rng = trino_core::Rng::new(225);
    (0..n)
        .map(|i| {
            let rate = [22_050, 44_100, 48_000][i % 3];
            let frames = (rate as f32 * rng.range_f32(0.2, 6.0)) as usize;
            let hz = rng.range_f32(80.0, 1200.0);
            let samples = (0..frames)
                .map(|f| {
                    let t = f as f32 / rate as f32;
                    let tone = [1.0f32, 2.0, 3.5]
                        .iter()
                        .map(|k| (t * hz * k * std::f32::consts::TAU).sin() / (k * 3.0))
                        .sum::<f32>();
                    tone * (-t).exp() + rng.range_f32(-0.04, 0.04)
                })
                .collect();
            let settings = AudioSettings {
                codec: Codec::Vorbis,
                auto: false,
                quality: 6.0,
                stereo: false,
                sample_rate: None,
                stream: false,
                looped: false,
                bus: trino_core::Bus::Sfx,
            };
            let master = Master::new(rate, samples);
            let out = encode(Target::Pc, &settings, &master, i as u32).unwrap();
            out.blob.unwrap()
        })
        .collect()
}

fn loaded(i: usize, blob: Vec<u8>) -> LoadedSound {
    let b = SoundBlob::parse(&blob).unwrap();
    assert!(b.codec == trino_core::SoundCodec::Vorbis && !b.stream);
    LoadedSound {
        logical: format!("sounds/generated-{i}"),
        id: i as u32 + 1,
        sample_rate: b.sample_rate,
        channels: b.channels,
        frames: b.frames as usize,
        codec: b.codec,
        bus: b.bus,
        looped: b.looped,
        stream: b.stream,
        blob,
    }
}

/// A `/proc/self/status` field in KB (Linux).
fn status_kb(field: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|l| l.starts_with(field))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Start the process's peak memory again from what it holds now, returned.
fn peak_reset() -> Option<u64> {
    std::fs::write("/proc/self/clear_refs", "5").ok()?;
    status_kb("VmRSS:")
}
