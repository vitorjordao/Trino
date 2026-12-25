//! What a stereo track costs beside its mono average (issue #197, ADR 0074):
//! bytes in the package, bytes resident, and the heap while it plays, read by
//! a counting allocator. Alone in its binary so no other test's allocations
//! reach the counter.
//!
//! The two-minute figures the ADR quotes:
//! `cargo test --release -p trino-platform-pc --test audio_stereo_memory -- --ignored --nocapture`

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::audio::{self, AudioSettings, Codec, Encoded, Master};
use trino_core::{Audio, Bus, MusicId};
use trino_platform_pc::PcAudio;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// One measurement at a time.
static ONE: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const RATE: u32 = 44_100;

/// A melody with a bass in the middle and a lead that moves across, over a
/// little noise: sides that share some of their sound, like a mixed track.
fn mix(seconds: usize) -> Vec<f32> {
    let mut noise = 0x2545_f491u32;
    let tau = std::f32::consts::TAU;
    (0..RATE as usize * seconds)
        .flat_map(|i| {
            let t = i as f32 / RATE as f32;
            let note = [220.0, 262.0, 330.0, 392.0, 440.0][(t * 4.0) as usize % 5];
            let phase = |hz: f32| ((t as f64 * hz as f64).fract() as f32 * tau).sin();
            let place = 0.5 + 0.5 * phase(0.2);
            let (bass, lead) = (0.25 * phase(note / 4.0), 0.25 * phase(note * 2.0));
            let mut hiss = || {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                (noise as f32 / u32::MAX as f32 - 0.5) * 0.04
            };
            [
                bass + lead * (1.0 - place) + hiss(),
                bass + lead * place + hiss(),
            ]
        })
        .collect()
}

struct Cost {
    enc: Encoded,
    resident: usize,
    /// Heap above the resident track while it played (streams).
    playing: usize,
}

fn cost(master: &Master, stream: bool, seconds: usize) -> Cost {
    let settings = AudioSettings {
        codec: Codec::Vorbis,
        auto: true,
        quality: 6.0,
        stereo: true,
        sample_rate: None,
        stream,
        looped: true,
        bus: Bus::Music,
    };
    let enc = audio::encode(Platform::Pc, &settings, master, 1).unwrap();
    let mut a = PcAudio::new_offline(audio::OUTPUT_RATE);
    a.upload_music_blob(MusicId(1), enc.blob.as_ref().unwrap())
        .unwrap();
    let resident = a.audio_stats().resident_bytes as usize;
    let mut out = vec![0.0f32; 1024 * 2];
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    a.play_music(MusicId(1), true);
    for _ in 0..audio::OUTPUT_RATE as usize * seconds / 1024 {
        a.render(&mut out);
    }
    assert_eq!(a.audio_stats().underruns, 0);
    Cost {
        playing: PEAK.load(Ordering::Relaxed) - base,
        resident,
        enc,
    }
}

/// The footprint the tools and the memory plans report holds the heap a
/// stream really takes, mono and stereo, and a loaded track's exact size.
#[test]
fn the_reported_footprint_holds_what_a_stereo_track_takes() {
    let _one = ONE.lock().unwrap();
    let two = Master::from_stereo(RATE, mix(3));
    let one = Master::new(RATE, two.samples.clone());
    for master in [&one, &two] {
        let channels = if master.stereo.is_some() { 2 } else { 1 };
        let c = cost(master, true, 4);
        let f = c.enc.footprint();
        assert_eq!(c.enc.channels, channels);
        assert!(c.resident <= f.resident, "{} {}", c.resident, f.resident);
        assert!(
            c.playing <= f.playing && c.playing * 2 > f.playing,
            "{channels} channels: {} B playing, {} reported",
            c.playing,
            f.playing
        );
        let c = cost(master, false, 1);
        let f = c.enc.footprint();
        assert!(
            c.resident.abs_diff(f.resident) <= 16,
            "{channels} channels loaded: {} B, {} reported",
            c.resident,
            f.resident
        );
    }
}

#[test]
#[ignore = "prints the two-minute figures of ADR 0074"]
fn a_two_minute_track() {
    let _one = ONE.lock().unwrap();
    let two = Master::from_stereo(RATE, mix(120));
    let one = Master::new(RATE, two.samples.clone());
    for (name, master) in [("mono", &one), ("stereo", &two)] {
        for stream in [true, false] {
            let c = cost(master, stream, 5);
            println!(
                "TRINO_STEREO_COST: {name} stream={stream} package={} pcm16={} resident={} \
                 playing={}",
                c.enc.bytes,
                c.enc.pcm16_bytes(),
                c.resident,
                c.playing
            );
        }
    }
}
