//! `run`'s window loop with a real window: the frame's time (`max_dt`,
//! `Platform::frame_seconds`, issue #245) and the last call (`Game::closing`,
//! issue #221). The rules are functions with their own tests
//! (`frame::clock`, `closing::due`); this proves the loop asks them. It runs
//! `examples/window_loop.rs` and needs a display:
//! `xvfb-run -a cargo test -p trino-runner-pc --test window -- --ignored`.

#[path = "../../platform-pc/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

struct Run {
    /// Each update's `dt` and `frame_seconds(dt)`.
    updates: Vec<(f32, f32)>,
    /// The `CLOSING` lines: how many updates the game had.
    closing: Vec<usize>,
}

/// The example on `project`, quitting on update `last`.
fn play(project: &Path, last: u32, env: &[(&str, &Path)]) -> Run {
    let mut c = Command::new(env!("CARGO"));
    c.args(["run", "-q", "-p", "trino-runner-pc", "--example"])
        .args(["window_loop", "--"])
        .arg(project)
        .arg(last.to_string());
    for k in [
        "TRINO_HEADLESS",
        "TRINO_SMOKE_FRAMES",
        "TRINO_FIXED_DT",
        "TRINO_RECORD",
        "TRINO_REPLAY",
        "TRINO_NET",
        "TRINO_SAVE_DIR",
    ] {
        c.env_remove(k);
    }
    let out = c.envs(env.iter().copied()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}\n{text}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let mut run = Run {
        updates: Vec::new(),
        closing: Vec::new(),
    };
    for line in text.lines() {
        let w: Vec<&str> = line.split(' ').collect();
        match w[..] {
            ["UPDATE", _, dt, real] => run
                .updates
                .push((dt.parse().unwrap(), real.parse().unwrap())),
            ["CLOSING", n] => run.closing.push(n.parse().unwrap()),
            _ => {}
        }
    }
    run
}

#[test]
#[ignore = "opens a window; CI runs it under xvfb-run"]
fn the_window_loop_cuts_frames_at_max_dt_and_makes_the_last_call() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    common::write_project(&project.join("assets"));
    let trec = project.join("run.trec");

    // Closed by the game: every frame after the first took 0.2 s or more,
    // which the default limit would have cut to 0.1.
    let live = play(project, 4, &[("TRINO_RECORD", &trec)]);
    assert_eq!(live.updates.len(), 4);
    for (dt, real) in &live.updates[1..] {
        assert!((0.2..=1.0 / 3.0).contains(dt), "dt {dt}, real {real}");
        assert!(real >= dt, "dt {dt}, real {real}");
    }
    assert_eq!(live.closing, [4], "one last call");

    // Its recording: the same frames, no clock of this machine's and no
    // last call, though the game asks to quit again.
    let replay = play(project, 4, &[("TRINO_REPLAY", &trec)]);
    let given = |r: &Run| r.updates.iter().map(|u| u.0).collect::<Vec<_>>();
    assert_eq!(given(&replay), given(&live));
    for (dt, real) in &replay.updates {
        assert_eq!(dt, real, "a replay told the real time");
    }
    assert!(replay.closing.is_empty(), "a replay made the last call");

    // Quitting on the very first update still tells the game: it had one.
    assert_eq!(play(project, 1, &[]).closing, [1]);
    // A smoke run is nobody's.
    let smoke = play(project, 9, &[("TRINO_SMOKE_FRAMES", Path::new("2"))]);
    assert_eq!((smoke.updates.len(), smoke.closing.len()), (2, 0));
}
