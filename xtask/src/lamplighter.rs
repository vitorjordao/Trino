//! `cargo xtask blender lamplighter [pc] [3ds] [n64] [--sheet | --shots]`: the
//! reference character of the model art epic (issue #387), from its scripts.
//!
//! - with no flag, `tools/blender/lamplighter.py` rebuilds the models (one
//!   Blender per target, side by side) under
//!   `assets/shared/models/lamplighter/`, each checked by the engine's bake;
//! - `--sheet` redraws `art/lamplighter/sheet.png` and `sheet.json`
//!   (`tools/blender/lamplighter_sheet.py`);
//! - `--shots` renders every picture of `docs/art/lamplighter/`: the cameras of
//!   `scenes/lamplighter.scene.ron` on the three looks, into
//!   `target/lamplighter/<platform>_<camera>.png`, or `--out <dir>`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};

pub const USAGE: &str =
    "cargo xtask blender lamplighter [pc] [3ds] [n64] [--sheet | --shots [--out <dir>]]";
const PLATFORMS: [&str; 3] = ["pc", "3ds", "n64"];
/// The cameras of the scene, without their `cam_`.
const CAMERAS: [&str; 6] = ["whole", "face", "hand", "elbow", "back", "game"];

pub fn run(root: &Path, blender: Option<PathBuf>, rest: &[&str]) -> ExitCode {
    match work(root, blender, rest) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[lamplighter] {e}");
            ExitCode::FAILURE
        }
    }
}

fn work(root: &Path, blender: Option<PathBuf>, rest: &[&str]) -> Result<(), String> {
    let (mut sheet, mut shots, mut out, mut only) = (false, false, None, Vec::new());
    let mut args = rest.iter();
    while let Some(a) = args.next() {
        match *a {
            "--sheet" => sheet = true,
            "--shots" => shots = true,
            "--out" => out = Some(args.next().ok_or("--out needs a folder")?),
            p if PLATFORMS.contains(&p) => only.push(p),
            other => return Err(format!("unknown argument {other}; usage: {USAGE}")),
        }
    }
    if (sheet && shots) || (out.is_some() && !shots) {
        return Err(format!("usage: {USAGE}"));
    }
    if only.is_empty() {
        only = PLATFORMS.to_vec();
    }
    if shots {
        let dir = root.join(out.map_or("target/lamplighter", |o| o));
        return pictures(root, &only, &dir);
    }
    let blender =
        blender.ok_or("Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*)")?;
    if sheet {
        let done = script(&blender, root, "lamplighter_sheet.py", &[]).output();
        said(done, "LAMPLIGHTER_SHEET ")?;
        // Nothing is modeled on views that disagree: the check names the wrong one.
        let mut checked = script(
            &blender,
            root,
            "ref_tools.py",
            &["--check", "art/lamplighter/sheet.json"],
        );
        said(checked.output(), "TRINO_REF_CHECK ")?;
        println!("[lamplighter] art/lamplighter/sheet.png and sheet.json written; the views agree");
        return Ok(());
    }
    // One Blender per target: each builds its own file and none waits.
    let running: Vec<_> = only
        .iter()
        .map(|p| {
            let child = script(&blender, root, "lamplighter.py", &[p])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn();
            (*p, child)
        })
        .collect();
    let mut failed = Vec::new();
    for (p, child) in running {
        match said(child.and_then(|c| c.wait_with_output()), "LAMPLIGHTER ") {
            Ok(line) => println!("[lamplighter] {p}: {line}"),
            Err(e) => failed.push(format!("{p}: {e}")),
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("\n"))
    }
}

fn script(blender: &Path, root: &Path, file: &str, args: &[&str]) -> Command {
    let mut c = Command::new(blender);
    c.args(["--background", "--factory-startup"])
        .args(["--python-exit-code", "3", "--python"])
        .arg(root.join("tools/blender").join(file))
        .arg("--")
        .args(args)
        .current_dir(root);
    c
}

/// The script's report line, or everything it printed.
fn said(done: std::io::Result<Output>, tag: &str) -> Result<String, String> {
    let done = done.map_err(|e| format!("Blender did not run: {e}"))?;
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    match text.lines().rev().find_map(|l| l.strip_prefix(tag)) {
        Some(line) if done.status.success() => Ok(line.to_string()),
        _ => Err(format!(
            "{}\n{text}\n{}",
            done.status,
            String::from_utf8_lossy(&done.stderr)
        )),
    }
}

/// Every camera on every look. The first picture of a platform bakes what the
/// others read, so it goes alone; the rest run a few at a time.
fn pictures(root: &Path, only: &[&str], dir: &Path) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let shot = |platform: &str, camera: &str| -> Result<(), String> {
        let out = dir.join(format!("{platform}_{camera}.png"));
        let done = Command::new(&me)
            .args(["scene", "shot", "scenes/lamplighter.scene.ron"])
            .args(["--camera", &format!("cam_{camera}")])
            .args(["--platform", platform, "--out"])
            .arg(&out)
            .current_dir(root)
            .output()
            .map_err(|e| e.to_string())?;
        if !done.status.success() {
            let why = String::from_utf8_lossy(&done.stderr);
            return Err(format!("{platform} {camera}: {why}"));
        }
        println!("[lamplighter] {}", out.display());
        Ok(())
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    shot(only[0], CAMERAS[0])?;
    let left: Vec<(&str, &str)> = only
        .iter()
        .flat_map(|p| CAMERAS.iter().map(move |c| (*p, *c)))
        .skip(1)
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while let Some((p, c)) =
                    left.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    if let Err(e) = shot(p, c) {
                        failed.lock().unwrap().push(e);
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("\n"))
    }
}
