//! Headless test mode (ADR 0050) end to end: castle64's committed PC
//! recording replayed under the N64 profile with no window, its picture and
//! its mix captured. Two runs give the same bytes (frames, GIF, WAV); the
//! audio follows the frames exactly (the A/V sync rule); a mid-run frame
//! matches its golden; a tampered recording is refused. GPU-gated like the
//! goldens (`TRINO_REQUIRE_GPU=1` turns a missing adapter into a failure);
//! `TRINO_BLESS=1` rewrites the golden.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{
    AssetSource, Headless, HeadlessConfig, HeadlessError, Recorder, audio_frames_after, frame_hash,
    rms,
};

const FIXTURE: &str = "assets/shared/replays/castle64_green.trec";
/// The fixture's frames and its last state hash (the `replay` gate's).
const FRAMES: u32 = 761;
const FINAL_HASH: u64 = 0x03b2_b02e_f43c_c1b3;
/// The golden frame (one PNG every [`EVERY`] steps: index 3).
const GOLDEN_FRAME: u64 = 300;
const EVERY: u64 = 100;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The engine's assets baked once for this test binary.
fn baked() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("headless-baked");
        trino_asset_pipeline::bake_all(
            &repo().join("assets"),
            trino_asset_pipeline::Platform::Pc,
            &out,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        out
    })
}

/// castle64 on the N64 profile, headless; `None` (skip) without a GPU.
fn castle64() -> Option<Headless<castle64::Castle64Game>> {
    let cfg = HeadlessConfig::new("castle64", SimProfile::N64)
        .assets(AssetSource::Baked(baked().to_path_buf()))
        .strict(true);
    match Headless::new(cfg, castle64::Castle64Game::new) {
        Ok(h) => Some(h),
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    trino_asset_pipeline::decode_png(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// One run of the fixture with every recorder output into `dir`.
struct Run {
    verdict: trino_runner_pc::headless::ReplayVerdict,
    audio: Vec<f32>,
    steps: u64,
    /// The PNGs' frame hashes, in order.
    frames: Vec<u64>,
    report: trino_runner_pc::headless::RecordReport,
}

fn run_fixture(dir: &Path) -> Option<Run> {
    let mut h = castle64()?;
    h.record(
        Recorder::new()
            .png_frames(dir.join("frames"), 0, EVERY)
            .gif(dir.join("run.gif"), 6)
            .wav(dir.join("run.wav")),
    )
    .unwrap();
    let bytes = std::fs::read(repo().join(FIXTURE)).unwrap();
    let verdict = h.run_replay(&bytes, None).unwrap_or_else(|e| panic!("{e}"));
    let report = h.stop_recording().unwrap();
    let frames = (0..report.png_frames)
        .map(|i| frame_hash(&read_png(&dir.join(format!("frames/frame_{i:06}.png"))).2))
        .collect();
    Some(Run {
        verdict,
        audio: h.audio().to_vec(),
        steps: h.steps(),
        frames,
        report,
    })
}

#[test]
fn castle64_replays_headless_with_its_picture_and_sound_twice_alike() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let Some(a) = run_fixture(a_dir.path()) else {
        return;
    };
    let b = run_fixture(b_dir.path()).expect("a GPU for the first run");

    // The recording plays to its end, hash for hash.
    assert_eq!(
        (a.verdict.frames, a.verdict.checked, a.verdict.hash),
        (FRAMES, FRAMES, FINAL_HASH),
        "{:?}",
        a.verdict
    );
    assert_eq!(a.verdict, b.verdict);
    assert_eq!(a.steps, FRAMES as u64);

    // The A/V sync rule: exactly floor(N·rate/fps) stereo frames.
    let want = audio_frames_after(FRAMES as u64, 48_000, 60);
    assert_eq!(want, 608_800);
    assert_eq!(a.audio.len() as u64, want * 2);
    assert_eq!(a.report.wav_frames, want);
    // The run is not silent: the hub's music and the coins' sounds.
    let level = rms(&a.audio);
    assert!(level > 0.02, "rms {level}");
    // The same samples, the same file, the same pictures.
    assert!(a.audio == b.audio, "the mix differs between two runs");
    let wav_a = std::fs::read(a_dir.path().join("run.wav")).unwrap();
    let wav_b = std::fs::read(b_dir.path().join("run.wav")).unwrap();
    assert_eq!(wav_a.len() as u64, 44 + want * 4);
    assert_eq!(&wav_a[..4], b"RIFF");
    assert_eq!(&wav_a[8..16], b"WAVEfmt ");
    assert!(wav_a == wav_b, "the WAVs differ");
    assert_eq!(a.frames, b.frames, "frame hashes differ between two runs");
    let gif_a = std::fs::read(a_dir.path().join("run.gif")).unwrap();
    assert!(gif_a == std::fs::read(b_dir.path().join("run.gif")).unwrap());

    // What the recorder wrote: a PNG every 100 steps, a GIF every 6.
    assert_eq!(a.report.png_frames, (FRAMES as u64).div_ceil(EVERY));
    assert_eq!(a.report.gif_frames, (FRAMES as u64).div_ceil(6));
    assert_eq!(&gif_a[..6], b"GIF89a");
    assert_eq!(
        u16::from_le_bytes([gif_a[6], gif_a[7]]),
        320,
        "the N64 picture's width"
    );
    let (w, h, _) = read_png(&a_dir.path().join("frames/frame_000000.png"));
    assert_eq!((w, h), (320, 240));
    // The picture moves: the first and the last frames differ.
    assert_ne!(a.frames.first(), a.frames.last());

    // One mid-run frame against its golden (drivers round the N64 look's
    // dither ties differently: the services goldens' tolerance).
    let name = format!("headless_castle64_{GOLDEN_FRAME}");
    let (w, h, rgba) = read_png(
        &a_dir
            .path()
            .join(format!("frames/frame_{:06}.png", GOLDEN_FRAME / EVERY)),
    );
    let golden = repo().join(format!("tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        trino_runner_pc::write_png(&golden, w, h, &rgba).unwrap();
        eprintln!("blessed golden: {}", golden.display());
        return;
    }
    assert!(
        golden.exists(),
        "golden missing at {} — run with TRINO_BLESS=1 once and commit it",
        golden.display()
    );
    let (gw, gh, want) = read_png(&golden);
    assert_eq!((gw, gh), (w, h), "{name}: size");
    let bad = rgba
        .iter()
        .zip(&want)
        .filter(|(x, y)| x.abs_diff(**y) > 9)
        .count();
    if bad > (w * h / 100) as usize {
        let actual = repo().join(format!("tests/golden/pc/actual/{name}.png"));
        trino_runner_pc::write_png(&actual, w, h, &rgba).unwrap();
        panic!(
            "{name}: {bad} channel values differ by more than 9 (actual at {})",
            actual.display()
        );
    }
}

/// The fixture with player 1's A flipped on frame 100 (the self-test's
/// mutation), its recorded hashes kept: the replay must refuse it.
fn tampered() -> Vec<u8> {
    use trino_core::replay::{HEADER_LEN, Reader, Recorder};
    let bytes = std::fs::read(repo().join(FIXTURE)).unwrap();
    let mut r = Reader::new(&bytes).unwrap();
    let header = *r.header();
    let mut out = Vec::new();
    let mut sink = |b: &[u8]| out.extend_from_slice(b);
    let mut rec = Recorder::begin(header, &mut sink);
    while let Some(f) = r.next_frame() {
        let mut f = f.unwrap();
        if f.index == 100 {
            let a = f.players.players[0].is_down(trino_core::Button::A);
            f.players.players[0].set(trino_core::Button::A, !a);
        }
        rec.frame(&mut sink, &f.players, f.dt, f.hash);
    }
    let head = rec.finish_header();
    out[..HEADER_LEN].copy_from_slice(&head);
    out
}

#[test]
fn a_tampered_recording_is_refused_where_it_diverges() {
    let Some(mut h) = castle64() else {
        return;
    };
    let e = h.run_replay(&tampered(), None).unwrap_err();
    assert!(e.contains("diverged at frame"), "{e}");
    // A recording of another game is refused before it starts.
    let Some(mut other) = castle64() else {
        return;
    };
    let mut bytes = std::fs::read(repo().join(FIXTURE)).unwrap();
    bytes[8] ^= 0xff;
    assert!(other.run_replay(&bytes, None).is_err());
}
