//! `trino_runner_pc::headless` without a real game (ADR 0050): a tiny game
//! over the PC backend's fixture project that draws the platform's clock as
//! a color and plays a beep on a known frame. The clock is the run's own
//! (exactly one step of `1 / fps` per step, the wall clock pinned), the
//! beep starts at the sample the A/V sync rule puts it at, and two runs
//! draw the same pixels. GPU-gated (`TRINO_REQUIRE_GPU=1` fails instead of
//! skipping).

#[path = "../../platform-pc/tests/common/mod.rs"]
mod common;

use trino_core::{Audio, Color, Game, InputState, Platform, PlayersInput, Rect, Renderer};
use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{
    AssetSource, Headless, HeadlessConfig, HeadlessError, audio_frames_after, frame_hash,
    micros_after,
};

/// The step the beep plays on.
const BEEP_AT: u64 = 7;

/// Draws `now_micros` as the clear color and remembers what the platform
/// said.
#[derive(Default)]
struct ClockGame {
    steps: u64,
    clock: Vec<u64>,
    unix: Vec<Option<u64>>,
}

impl Game for ClockGame {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        _: &InputState,
        audio: &mut dyn Audio,
        _: f32,
    ) {
        self.clock.push(platform.now_micros());
        self.unix.push(platform.unix_seconds());
        if self.steps == BEEP_AT {
            audio.play_sound(trino_core::SoundId::from_path(common::BEEP));
        }
        self.steps += 1;
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        let t = self.clock.last().copied().unwrap_or(0);
        r.begin_frame(Color::rgb((t / 1000) as u8, (t / 7) as u8, 40));
        r.fill_rect(
            Rect::new((self.steps % 200) as f32, 10.0, 20.0, 20.0),
            Color::rgb(255, 255, 255),
        );
        r.end_frame();
    }
}

fn run(
    assets: &std::path::Path,
    out: &std::path::Path,
    steps: u64,
) -> Option<(Headless<ClockGame>, Vec<u64>)> {
    let cfg = HeadlessConfig::new("clock", SimProfile::N64)
        .assets(AssetSource::bake(assets, out))
        .fps(60)
        .audio_rate(22_050)
        .unix_time(1_000_000);
    let mut h = match Headless::new(cfg, |_| ClockGame::default()) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let mut hashes = Vec::new();
    for i in 0..steps {
        let s = h.step(&PlayersInput::NONE);
        assert_eq!(s.frame, i);
        hashes.push(h.frame().hash());
    }
    Some((h, hashes))
}

#[test]
fn the_clock_and_the_audio_are_the_runs_own() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    common::write_project(&root);
    let Some((h, hashes)) = run(&root, &dir.path().join("baked"), 30) else {
        return;
    };
    let g = h.game();
    // Step i's update sees floor(i·10⁶/60) µs, whatever the machine did.
    let want: Vec<u64> = (0..30).map(|i| micros_after(i, 60)).collect();
    assert_eq!(g.clock, want);
    assert_eq!(g.unix[0], Some(1_000_000));
    assert_eq!(g.unix[29], Some(1_000_000), "0.48 s later");
    // floor(30·22050/60) frames of stereo; 367 or 368 per step.
    assert_eq!(h.audio_frames(), audio_frames_after(30, 22_050, 60));
    assert_eq!(h.audio().len(), 2 * 11_025);
    // Silence until the beep's step, sound from its first sample.
    let at = audio_frames_after(BEEP_AT, 22_050, 60) as usize;
    let a = h.audio();
    assert!(
        a[..at * 2].iter().all(|s| *s == 0.0),
        "sound before the beep"
    );
    let first = a.iter().position(|s| *s != 0.0).expect("the beep plays");
    assert!(
        (first / 2).abs_diff(at) <= 2,
        "the beep starts at stereo frame {}, its step's first is {at}",
        first / 2
    );
    // The picture follows the clock: every frame differs from the last.
    assert!(hashes.windows(2).all(|w| w[0] != w[1]));
    // A second run draws the same frames.
    let dir2 = tempfile::tempdir().unwrap();
    let root2 = dir2.path().join("assets");
    common::write_project(&root2);
    let (h2, hashes2) = run(&root2, &dir2.path().join("baked"), 30).unwrap();
    assert_eq!(hashes, hashes2);
    assert!(h.audio() == h2.audio());
    assert_eq!(frame_hash(&h.frame().rgba), *hashes.last().unwrap());
}

/// Remembers the players, devices, setup and rumble support each update
/// sees, and asks for two players on its first step.
#[derive(Default)]
struct SeatGame {
    seen: Vec<(
        u8,
        usize,
        Option<trino_core::DeviceKind>,
        u8,
        trino_core::RumbleSupport,
    )>,
}

impl Game for SeatGame {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(&mut self, p: &mut dyn Platform, _: &InputState, _: &mut dyn Audio, _: f32) {
        let devices = p.input_devices();
        self.seen.push((
            p.players().connected,
            devices.len(),
            devices.first().map(|d| d.kind),
            p.player_setup().max,
            p.rumble_support(0),
        ));
        if self.seen.len() == 1 {
            p.set_player_setup(trino_core::PlayerSetup::up_to(2));
        }
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

/// What a windowed smoke run's game sees, headless: player 1 on a seated
/// keyboard, its seat requests applied, and no pad that could rumble (in
/// every build, `gamepad` feature or not). Players the keyboard can't give
/// (a recording's second seat) are published as given.
#[test]
fn the_game_sees_a_keyboard_on_seat_zero_and_no_rumble() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    common::write_project(&root);
    let cfg = HeadlessConfig::new("seats", SimProfile::N64)
        .assets(AssetSource::bake(&root, dir.path().join("baked")));
    let mut h = match Headless::new(cfg, |_| SeatGame::default()) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let one = PlayersInput::single(InputState::IDLE);
    h.step(&one);
    h.step(&one);
    let two = PlayersInput {
        connected: 0b11,
        ..PlayersInput::NONE
    };
    h.step(&two);
    let kb = Some(trino_core::DeviceKind::Keyboard);
    let none = trino_core::RumbleSupport::Unsupported;
    let seen = &h.game().seen;
    assert_eq!(seen[0], (1, 1, kb, 1, none));
    assert_eq!(seen[1], (1, 1, kb, 2, none), "the setup request applied");
    assert_eq!(seen[2].0, 0b11, "a second seat is published as given");
    assert_eq!(seen[2].4, none);
}

/// Opens an address on its second update and quits on its fourth, as a
/// "Feedback" and a "Quit" menu entry would, and remembers what it was told.
#[derive(Default)]
struct HostGame {
    steps: u64,
    answers: Vec<Result<(), trino_core::OpenUrlError>>,
    can: (bool, bool),
}

impl Game for HostGame {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        _: &InputState,
        _: &mut dyn Audio,
        _: f32,
    ) {
        self.can = (platform.can_quit(), platform.can_open_url());
        match self.steps {
            1 => {
                self.answers
                    .push(platform.open_url("https://example.com/feedback"));
                self.answers.push(platform.open_url("not an address"));
            }
            3 => platform.request_quit(),
            _ => {}
        }
        self.steps += 1;
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

/// Issue #200 in a headless run: an address is accepted and logged but opens
/// nothing (no browser starts in a test), and `request_quit` is seen by the
/// host after the frame that asked.
#[test]
fn a_quit_request_ends_the_run_and_an_address_is_only_logged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    common::write_project(&root);
    let cfg = HeadlessConfig::new("host", SimProfile::N64)
        .assets(AssetSource::bake(&root, dir.path().join("baked")));
    let mut h = match Headless::new(cfg, |_| HostGame::default()) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let one = PlayersInput::single(InputState::IDLE);
    for _ in 0..3 {
        h.step(&one);
        assert!(!h.quit_requested(), "nobody asked yet");
    }
    h.step(&one);
    assert!(h.quit_requested(), "asked on the fourth update");
    let g = h.game();
    assert_eq!(g.can, (true, true), "a window host quits and opens");
    assert_eq!(
        g.answers,
        [Ok(()), Err(trino_core::OpenUrlError::Invalid)],
        "a good address is accepted, a bad one refused"
    );
    assert_eq!(h.opened_urls(), ["https://example.com/feedback"]);
}

/// Adds up the time it was given, and what it was told the frames took.
#[derive(Default)]
struct Timed {
    given: Vec<f32>,
    told: Vec<f32>,
}

impl Game for Timed {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        _: &InputState,
        _: &mut dyn Audio,
        dt: f32,
    ) {
        self.given.push(dt);
        self.told.push(platform.frame_seconds(dt));
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

/// A recording made under a longer limit (`RunConfig::max_dt`, issue #245)
/// plays back what the game got, though this host's own limit is shorter;
/// nothing else of the clock comes back.
#[test]
fn a_replay_keeps_the_frame_time_it_recorded_past_the_default_limit() {
    use trino_core::replay::{HEADER_LEN, Header, Session};
    let dts = [1.0 / 60.0, 0.2, 1.0 / 3.0, 0.1];
    let mut bytes = Vec::new();
    let mut s = Session::record(Header::new("timed", (320, 240), 1, 2), &mut |b: &[u8]| {
        bytes.extend_from_slice(b)
    });
    let mut game = Timed::default();
    if let Some(h) = s.start(&game) {
        bytes[..HEADER_LEN].copy_from_slice(&h);
    }
    for dt in dts {
        let (p, dt) = s.input(&PlayersInput::NONE, dt).unwrap();
        game.given.push(dt);
        s.after(&game, &p, dt, &mut |b: &[u8]| bytes.extend_from_slice(b));
    }
    bytes[..HEADER_LEN].copy_from_slice(&s.finish_header().unwrap());

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    common::write_project(&root);
    let cfg = HeadlessConfig::new("timed", SimProfile::N64)
        .assets(AssetSource::bake(&root, dir.path().join("baked")));
    let mut h = match Headless::new(cfg, |_| Timed::default()) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    h.run_replay(&bytes, None).unwrap();
    assert_eq!(h.game().given, dts);
    assert_eq!(h.game().told, dts);
}
