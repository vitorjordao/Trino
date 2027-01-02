//! `cargo xtask replay run|dump|check` (issue #67, ADR 0036) and the
//! emulator harnesses' checks of the `players` and `replay` self-test
//! steps.
//!
//! - `replay dump <file.trec> [--json]`: the header and every frame (dt,
//!   connected players, each player's held buttons, sticks, triggers,
//!   pointer, keys, the recorded hash) — a recording as an agent reads it.
//! - `replay run <file.trec> --platform pc|n64|3ds|web [--until-frame N]
//!   [--shot out.png] [--window] [--json]`: play it on that target and
//!   print where it diverged. The PC runs the game's sim headless in this
//!   process (castle64, Solid Eleven, old-street; the showcase in the PC app,
//!   so that its scene exports are not linked here), with `--shot` in the
//!   PC app without a window (`TRINO_HEADLESS=1`), or in its real window
//!   with `--window`; the consoles build an image with the
//!   recording in it (`replay.trec`) and boot it in ares or Azahar; the Web
//!   opens `?replay=` in Chromium through the Playwright harness.
//! - `replay run <file.trec> --platform n64|3ds --device sc64|everdrive|network
//!   [--ip <IP>] [--no-build]` (issue #117): the same image (`replay.trec`
//!   in its DFS or RomFS) on a real console through the `hardware` skill's
//!   loaders; the console's log is followed under a pseudo-terminal until
//!   its `TRINO_REPLAY` verdict (`TRINO_REPLAY_TIMEOUT`, default 600 s).
//!   `--no-build` deploys the image already in `target/`.
//! - `replay record <out.trec> --platform n64|3ds`: boot the game in its
//!   emulator with a `record` file in the image; it streams the live input as
//!   `TRINO_REC:` lines over its debug channel, which land in `out.trec`
//!   when the emulator closes (or its timeout, `TRINO_EMU_TIMEOUT`). Play in
//!   the emulator's window (a local ares or Azahar, not `TRINO_ARES=docker`).
//!   The PC records with `TRINO_RECORD=<file>`, the Web with `?record`.
//! - `replay cut <file.trec> --from N --out <cut.trec> [--json]` (issue
//!   #117): play the first N frames headless on the PC, snapshot the game
//!   and write the rest as a recording that starts there (`TREC` v2, the
//!   frames' hashes kept). It replays on the PC build that wrote it.
//! - `replay check <file.trec>... [--platforms pc,n64,3ds,web] [--json]`:
//!   `run` on each target; every one must replay without a divergence and
//!   end on the same hash (the cross-platform determinism gate for any
//!   recording; CI's gate is the self-test's `replay` step).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_core::replay::{Reader, Session};
use trino_core::{Button, Game, Key, PlayersInput};

use crate::project::Project;

const USAGE: &str = "xtask: usage:\n  cargo xtask replay dump <file.trec> [--json]\n  \
     cargo xtask replay record <out.trec> --platform n64|3ds\n  \
     cargo xtask replay run <file.trec> --platform pc|n64|3ds|web [--until-frame N] \
     [--shot out.png] [--window] [--json]\n  \
     cargo xtask replay run <file.trec> --platform n64|3ds --device sc64|everdrive|network \
     [--ip IP] [--no-build] [--json]\n  \
     cargo xtask replay cut <file.trec> --from N --out <cut.trec> [--json]\n  \
     cargo xtask replay check <file.trec>... [--platforms pc,n64,3ds,web] [--json]";

pub fn run(
    project: &Project,
    args: &[&str],
    device: Option<&crate::hardware::DeviceArgs>,
) -> ExitCode {
    let json = args.contains(&"--json");
    let result = match (args, device) {
        (["run", file, rest @ ..], Some(d)) => run_device(project, Path::new(file), rest, d, json),
        (_, Some(_)) => Err("--device only goes with `replay run` (issue #117)".to_string()),
        (["dump", file, ..], None) => dump(Path::new(file), json),
        (["run", file, rest @ ..], None) => run_cmd(project, Path::new(file), rest, json),
        (["check", rest @ ..], None) => check(project, rest, json),
        (["cut", file, rest @ ..], None) => cut(project, Path::new(file), rest, json),
        (["record", file, rest @ ..], None) => record(project, Path::new(file), rest),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            if json {
                println!("{}", json!({ "error": e }));
            } else {
                eprintln!("{e}");
            }
            ExitCode::FAILURE
        }
    }
}

/// A flag's value (`--platform n64`).
fn value<'a>(args: &[&'a str], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| *a == flag)
        .and_then(|i| args.get(i + 1).copied())
}

/// The games this checkout can replay headless, by the header's id.
const GAMES: [&str; 4] = ["castle64", "showcase", "solid-eleven", "old-street"];

/// The game a recording names (one of [`GAMES`], or the project's own).
pub fn game_of(header: &trino_core::replay::Header, project: &Project) -> Option<String> {
    GAMES
        .iter()
        .map(|g| g.to_string())
        .chain([project.name.clone()])
        .find(|g| trino_core::asset_id(g) == header.game)
}

fn button_names(s: &trino_core::InputState) -> Vec<String> {
    Button::ALL
        .iter()
        .filter(|b| s.is_down(**b))
        .map(|b| format!("{b:?}"))
        .collect()
}

fn key_names(s: &trino_core::InputState) -> Vec<String> {
    Key::ALL
        .iter()
        .filter(|k| s.key(**k))
        .map(|k| format!("{k:?}"))
        .collect()
}

/// `replay dump`.
fn dump(file: &Path, json_out: bool) -> Result<bool, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut r = Reader::new(&bytes).map_err(|e| format!("{}: {}", file.display(), e.message()))?;
    let h = *r.header();
    let mut frames = Vec::new();
    let mut text = String::new();
    let mut prev: Option<PlayersInput> = None;
    let mut seconds = 0f64;
    while let Some(f) = r.next_frame() {
        let f = f.map_err(|e| format!("{}: {}", file.display(), e.message()))?;
        seconds += f.dt as f64;
        let players: Vec<serde_json::Value> = (0..h.players as usize)
            .map(|p| {
                let s = &f.players.players[p];
                json!({
                    "buttons": button_names(s),
                    "stick": [s.stick.x, s.stick.y],
                    "right_stick": [s.right_stick.x, s.right_stick.y],
                    "triggers": [s.triggers.x, s.triggers.y],
                    "pointer": s.pointer.map(|v| vec![v.x, v.y]),
                    "pointer_screen": s.pointer_screen,
                    "pointer_buttons": s.pointer_bits(),
                    "wheel": s.wheel,
                    "keys": key_names(s),
                    "pad": s.pad,
                })
            })
            .collect();
        frames.push(json!({
            "frame": f.index,
            "dt": f.dt,
            "connected": f.players.connected,
            "players": players,
            "hash": f.hash.map(|v| format!("{v:#018x}")),
        }));
        if !json_out && prev.is_none_or(|p| p != f.players) {
            let mut line = format!("frame {:>6} t={seconds:>8.3}s", f.index);
            for p in 0..h.players as usize {
                if f.players.connected & (1 << p) == 0 && p > 0 {
                    continue;
                }
                let s = &f.players.players[p];
                line.push_str(&format!(
                    "  P{} [{}] stick={:.2},{:.2}",
                    p + 1,
                    button_names(s).join("+"),
                    s.stick.x,
                    s.stick.y
                ));
                if let Some(v) = s.pointer {
                    line.push_str(&format!(" pointer={:.0},{:.0}", v.x, v.y));
                }
                let k = key_names(s);
                if !k.is_empty() {
                    line.push_str(&format!(" keys={}", k.join("+")));
                }
            }
            text.push_str(&line);
            text.push('\n');
        }
        prev = Some(f.players);
    }
    let header = json!({
        "version": h.version,
        "finished": h.finished(),
        "game_id": format!("{:#010x}", h.game),
        "game": GAMES.iter().find(|g| trino_core::asset_id(g) == h.game),
        "screen": [h.screen.0, h.screen.1],
        "players": h.players,
        "hash_every": h.hash_every,
        "start_frame": h.start_frame,
        "snapshot_bytes": r.snapshot().map(|s| s.len()),
        "frames": frames.len(),
        "seconds": seconds,
        "start_hash": format!("{:#018x}", h.start_hash),
        "bytes": bytes.len(),
    });
    if json_out {
        println!("{}", json!({ "header": header, "frames": frames }));
    } else {
        println!(
            "{}: {} frames ({seconds:.2} s), {} player(s), screen {}x{}, hash every {} frame(s), \
             start hash {:#018x}, {} bytes{}",
            file.display(),
            frames.len(),
            h.players,
            h.screen.0,
            h.screen.1,
            h.hash_every,
            h.start_hash,
            bytes.len(),
            match (h.has_snapshot(), h.start_frame) {
                (true, f) => format!(
                    " (from a snapshot of session frame {f}, {} bytes)",
                    r.snapshot().map_or(0, |s| s.len())
                ),
                (false, 0) => String::new(),
                (false, f) => format!(" (a tail from session frame {f})"),
            }
        );
        print!("{text}");
    }
    Ok(true)
}

/// What a replay ended with on one target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub platform: String,
    pub ok: bool,
    pub frames: u32,
    pub checked: u32,
    pub hash: u64,
    /// The first divergence: frame, expected, got.
    pub diverged: Option<(u32, u64, u64)>,
}

impl Verdict {
    pub fn json(&self) -> serde_json::Value {
        json!({
            "platform": self.platform,
            "ok": self.ok,
            "frames": self.frames,
            "checked": self.checked,
            "hash": format!("{:#018x}", self.hash),
            "diverged": self.diverged.map(|(f, e, g)| json!({
                "frame": f,
                "expected": format!("{e:#018x}"),
                "got": format!("{g:#018x}"),
            })),
        })
    }
}

fn hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()
}

/// A `TRINO_REPLAY: ok …`, `diverged at frame …` or `refused at frame …`
/// line (refused: not ok, and nothing diverged).
pub fn parse_verdict(line: &str) -> Option<Verdict> {
    let rest = line.split_once("TRINO_REPLAY: ")?.1.trim();
    let platform = rest.rsplit_once(" on ")?.1.to_string();
    if let Some(r) = rest.strip_prefix("ok ") {
        let field = |k: &str| r.split_whitespace().find_map(|w| w.strip_prefix(k));
        return Some(Verdict {
            platform,
            ok: true,
            frames: field("frames=")?.parse().ok()?,
            checked: field("checked=")?.parse().ok()?,
            hash: hex(field("hash=")?)?,
            diverged: None,
        });
    }
    if let Some(r) = rest.strip_prefix("refused at frame ") {
        return Some(Verdict {
            platform,
            ok: false,
            frames: r.split_once(':')?.0.parse().ok()?,
            checked: 0,
            hash: 0,
            diverged: None,
        });
    }
    let r = rest.strip_prefix("diverged at frame ")?;
    let (frame, r) = r.split_once(' ')?;
    let expected = r.split_once("expected ")?.1.split(',').next()?;
    let got = r.split_once("got ")?.1.split(')').next()?;
    let (frame, expected, got) = (frame.parse().ok()?, hex(expected)?, hex(got)?);
    Some(Verdict {
        platform,
        ok: false,
        frames: frame,
        checked: 0,
        hash: got,
        diverged: Some((frame, expected, got)),
    })
}

/// A platform without devices or services: what a recorded game's update
/// sees in the headless PC run.
struct Headless {
    players: trino_core::HostedPlayers,
    start: std::time::Instant,
}

impl trino_core::Platform for Headless {
    fn now_micros(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }
    fn log(&self, _: &str) {}
    fn hosted_players(&self) -> Option<&trino_core::HostedPlayers> {
        Some(&self.players)
    }
    fn hosted_players_mut(&mut self) -> Option<&mut trino_core::HostedPlayers> {
        Some(&mut self.players)
    }
}

struct Mute;
impl trino_core::Audio for Mute {
    fn play_sound(&mut self, _: trino_core::SoundId) {}
    fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// A fresh game of `name` at `screen` (the headless PC run).
pub fn make_game(name: &str, screen: trino_core::Vec2) -> Option<Box<dyn Game>> {
    Some(match name {
        "castle64" => Box::new(castle64::Castle64Game::new(screen)),
        "solid-eleven" => Box::new(solid_eleven::SolidElevenGame::new(screen)),
        "old-street" => Box::new(old_street::OldStreetGame::new(screen)),
        _ => return None,
    })
}

/// The recording on the PC, in this process, without a window: the
/// game's sim only (rendering never changes it).
pub fn run_headless(bytes: &[u8], name: &str, until: Option<u32>) -> Result<Verdict, String> {
    let header = *Reader::new(bytes).map_err(|e| e.message())?.header();
    let screen = trino_core::Vec2::new(header.screen.0 as f32, header.screen.1 as f32);
    let mut game = make_game(name, screen)
        .ok_or_else(|| format!("`{name}` can't run headless here: use --window"))?;
    let mut platform = Headless {
        players: trino_core::HostedPlayers::new(),
        start: std::time::Instant::now(),
    };
    let mut session = Session::replay(bytes, name, until).map_err(|e| e.message())?;
    if !session.restore(game.as_mut()) {
        return Err(format!(
            "the recording's snapshot doesn't load into this build of `{name}`"
        ));
    }
    session.start(game.as_ref());
    while let Some((players, dt)) = session.input(&PlayersInput::NONE, 0.0) {
        platform.players.publish_players(&players);
        game.update_with(&mut platform, &players.players[0], &mut Mute, dt);
        session.after(game.as_ref(), &players, dt, &mut |_: &[u8]| {});
    }
    let mut line = String::new();
    let _ = session.verdict("pc", &mut line);
    parse_verdict(&line).ok_or_else(|| format!("no verdict ({line})"))
}

/// `replay cut`: the recording from frame `--from` on, starting from a
/// snapshot of the game there (headless PC run).
fn cut(project: &Project, file: &Path, args: &[&str], json_out: bool) -> Result<bool, String> {
    let from: u32 = value(args, "--from")
        .and_then(|v| v.parse().ok())
        .ok_or("replay cut: --from <frame>")?;
    let out = value(args, "--out").ok_or("replay cut: --out <cut.trec>")?;
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut r = Reader::new(&bytes).map_err(|e| e.message())?;
    let header = *r.header();
    let name = game_of(&header, project).ok_or("replay cut: a game this checkout can't run")?;
    let screen = trino_core::Vec2::new(header.screen.0 as f32, header.screen.1 as f32);
    let mut game = make_game(&name, screen).ok_or(format!("`{name}` can't run headless here"))?;
    let mut platform = Headless {
        players: trino_core::HostedPlayers::new(),
        start: std::time::Instant::now(),
    };
    if let Some(state) = r.snapshot()
        && !game.load_state(state)
    {
        return Err("the recording's snapshot doesn't load into this build".into());
    }
    let mut played = 0u32;
    let mut rest = Vec::new();
    while let Some(f) = r.next_frame() {
        let f = f.map_err(|e| e.message())?;
        if played < from {
            platform.players.publish_players(&f.players);
            game.update_with(&mut platform, &f.players.players[0], &mut Mute, f.dt);
            played += 1;
            if played == from
                && let Some(h) = f.hash
                && game.state_hash() != Some(h)
            {
                return Err(format!("the recording diverged before frame {from}"));
            }
        } else {
            rest.push(f);
        }
    }
    if played < from {
        return Err(format!("the recording has only {played} frames"));
    }
    if !game.portable_state() {
        return Err(format!(
            "`{name}`'s snapshots don't leave the process (Game::portable_state): it can't be cut"
        ));
    }
    let mut state = vec![0u8; game.state_size()];
    let n = game
        .save_state(&mut state)
        .ok_or(format!("`{name}` has no save_state: it can't be cut"))?;
    state.truncate(n);
    let mut h =
        trino_core::replay::Header::new(&name, header.screen, header.players, header.hash_every);
    h.start_frame = header.start_frame + from;
    h.start_hash = game.state_hash().unwrap_or(0);
    let mut cut = Vec::new();
    let mut sink = |b: &[u8]| cut.extend_from_slice(b);
    let mut rec = trino_core::replay::Recorder::begin_from(h, &state, &mut sink);
    for f in &rest {
        rec.frame(&mut sink, &f.players, f.dt, f.hash);
    }
    let head = rec.finish_header();
    cut[..trino_core::replay::HEADER_LEN].copy_from_slice(&head);
    std::fs::write(out, &cut).map_err(|e| format!("{out}: {e}"))?;
    let report = json!({
        "out": out,
        "game": name,
        "from": from,
        "frames": rest.len(),
        "snapshot_bytes": state.len(),
        "bytes": cut.len(),
        "start_hash": format!("{:#018x}", h.start_hash),
    });
    if json_out {
        println!("{report}");
    } else {
        println!(
            "[replay] {out}: {name} from frame {from}, {} frames, snapshot {} bytes, {} bytes",
            rest.len(),
            state.len(),
            cut.len()
        );
    }
    Ok(true)
}

/// The engine's PC app (castle64, the showcase, Solid Eleven) or a
/// project's PC host, replaying in its window, or with `headless` without
/// one (`TRINO_HEADLESS=1`, ADR 0050: no display needed); `shot` gets its
/// last frame.
fn run_window(
    project: &Project,
    file: &Path,
    name: &str,
    until: Option<u32>,
    shot: Option<&Path>,
    headless: bool,
) -> Result<Verdict, String> {
    let mut cmd = std::process::Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
    cmd.current_dir(&project.root)
        .arg("run")
        .arg("--quiet")
        .arg("-p");
    if project.is_engine {
        cmd.arg("trino-app-pc");
        if name != "castle64" {
            cmd.env("TRINO_GAME", name);
        }
    } else {
        cmd.arg(&project.pc_package).args(project.pc_bin_flag());
    }
    cmd.env("TRINO_REPLAY", file);
    if headless {
        cmd.env("TRINO_HEADLESS", "1");
    } else {
        cmd.env("TRINO_WINDOWED", "1");
    }
    if let Some(u) = until {
        cmd.env("TRINO_REPLAY_UNTIL", u.to_string());
    }
    if let Some(s) = shot {
        cmd.env("TRINO_SCREENSHOT", s);
    }
    let out = cmd
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo run: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .find_map(parse_verdict)
        .ok_or_else(|| format!("the PC app printed no TRINO_REPLAY line ({})", out.status))
}

/// Where a staged session goes in a console image: set by [`run_console`]
/// and the `--record` runs, read by the bakes ([`stage`]).
const STAGE_REPLAY: &str = "TRINO_REPLAY_STAGE";
const STAGE_UNTIL: &str = "TRINO_REPLAY_STAGE_UNTIL";
const STAGE_SHOT: &str = "TRINO_REPLAY_STAGE_SHOT";
const STAGE_RECORD: &str = "TRINO_RECORD_STAGE";

/// Put the session `replay run` / `run --record` asked for into a console
/// image's file system (`dir`: the N64's DFS, the 3DS's RomFS).
pub fn stage(dir: &Path) -> Result<(), String> {
    if let Ok(src) = std::env::var(STAGE_REPLAY) {
        std::fs::copy(&src, dir.join("replay.trec")).map_err(|e| format!("{src}: {e}"))?;
        if let Ok(u) = std::env::var(STAGE_UNTIL) {
            std::fs::write(dir.join("replay_until"), u).map_err(|e| e.to_string())?;
        }
        if std::env::var_os(STAGE_SHOT).is_some() {
            std::fs::write(dir.join("replay_shot"), "1").map_err(|e| e.to_string())?;
        }
    }
    if let Ok(game) = std::env::var(STAGE_RECORD) {
        std::fs::write(dir.join("record"), game).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The 3DS's local-wireless session (issue #117): `TRINO_UDS="host 2
/// hash_at=760"` (or `join 2`) puts a `/uds` file in the RomFS, and
/// `TRINO_UDS_SCRIPT=<file.trec>` the recording whose seat the console
/// plays (`trino_platform_3ds::uds`). Only the 3DS reads them.
pub fn stage_uds(dir: &Path) -> Result<(), String> {
    let plan = std::env::var("TRINO_UDS")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let Some(plan) = plan else {
        return Ok(());
    };
    let first = plan.split_whitespace().next().unwrap_or("");
    if first != "host" && first != "join" {
        return Err(format!(
            "TRINO_UDS={plan}: `host <players>` or `join <players>` [delay=N] [hash_at=N]"
        ));
    }
    std::fs::write(dir.join("uds"), &plan).map_err(|e| e.to_string())?;
    if let Ok(script) = std::env::var("TRINO_UDS_SCRIPT") {
        std::fs::copy(&script, dir.join("uds_script")).map_err(|e| format!("{script}: {e}"))?;
    }
    println!("[3ds] local wireless: {plan}");
    Ok(())
}

/// Stage a session for the next console build (this process only).
pub fn set_stage(replay: Option<&Path>, until: Option<u32>, shot: bool, record: Option<&str>) {
    // SAFETY: xtask is single-threaded here (before any build or boot).
    unsafe {
        for k in [STAGE_REPLAY, STAGE_UNTIL, STAGE_SHOT, STAGE_RECORD] {
            std::env::remove_var(k);
        }
        if let Some(r) = replay {
            std::env::set_var(STAGE_REPLAY, r);
        }
        if let Some(u) = until {
            std::env::set_var(STAGE_UNTIL, u.to_string());
        }
        if shot {
            std::env::set_var(STAGE_SHOT, "1");
        }
        if let Some(g) = record {
            std::env::set_var(STAGE_RECORD, g);
        }
    }
}

/// Build the console image with the recording in it, boot it in its
/// emulator, read the verdict (and the last frame's dump with `shot`).
fn run_console(
    project: &Project,
    platform: &str,
    file: &Path,
    until: Option<u32>,
    shot: Option<&Path>,
) -> Result<Verdict, String> {
    let file = file
        .canonicalize()
        .map_err(|e| format!("{}: {e}", file.display()))?;
    set_stage(Some(&file), until, shot.is_some(), None);
    let built = match platform {
        "n64" => crate::n64::build(project, false),
        _ => crate::n3ds::build(project, false),
    };
    set_stage(None, None, false, None);
    if built != ExitCode::SUCCESS {
        return Err(format!("the {platform} build failed"));
    }
    let mut verdict = None;
    let mut fb = crate::fbgolden::FbCapture::default();
    let mut shot_img = None;
    let mut on_line = |line: &str| {
        if fb.feed(line) {
            if fb.done() {
                shot_img = fb.image().ok();
                if let (Ok(dir), Some((w, h, rgba))) = (std::env::var("TRINO_DUMPDIR"), &shot_img) {
                    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = crate::fbgolden::write_png(std::path::Path::new(&format!("{dir}/dump{n}.png")), *w, *h, rgba);
                }
                fb = crate::fbgolden::FbCapture::default();
            }
            return false;
        }
        if line.contains("TRINO_") {
            println!("[{platform}] {}", line.trim());
        }
        if let Some(v) = parse_verdict(line) {
            verdict = Some(v);
        }
        line.contains("TRINO_REPLAY_DONE")
    };
    match platform {
        "n64" => crate::n64::boot_for_lines(
            project,
            std::env::var("TRINO_PAK").map_or(true, |v| v != "0"),
            &mut on_line,
        )?,
        _ => crate::n3ds::boot_for_lines(&project.app_3dsx(), &mut on_line)?,
    }
    if let (Some(path), Some((w, h, rgba))) = (shot, shot_img) {
        crate::fbgolden::write_png(path, w, h, &rgba)?;
        println!("[{platform}] last frame: {}", path.display());
    }
    verdict.ok_or_else(|| format!("the {platform} run printed no TRINO_REPLAY verdict"))
}

/// `replay record`: the console's own recording of a play session.
fn record(project: &Project, out: &Path, args: &[&str]) -> Result<bool, String> {
    let platform = value(args, "--platform").ok_or("replay record needs --platform n64|3ds")?;
    let name = if project.is_engine {
        "castle64".to_string()
    } else {
        project.name.clone()
    };
    set_stage(None, None, false, Some(&name));
    let built = match platform {
        "n64" => crate::n64::build(project, false),
        "3ds" => crate::n3ds::build(project, false),
        p => {
            return Err(format!(
                "replay record: `{p}` (n64 or 3ds; the PC: TRINO_RECORD)"
            ));
        }
    };
    set_stage(None, None, false, None);
    if built != ExitCode::SUCCESS {
        return Err(format!("the {platform} build failed"));
    }
    println!("[{platform}] recording {name}: play in the emulator, close it to stop");
    let mut rec = Rerecord::default();
    let mut on_line = |line: &str| {
        rec.feed(line);
        false
    };
    let run = match platform {
        "n64" => crate::n64::boot_for_lines(project, true, &mut on_line),
        _ => crate::n3ds::boot_for_lines(&project.app_3dsx(), &mut on_line),
    };
    if rec.bytes.is_empty() {
        return Err(format!(
            "no recording came back ({})",
            run.err().unwrap_or_default()
        ));
    }
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(out, &rec.bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    let frames = Reader::new(&rec.bytes).map(|r| {
        let mut r = r;
        let mut n = 0;
        while let Some(Ok(_)) = r.next_frame() {
            n += 1;
        }
        n
    });
    println!(
        "[{platform}] {}: {} frames, {} bytes",
        out.display(),
        frames.unwrap_or(0),
        rec.bytes.len()
    );
    Ok(true)
}

/// The Web build with the recording beside it, `?replay=` in Chromium.
fn run_web(
    project: &Project,
    file: &Path,
    name: &str,
    until: Option<u32>,
    shot: Option<&Path>,
) -> Result<Verdict, String> {
    let web = project.root.join("target/web");
    crate::web::build_inner(
        project,
        &crate::web::BuildOptions {
            release: true,
            out: Some(web.clone()),
            ..Default::default()
        },
    )?;
    std::fs::copy(file, web.join("replay.trec")).map_err(|e| format!("{}: {e}", file.display()))?;
    let harness = project.engine.join("tools/web-test");
    crate::web::ensure_harness(&harness, &["chromium".to_string()])?;
    let port = crate::web::serve(web, 0)?;
    let out = project.root.join("target/web-replay");
    let _ = std::fs::remove_dir_all(&out);
    let mut page = format!("?game={name}&replay=replay.trec");
    if let Some(u) = until {
        page.push_str(&format!("&replay_until={u}"));
    }
    let mut cmd = crate::web::harness_command(&project.root, &harness.join("run.mjs"));
    cmd.arg("--url")
        .arg(format!("http://127.0.0.1:{port}/"))
        .arg("--out")
        .arg(&out)
        .args(["--browsers", "chromium", "--page", &page]);
    if let Some(s) = shot {
        let abs = std::path::absolute(s).map_err(|e| e.to_string())?;
        cmd.arg("--shot").arg(abs);
    }
    // The harness's own lines go to stderr: `--json` stays JSON.
    let _ = cmd.stdout(std::process::Stdio::inherit()).status();
    let console =
        std::fs::read_to_string(out.join("chromium-webgl2/console.log")).unwrap_or_default();
    console.lines().find_map(parse_verdict).ok_or_else(|| {
        format!(
            "the page printed no TRINO_REPLAY verdict ({})",
            out.display()
        )
    })
}

/// Environment variables for the time of one run, as they were after it: a
/// build and its emulator read them, and the next recording of a `replay
/// check` must not.
struct ScopedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl ScopedEnv {
    fn set(&mut self, key: &'static str, value: &str) {
        self.0.push((key, std::env::var_os(key)));
        // SAFETY: xtask is single-threaded here (before the build); its test
        // of this runs in a process of its own.
        unsafe { std::env::set_var(key, value) };
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (key, old) in self.0.drain(..).rev() {
            // SAFETY: as `set`.
            unsafe {
                match old {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

/// What a run of `name`'s recording on `platform` needs of the environment;
/// `set` says which variables the caller already has.
fn run_vars(
    engine: bool,
    platform: &str,
    name: &str,
    set: impl Fn(&str) -> bool,
) -> Vec<(&'static str, String)> {
    let mut vars = Vec::new();
    // The engine's console images are built for one game, whatever the shell
    // still says.
    if engine && matches!(platform, "n64" | "3ds") {
        vars.push(("TRINO_N64_GAME", name.to_string()));
        vars.push(("TRINO_3DS_GAME", name.to_string()));
    }
    // The walk draws the whole street: on an emulator or a software GPU a
    // frame takes a second or more, so the whole-run limits are raised where
    // the caller set none. The idle limit stays: on a console the walk's game
    // prints its progress (`TRINO_PROGRESS`).
    if name == "old-street" {
        for key in ["TRINO_EMU_TIMEOUT", "TRINO_WEB_TIMEOUT"] {
            if !set(key) {
                vars.push((key, "3600".to_string()));
            }
        }
    }
    vars
}

/// [`run_vars`], set until the value drops.
fn run_env(project: &Project, platform: &str, name: &str) -> ScopedEnv {
    let mut env = ScopedEnv(Vec::new());
    let set = |key: &str| std::env::var_os(key).is_some();
    for (key, value) in run_vars(project.is_engine, platform, name, set) {
        env.set(key, &value);
    }
    env
}

/// `run` on one platform.
fn run_on(
    project: &Project,
    platform: &str,
    file: &Path,
    until: Option<u32>,
    shot: Option<&Path>,
    window: bool,
) -> Result<Verdict, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let header = *Reader::new(&bytes)
        .map_err(|e| format!("{}: {}", file.display(), e.message()))?
        .header();
    let name = game_of(&header, project).ok_or_else(|| {
        format!(
            "{}: a recording of a game this project doesn't have",
            file.display()
        )
    })?;
    let _env = run_env(project, platform, &name);
    match platform {
        "pc" if window || shot.is_some() => run_window(project, file, &name, until, shot, !window),
        // Not linked here (its scene exports would be): the PC app, headless.
        "pc" if project.is_engine && name == "showcase" => {
            run_window(project, file, &name, until, None, true)
        }
        "pc" => run_headless(&bytes, &name, until),
        "n64" | "3ds" => {
            if project.is_engine && !["castle64", "old-street"].contains(&name.as_str()) {
                return Err(format!(
                    "the engine's {platform} image runs castle64 or old-street; replay `{name}` \
                     from its project"
                ));
            }
            run_console(project, platform, file, until, shot)
        }
        "web" => run_web(project, file, &name, until, shot),
        _ => Err(format!("unknown platform `{platform}` (pc, n64, 3ds, web)")),
    }
}

/// `replay run --device`: the recording on a real console (issue #117).
fn run_device(
    project: &Project,
    file: &Path,
    args: &[&str],
    d: &crate::hardware::DeviceArgs,
    json_out: bool,
) -> Result<bool, String> {
    let platform = value(args, "--platform").unwrap_or(d.device.platform());
    if platform != d.device.platform() {
        return Err(format!(
            "--platform {platform} with a {} device",
            d.device.platform()
        ));
    }
    let until = value(args, "--until-frame").and_then(|v| v.parse().ok());
    let file = file
        .canonicalize()
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let header = *Reader::new(&bytes).map_err(|e| e.message())?.header();
    if header.has_snapshot() {
        return Err(
            "a recording from a snapshot replays on the build and target that wrote it \
             (the PC): consoles replay recordings from boot"
                .into(),
        );
    }
    // For the build of the console's image: the game the recording is of.
    let name = game_of(&header, project).ok_or("replay run: a game this project doesn't have")?;
    let _env = run_env(project, platform, &name);
    if !args.contains(&"--no-build") {
        set_stage(Some(&file), until, false, None);
        let built = match platform {
            "n64" => crate::n64::build(project, false),
            _ => crate::n3ds::build(project, false),
        };
        set_stage(None, None, false, None);
        if built != ExitCode::SUCCESS {
            return Err(format!("the {platform} build failed"));
        }
    }
    let timeout = std::env::var("TRINO_REPLAY_TIMEOUT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let mut verdict = None;
    crate::hardware::deploy_watch(
        project,
        d,
        std::time::Duration::from_secs(timeout),
        &mut |line| {
            if let Some(v) = parse_verdict(line) {
                verdict = Some(v);
            }
            line.contains("TRINO_REPLAY_DONE")
                || (verdict.is_some() && line.contains("TRINO_REPLAY:"))
        },
    )?;
    let v = verdict.ok_or("the console printed no TRINO_REPLAY verdict")?;
    if json_out {
        println!("{}", v.json());
    } else {
        println!(
            "replay: {} on {} ({}) — {} frames, {} hashes checked, final hash {:#018x}",
            match (v.ok, v.diverged) {
                (true, _) => "ok",
                (false, Some(_)) => "diverged",
                (false, None) => "refused",
            },
            v.platform,
            d.device.name(),
            v.frames,
            v.checked,
            v.hash
        );
    }
    Ok(v.ok)
}

/// `replay run`.
fn run_cmd(project: &Project, file: &Path, args: &[&str], json_out: bool) -> Result<bool, String> {
    let platform = value(args, "--platform").unwrap_or("pc");
    let until = value(args, "--until-frame")
        .map(|v| {
            v.parse::<u32>()
                .map_err(|_| format!("--until-frame {v}: not a number"))
        })
        .transpose()?;
    let shot = value(args, "--shot").map(PathBuf::from);
    let v = run_on(
        project,
        platform,
        file,
        until,
        shot.as_deref(),
        args.contains(&"--window"),
    )?;
    if json_out {
        println!("{}", v.json());
    } else {
        match v.diverged {
            None if !v.ok => println!(
                "replay: refused on {} at frame {}: the recording needs what this target doesn't store",
                v.platform, v.frames
            ),
            None => println!(
                "replay: ok on {} — {} frames, {} hashes checked, final hash {:#018x}",
                v.platform, v.frames, v.checked, v.hash
            ),
            Some((f, e, g)) => println!(
                "replay: diverged at frame {f} on {} (expected {e:#018x}, got {g:#018x})",
                v.platform
            ),
        }
    }
    Ok(v.ok)
}

/// `replay check`: every platform, the same verdict.
fn check(project: &Project, args: &[&str], json_out: bool) -> Result<bool, String> {
    let platforms: Vec<&str> = value(args, "--platforms")
        .unwrap_or("pc,n64,3ds,web")
        .split(',')
        .collect();
    let files: Vec<&str> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && (*i == 0 || args[i - 1] != "--platforms"))
        .map(|(_, a)| *a)
        .collect();
    if files.is_empty() {
        return Err(USAGE.to_string());
    }
    let mut all_ok = true;
    let mut report = Vec::new();
    for file in &files {
        let mut verdicts = Vec::new();
        for p in &platforms {
            let v = run_on(project, p, Path::new(file), None, None, false).unwrap_or_else(|e| {
                Verdict {
                    platform: p.to_string(),
                    ok: false,
                    frames: 0,
                    checked: 0,
                    hash: 0,
                    diverged: None,
                }
                .with_error(&e)
            });
            verdicts.push(v);
        }
        let first = verdicts.first().map(|v| v.hash);
        let same = verdicts.iter().all(|v| v.ok && Some(v.hash) == first);
        all_ok &= same;
        if !json_out {
            for v in &verdicts {
                println!(
                    "{file}: {:<4} {} frames={} checked={} hash={:#018x}{}",
                    v.platform,
                    if v.ok { "ok  " } else { "FAIL" },
                    v.frames,
                    v.checked,
                    v.hash,
                    v.diverged
                        .map(|(f, _, _)| format!(" diverged at frame {f}"))
                        .unwrap_or_default()
                );
            }
            println!(
                "{file}: {}",
                if same {
                    "every platform replayed it to the same hash"
                } else {
                    "the platforms disagree"
                }
            );
        }
        report.push(json!({
            "file": file,
            "same": same,
            "runs": verdicts.iter().map(Verdict::json).collect::<Vec<_>>(),
        }));
    }
    if json_out {
        println!("{}", json!({ "ok": all_ok, "recordings": report }));
    }
    Ok(all_ok)
}

impl Verdict {
    fn with_error(self, e: &str) -> Verdict {
        eprintln!("[{}] {e}", self.platform);
        self
    }
}

/// The self-test's `TRINO_STEP:players connected=<mask> players=<n>` line
/// against the controllers the emulator plugs in (ares: all four ports;
/// Azahar: the one player). Returns the line's summary.
pub fn check_players_step(step: Option<&str>, want_mask: &str) -> Result<String, String> {
    let step =
        step.ok_or("players: the self-test printed no `TRINO_STEP:players connected=` line")?;
    let rest = step
        .split_once("TRINO_STEP:players ")
        .map(|(_, r)| r.trim())
        .ok_or_else(|| format!("players: bad line `{step}`"))?;
    let mask = rest
        .split_whitespace()
        .find_map(|w| w.strip_prefix("connected="))
        .ok_or_else(|| format!("players: no mask in `{rest}`"))?;
    if mask != want_mask {
        return Err(format!(
            "players: the emulator plugs in {want_mask} but the self-test saw `{rest}`"
        ));
    }
    Ok(rest.to_string())
}

/// The self-test's `TRINO_STEP:lockstep … hash=…` line (issue #117): the
/// consoles' lockstep played to the PC's state ([`castle64::selftest::LOCKSTEP_HASH`]).
pub fn check_lockstep_step(step: Option<&str>) -> Result<String, String> {
    let step = step.ok_or("lockstep: the self-test printed no `TRINO_STEP:lockstep` line")?;
    let rest = step
        .split_once("TRINO_STEP:lockstep ")
        .map(|(_, r)| r.trim())
        .ok_or_else(|| format!("lockstep: bad line `{step}`"))?;
    let hash = rest
        .split_whitespace()
        .find_map(|w| w.strip_prefix("hash="))
        .and_then(hex)
        .ok_or_else(|| format!("lockstep: no hash in `{rest}`"))?;
    if hash != castle64::selftest::LOCKSTEP_HASH {
        return Err(format!(
            "lockstep: `{rest}`, the PC ends on {:#018x}",
            castle64::selftest::LOCKSTEP_HASH
        ));
    }
    Ok(rest.to_string())
}

/// The self-test's `TRINO_STEP:replay ok frames=… checked=… hash=…` line:
/// present, with every frame checked. Returns its summary.
pub fn check_replay_step(step: Option<&str>) -> Result<String, String> {
    let step = step.ok_or("replay: the self-test printed no `TRINO_STEP:replay ok` line")?;
    let rest = step
        .split_once("TRINO_STEP:replay ok ")
        .map(|(_, r)| r.trim())
        .ok_or_else(|| format!("replay: bad line `{step}`"))?;
    let field = |k: &str| {
        rest.split_whitespace()
            .find_map(|w| w.strip_prefix(k))
            .and_then(|v| v.parse::<u32>().ok())
    };
    match (field("frames="), field("checked=")) {
        (Some(f), Some(c)) if f > 0 && c == f => Ok(rest.to_string()),
        _ => Err(format!("replay: not every frame was checked: `{rest}`")),
    }
}

/// The castle64 fixture the `replay` step plays (the PC's recording).
pub const FIXTURE: &str = "assets/shared/replays/castle64_green.trec";

/// What a target sent back over its debug channel while it replayed the
/// fixture (`TRINO_REC:` lines, `TRINO_REC_END`): the frames it fed and
/// the hashes it computed, recorded again by its own recorder.
#[derive(Default)]
pub struct Rerecord {
    pub bytes: Vec<u8>,
    pub ended: bool,
}

impl Rerecord {
    /// Take a `TRINO_REC` line (true), or leave any other line (false).
    pub fn feed(&mut self, line: &str) -> bool {
        if line.contains("TRINO_REC_END") {
            self.ended = true;
            return true;
        }
        trino_core::replay::decode_line(line, &mut |b: &[u8]| self.bytes.extend_from_slice(b))
            .is_some()
    }

    /// The re-recording against the PC's file, byte for byte; written to
    /// `out` for a look when it differs (or always). Returns a summary.
    pub fn check(&self, engine: &std::path::Path, out: &std::path::Path) -> Result<String, String> {
        if !self.ended {
            return Err("replay: the target's re-recording never ended (TRINO_REC_END)".into());
        }
        if let Some(dir) = out.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(out, &self.bytes);
        let fixture = std::fs::read(engine.join(FIXTURE)).map_err(|e| format!("{FIXTURE}: {e}"))?;
        if self.bytes != fixture {
            let at = self
                .bytes
                .iter()
                .zip(&fixture)
                .position(|(a, b)| a != b)
                .unwrap_or(self.bytes.len().min(fixture.len()));
            return Err(format!(
                "replay: the target's re-recording ({} bytes, {}) differs from the PC's \
                 ({} bytes) at byte {at}",
                self.bytes.len(),
                out.display(),
                fixture.len()
            ));
        }
        Ok(format!("{} bytes identical to the PC's", self.bytes.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_recording_gets_its_own_games_variables() {
        let none = |_: &str| false;
        let walk = run_vars(true, "3ds", "old-street", none);
        assert!(walk.contains(&("TRINO_3DS_GAME", "old-street".into())));
        assert!(walk.contains(&("TRINO_EMU_TIMEOUT", "3600".into())));
        let castle = run_vars(true, "n64", "castle64", none);
        assert!(castle.contains(&("TRINO_N64_GAME", "castle64".into())));
        assert_eq!(castle.len(), 2, "{castle:?}");
        // A limit the caller set stays; a PC run and a project need no game.
        assert!(run_vars(true, "pc", "old-street", |_| true).is_empty());
        assert!(run_vars(false, "3ds", "castle64", none).is_empty());
    }

    /// Changes this process's environment, which other tests read: it runs in
    /// a process of its own.
    #[test]
    fn a_run_leaves_the_environment_as_it_found_it() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "replay::tests::environment_child"])
            .args(["--ignored", "--test-threads=1", "--nocapture"])
            .env("TRINO_SCOPED_ENV_CHILD", "1")
            .env_remove("TRINO_3DS_GAME")
            .env_remove("TRINO_EMU_TIMEOUT")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && out.contains("1 passed"), "{out}");
    }

    #[test]
    #[ignore = "the child of a_run_leaves_the_environment_as_it_found_it"]
    fn environment_child() {
        if std::env::var_os("TRINO_SCOPED_ENV_CHILD").is_none() {
            return;
        }
        let project = Project::engine();
        let var = |key| std::env::var(key).ok();
        {
            let _walk = run_env(&project, "3ds", "old-street");
            assert_eq!(var("TRINO_3DS_GAME").as_deref(), Some("old-street"));
            // The next recording of a `replay check` is castle64's, in the
            // same process: its image is not the walk's.
            let _castle = run_env(&project, "3ds", "castle64");
            assert_eq!(var("TRINO_3DS_GAME").as_deref(), Some("castle64"));
        }
        assert_eq!(var("TRINO_3DS_GAME"), None);
        assert_eq!(var("TRINO_EMU_TIMEOUT"), None);
    }

    #[test]
    fn the_lockstep_line_is_held_to_the_pcs_hash() {
        let good = format!(
            "[azahar] TRINO_STEP:lockstep frames=600 stalls=50 checked=400 lost=270 hash={:#018x}",
            castle64::selftest::LOCKSTEP_HASH
        );
        assert!(check_lockstep_step(Some(&good)).is_ok());
        let bad = good.replace("hash=0x", "hash=0x1");
        assert!(check_lockstep_step(Some(&bad)).is_err());
        assert!(check_lockstep_step(None).is_err());
    }

    #[test]
    fn verdict_lines_parse() {
        let ok = parse_verdict(
            "[ares] TRINO_REPLAY: ok frames=731 checked=731 hash=0x1f43636b3dddc909 on n64",
        )
        .unwrap();
        assert_eq!(
            (ok.platform.as_str(), ok.ok, ok.frames, ok.checked, ok.hash),
            ("n64", true, 731, 731, 0x1f43636b3dddc909)
        );
        let bad = parse_verdict(
            "TRINO_REPLAY: diverged at frame 101 (expected 0x00000000000000aa, got 0x00000000000000bb) on pc",
        )
        .unwrap();
        assert_eq!(bad.diverged, Some((101, 0xaa, 0xbb)));
        assert!(!bad.ok);
        // Issue #199: a recording with touches on a target that stores none.
        let refused = parse_verdict(
            "TRINO_REPLAY: refused at frame 12: the recording has touches, which this target doesn't store on n64",
        )
        .unwrap();
        assert_eq!(
            (refused.ok, refused.frames, refused.diverged),
            (false, 12, None)
        );
        assert_eq!(parse_verdict("TRINO_STEP:replay ok frames=1"), None);
    }

    #[test]
    fn the_harness_reads_the_players_and_replay_lines() {
        let line = "[ares] TRINO_STEP:players connected=1111 players=4";
        assert!(check_players_step(Some(line), "1111").is_ok());
        assert!(check_players_step(Some(line), "0001").is_err());
        assert!(check_players_step(None, "0001").is_err());
        let ok =
            "TRINO_STEP:replay ok frames=731 checked=731 hash=0x1f43636b3dddc909 load_frames=2";
        assert!(check_replay_step(Some(ok)).is_ok());
        let partial = "TRINO_STEP:replay ok frames=731 checked=700 hash=0x0";
        assert!(check_replay_step(Some(partial)).is_err());
        assert!(check_replay_step(None).is_err());
    }
}
