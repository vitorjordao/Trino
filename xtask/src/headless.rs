//! `cargo xtask headless run` (ADR 0050): a game on the PC without a window
//! or a display, deterministic, its picture and mixed audio captured.
//!
//! ```text
//! cargo xtask headless run [--game castle64|showcase|solid-eleven|old-street] [--replay x.trec]
//!     [--frames N] [--sim n64|3ds|native|web|n64x|3dsnew] [--fps N]
//!     [--video out.gif|dir|out.mp4] [--audio out.wav] [--shot out.png] [--json]
//! ```
//!
//! It runs the PC app (the engine's `trino-app-pc`, or a project's own PC
//! host) with `TRINO_HEADLESS=1`, the host side of
//! `trino_runner_pc::headless`, and reads its `TRINO_HEADLESS:` and
//! `TRINO_REPLAY:` lines. A child process rather than this one: xtask's own
//! build stays free of the PC's audio and window crates (the console jobs
//! build it without ALSA). An mp4 needs `ffmpeg` on the `PATH`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;

use crate::project::Project;
use crate::replay::{Verdict, parse_verdict};

const USAGE: &str = "xtask: usage:\n  cargo xtask headless run [--game castle64|showcase|solid-eleven|old-street] \
     [--replay x.trec] [--frames N] [--sim n64|3ds|native|web|n64x|3dsnew] [--fps N] \
     [--video out.gif|dir|out.mp4] [--audio out.wav] [--shot out.png] [--json]";

/// What the run printed.
#[derive(Debug, Default)]
pub struct Report {
    /// The `TRINO_HEADLESS:` line's fields.
    pub fields: Vec<(String, String)>,
    pub replay: Option<Verdict>,
    /// Lines naming what was written (`TRINO_CAPTURE*`, `TRINO_SCREENSHOT`).
    pub outputs: Vec<String>,
    /// The app's `TRINO_HEADLESS_ERROR:` (an output it couldn't write, a
    /// replay that diverged, a setup error).
    pub error: Option<String>,
    pub ok: bool,
}

impl Report {
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The fields of a `TRINO_HEADLESS: k=v k=v …` line.
pub fn parse_line(line: &str) -> Option<Vec<(String, String)>> {
    let rest = line.split_once("TRINO_HEADLESS: ")?.1;
    let fields: Vec<(String, String)> = rest
        .split_whitespace()
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    fields.iter().any(|(k, _)| k == "frames").then_some(fields)
}

pub fn run(project: &Project, game: &str, args: &[&str]) -> ExitCode {
    let json_out = args.contains(&"--json");
    if args.first() != Some(&"run") {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    }
    match run_cmd(project, game, &args[1..]) {
        Ok(r) => {
            if json_out {
                println!("{}", report_json(&r));
            } else {
                for o in &r.outputs {
                    println!("{o}");
                }
                if let Some(v) = &r.replay {
                    println!("replay: {}", v.json());
                }
                if let Some(e) = &r.error {
                    eprintln!("headless: {e}");
                }
                println!(
                    "headless: {} frames, {} audio frames at {} Hz (rms {}), state hash {}, \
                     last frame {} — {} ms",
                    r.field("frames").unwrap_or("?"),
                    r.field("audio_frames").unwrap_or("?"),
                    r.field("rate").unwrap_or("?"),
                    r.field("rms").unwrap_or("?"),
                    r.field("state_hash").unwrap_or("?"),
                    r.field("frame_hash").unwrap_or("?"),
                    r.field("wall_ms").unwrap_or("?"),
                );
            }
            if r.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            if json_out {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("headless: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

fn report_json(r: &Report) -> serde_json::Value {
    let num = |k: &str| r.field(k).and_then(|v| v.parse::<u64>().ok());
    json!({
        "ok": r.ok,
        "game": r.field("game"),
        "profile": r.field("profile"),
        "fps": num("fps"),
        "frames": num("frames"),
        "audio_frames": num("audio_frames"),
        "audio_rate": num("rate"),
        "rms": r.field("rms").and_then(|v| v.parse::<f64>().ok()),
        "state_hash": r.field("state_hash"),
        "frame_hash": r.field("frame_hash"),
        "wall_ms": num("wall_ms"),
        "replay": r.replay.as_ref().map(Verdict::json),
        "outputs": r.outputs,
        "error": r.error,
    })
}

fn value<'a>(args: &[&'a str], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| *a == flag)
        .and_then(|i| args.get(i + 1).copied())
}

/// An absolute path (the child runs in the project's root).
fn abs(p: &str) -> Result<PathBuf, String> {
    std::path::absolute(Path::new(p)).map_err(|e| format!("{p}: {e}"))
}

/// The variables a machine may keep for the child: they choose hardware or
/// add diagnostics, never what the run simulates, captures or draws.
const KEEP: &[&str] = &[
    "TRINO_POWER",
    "TRINO_THREADS",
    "TRINO_PC_TNL_THREADS",
    "TRINO_TRACE",
    "TRINO_REQUIRE_GPU",
];

/// What the child's environment gets: `(name, Some(value))` to set,
/// `(name, None)` to remove. Every other `TRINO_*` the caller's shell has
/// (`inherited`) is removed first, so a variable left over from a window
/// run (`TRINO_GAME`, `TRINO_REPLAY_UNTIL`, `TRINO_CAPTURE_EVERY`, a look
/// override …) can't change the run the flags describe.
pub fn child_env(
    is_engine: bool,
    game: &str,
    args: &[&str],
    inherited: &[String],
) -> Result<Vec<(String, Option<OsString>)>, String> {
    let mut env: Vec<(String, Option<OsString>)> = inherited
        .iter()
        .filter(|k| k.starts_with("TRINO_") && !KEEP.contains(&k.as_str()))
        .map(|k| (k.clone(), None))
        .collect();
    let mut set = |k: &str, v: OsString| {
        env.retain(|(n, _)| n != k);
        env.push((k.to_string(), Some(v)));
    };
    set("TRINO_HEADLESS", "1".into());
    if is_engine {
        if !["castle64", "showcase", "solid-eleven", "old-street"].contains(&game) {
            return Err(format!(
                "--game {game}: the engine's PC app runs castle64, showcase, solid-eleven or \
                 old-street"
            ));
        }
        // castle64 is the app's default: no TRINO_GAME (removed above).
        if game != "castle64" {
            set("TRINO_GAME", game.into());
        }
    }
    if let Some(r) = value(args, "--replay") {
        set("TRINO_REPLAY", abs(r)?.into());
    }
    if let Some(n) = value(args, "--frames") {
        n.parse::<u64>()
            .map_err(|_| format!("--frames {n}: not a number"))?;
        set("TRINO_SMOKE_FRAMES", n.into());
    } else if value(args, "--replay").is_none() {
        set("TRINO_SMOKE_FRAMES", "600".into());
    }
    if let Some(v) = value(args, "--sim") {
        set("TRINO_SIM", v.into());
    }
    if let Some(f) = value(args, "--fps") {
        let fps: u32 = f
            .parse()
            .ok()
            .filter(|f| (10..=1000).contains(f))
            .ok_or(format!("--fps {f}: 10..=1000"))?;
        set("TRINO_FIXED_DT", format!("{:.9}", 1.0 / fps as f64).into());
    }
    if let Some(v) = value(args, "--video") {
        set("TRINO_CAPTURE_VIDEO", abs(v)?.into());
    }
    if let Some(a) = value(args, "--audio") {
        set("TRINO_CAPTURE_AUDIO", abs(a)?.into());
    }
    if let Some(v) = value(args, "--shot") {
        set("TRINO_SCREENSHOT", abs(v)?.into());
    }
    Ok(env)
}

fn run_cmd(project: &Project, game: &str, args: &[&str]) -> Result<Report, String> {
    let mut cmd = std::process::Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
    cmd.current_dir(&project.root)
        .args(["run", "--quiet", "-p"]);
    if project.is_engine {
        cmd.arg("trino-app-pc");
    } else {
        cmd.arg(&project.pc_package).args(project.pc_bin_flag());
    }
    let inherited: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .collect();
    for (k, v) in child_env(project.is_engine, game, args, &inherited)? {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    // The app's lines come back on stdout; its logs (and cargo's) go to
    // stderr so `--json` stays JSON.
    let out = cmd
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo run: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut report = Report::default();
    for line in stdout.lines() {
        if let Some(f) = parse_line(line) {
            report.fields = f;
        } else if let Some(v) = parse_verdict(line) {
            report.replay = Some(v);
        } else if let Some(e) = line.strip_prefix("TRINO_HEADLESS_ERROR: ") {
            report.error = Some(e.to_string());
        } else if line.starts_with("TRINO_CAPTURE") || line.starts_with("TRINO_SCREENSHOT") {
            report.outputs.push(line.to_string());
        }
    }
    if report.fields.is_empty() {
        return Err(match report.error {
            Some(e) => e,
            None => format!("the PC app printed no TRINO_HEADLESS line ({})", out.status),
        });
    }
    report.ok = out.status.success() && report.replay.as_ref().is_none_or(|v| v.ok);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_headless_line() {
        let f = parse_line(
            "TRINO_HEADLESS: game=castle64 profile=n64 fps=60 frames=761 audio_frames=608800 \
             rate=48000 rms=0.0971 state_hash=0x03b2b02ef43cc1b3 frame_hash=0x5c6b wall_ms=8826",
        )
        .unwrap();
        let r = Report {
            fields: f,
            ..Report::default()
        };
        assert_eq!(r.field("frames"), Some("761"));
        assert_eq!(r.field("audio_frames"), Some("608800"));
        assert_eq!(r.field("state_hash"), Some("0x03b2b02ef43cc1b3"));
        assert!(parse_line("TRINO_HEADLESS: nothing").is_none());
        assert!(parse_line("TRINO_FRAME: frames=3").is_none());
        assert!(parse_line("TRINO_HEADLESS_ERROR: frames=3").is_none());
    }

    fn plan(game: &str, args: &[&str], inherited: &[&str]) -> Vec<(String, Option<OsString>)> {
        let inherited: Vec<String> = inherited.iter().map(|s| s.to_string()).collect();
        child_env(true, game, args, &inherited).unwrap()
    }

    fn get<'a>(env: &'a [(String, Option<OsString>)], k: &str) -> Option<&'a Option<OsString>> {
        env.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    /// A window run's variables left in the shell don't reach the child:
    /// `TRINO_GAME=showcase` with the default `--game` runs castle64.
    #[test]
    fn the_callers_trino_variables_are_removed_before_the_flags() {
        let shell = [
            "TRINO_GAME",
            "TRINO_REPLAY_UNTIL",
            "TRINO_CAPTURE_EVERY",
            "TRINO_CAPTURE_FROM",
            "TRINO_SIM",
            "TRINO_LOOK",
            "TRINO_QUALITY",
            "TRINO_UNIX_TIME",
            "TRINO_RECORD_FROM",
            "TRINO_POWER",
            "PATH",
        ];
        let env = plan("castle64", &["--frames", "5"], &shell);
        assert_eq!(
            get(&env, "TRINO_GAME"),
            Some(&None),
            "castle64: TRINO_GAME removed"
        );
        for k in &shell[1..9] {
            assert_eq!(get(&env, k), Some(&None), "{k} removed");
        }
        assert_eq!(get(&env, "TRINO_POWER"), None, "a hardware choice stays");
        assert_eq!(get(&env, "PATH"), None, "not ours");
        assert_eq!(get(&env, "TRINO_SMOKE_FRAMES"), Some(&Some("5".into())));
        assert_eq!(get(&env, "TRINO_HEADLESS"), Some(&Some("1".into())));

        let env = plan("showcase", &["--sim", "n64"], &shell);
        assert_eq!(get(&env, "TRINO_GAME"), Some(&Some("showcase".into())));
        assert_eq!(get(&env, "TRINO_SIM"), Some(&Some("n64".into())));
        assert_eq!(env.iter().filter(|(k, _)| k == "TRINO_SIM").count(), 1);
        assert!(child_env(true, "pong", &[], &[]).is_err());
    }
}
