//! The game's last call before the process ends (`Game::closing`, issue
//! #221): the save written in it is there at the next start, and a game that
//! hangs in it doesn't keep the process.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use trino_core::{Audio, Color, Game, InputState, Platform, PlayersInput, Renderer};
use trino_platform_pc::{PcPlatform, SimProfile};
use trino_runner_pc::closing::{EXIT_CODE, last_call, within};
use trino_runner_pc::headless::{DynGame, Headless, HeadlessConfig, HeadlessError};

/// Counts its updates; saves the count only when told it is ending.
#[derive(Default)]
struct Counter {
    updates: u8,
}

impl Game for Counter {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {
        self.updates += 1;
    }
    fn closing(&mut self, platform: &mut dyn Platform) {
        platform.save_write(&[self.updates]).unwrap();
    }
    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

#[test]
fn a_game_writes_its_save_in_the_last_call() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HeadlessConfig::new("counter", SimProfile::Native).save_dir(dir.path());
    // Behind a box, as the runner holds it.
    let mut h = match Headless::new(cfg, |_| DynGame(Box::new(Counter::default()))) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let saved = || {
        let mut p =
            PcPlatform::new(&trino_core::Caps::PC).with_save_file(dir.path().join("counter.sav"));
        let mut buf = [0u8; 8];
        let n = p.save_read(&mut buf).unwrap();
        buf[..n].to_vec()
    };
    for _ in 0..3 {
        h.step(&PlayersInput::NONE);
    }
    assert!(saved().is_empty(), "nothing saved while it runs");
    h.close();
    assert_eq!(saved(), [3]);
}

#[test]
fn a_game_in_time_is_left_alone() {
    let (tx, rx) = channel();
    let mut ran = false;
    within(
        Duration::from_millis(200),
        || ran = true,
        move || {
            let _ = tx.send(());
        },
    );
    assert!(ran);
    // Past the limit, still nothing: the watch ended with the call.
    assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
}

#[test]
fn a_slow_game_is_told_on_while_it_runs() {
    let (tx, rx) = channel();
    within(
        Duration::from_millis(50),
        || {
            let told = rx.recv_timeout(Duration::from_secs(60));
            assert!(told.is_ok(), "nobody watched");
        },
        move || {
            let _ = tx.send(());
        },
    );
}

/// The child of the next test: hangs in its last call, its save written.
#[test]
#[ignore = "run by a_game_that_hangs_in_it_does_not_keep_the_process"]
fn child_that_hangs() {
    let Some(file) = std::env::var_os("TRINO_TEST_CLOSING_SAVE") else {
        return;
    };
    let mut p = PcPlatform::new(&trino_core::Caps::PC).with_save_file(PathBuf::from(file));
    last_call(|| {
        p.save_write(b"first").unwrap();
        loop {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

#[test]
fn a_game_that_hangs_in_it_does_not_keep_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let save = dir.path().join("hang.sav");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_that_hangs", "--ignored", "--nocapture"])
        .env("TRINO_TEST_CLOSING_SAVE", &save)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            panic!("still running a minute later");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(EXIT_CODE), "{status}");
    assert!(start.elapsed() >= trino_runner_pc::closing::LIMIT);
    let mut p = PcPlatform::new(&trino_core::Caps::PC).with_save_file(save);
    let mut buf = [0u8; 8];
    let n = p.save_read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"first", "what it wrote before hanging stays");
}
