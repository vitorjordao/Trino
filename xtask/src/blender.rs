//! `cargo xtask blender castle64 [--only a,b] [--no-render]` — build
//! castle64's Blender-authored models (`tools/blender/castle64_models.py`):
//! writes the `.glb`s under `assets/shared/models/castle64/`, gates each with
//! the engine's bake against its triangle budget, QA renders in
//! `target/blender_castle64/`. Fails when Blender is absent.
//!
//! `cargo xtask blender solid-eleven [--only a,b] [--no-render]` — build Solid
//! Eleven's models (`tools/blender/solid_eleven_models.py`) into
//! `examples/solid-eleven/assets/{shared,pc}/models/`, gate each against its
//! triangle budget, QA renders in `target/blender_solid_eleven/`, and
//! regenerate the game's pose tables from `solid_eleven_anim.py`.
//!
//! `cargo xtask blender lamplighter --sheet` — draw the lamplighter's model
//! sheet (`tools/blender/lamplighter_sheet.py`) into `art/lamplighter/` and
//! check that its views agree (`ref_tools.py`'s `sheet_check`).
//!
//! `cargo xtask blender smoke [--no-render]` — run `SMOKE_SCRIPTS` headless:
//! `smoke_test.py` builds a static prop and a rigid-part character with the
//! toolkit, exports them and gates them with the engine's own bake (see the
//! `blender-asset` skill); `smoke_ref.py` holds the model sheet tools to a
//! sheet with known answers. Skips cleanly (exit 0) when Blender is absent, so
//! it is safe in any checklist.
//!
//! Blender is found via `$TRINO_BLENDER`, then `blender` on PATH, then the
//! portable installs under `~/.local/opt/blender*/`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn find_blender() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("TRINO_BLENDER") {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    let exe = if cfg!(windows) {
        "blender.exe"
    } else {
        "blender"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join(exe);
            if p.exists() {
                return Some(p);
            }
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let opt = home.join(".local/opt");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&opt)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("blender"))
        .flat_map(|e| {
            let base = e.path();
            let mut v = vec![base.join(exe)];
            if let Ok(sub) = std::fs::read_dir(&base) {
                v.extend(sub.flatten().map(|s| s.path().join(exe)));
            }
            v
        })
        .filter(|p| p.exists())
        .collect();
    found.sort();
    found.pop()
}

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    match args {
        ["smoke", rest @ ..] => smoke(root, rest),
        ["castle64", rest @ ..] => castle64(root, rest),
        ["solid-eleven", rest @ ..] => solid_eleven(root, rest),
        ["lamplighter", "--sheet"] => lamplighter_sheet(root),
        _ => {
            eprintln!(
                "xtask: usage: cargo xtask blender smoke [--no-render] | castle64|solid-eleven [--only a,b] [--no-render] | lamplighter --sheet"
            );
            ExitCode::FAILURE
        }
    }
}

const SMOKE_SCRIPTS: &[&str] = &["smoke_test.py", "smoke_ref.py"];

fn smoke(root: &Path, rest: &[&str]) -> ExitCode {
    let Some(blender) = find_blender() else {
        println!(
            "[blender] Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*) — skipped"
        );
        return ExitCode::SUCCESS;
    };
    let mut code = ExitCode::SUCCESS;
    for script in SMOKE_SCRIPTS {
        if !smoke_script(root, &blender, script, rest) {
            code = ExitCode::FAILURE;
        }
    }
    code
}

/// Run one smoke script and print the gates of its `TRINO_BLENDER_SMOKE` line.
fn smoke_script(root: &Path, blender: &Path, script: &str, rest: &[&str]) -> bool {
    let out = root.join("target/blender_smoke");
    println!(
        "[blender] {} {script} -> {}",
        blender.display(),
        out.display()
    );
    let output = Command::new(blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(root.join("tools/blender").join(script))
        .arg("--")
        .arg(&out)
        .args(rest)
        .current_dir(root)
        .output();
    let output = match output {
        Ok(o) => o,
        Err(e) => {
            eprintln!("[blender] failed to run {}: {e}", blender.display());
            return false;
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(line) = stdout
        .lines()
        .find_map(|l| l.strip_prefix("TRINO_BLENDER_SMOKE "))
    else {
        eprintln!(
            "[blender] no report — Blender output:\n{}\n{}",
            stdout,
            String::from_utf8_lossy(&output.stderr)
        );
        return false;
    };
    let report: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[blender] bad report ({e}): {line}");
            return false;
        }
    };
    if let Some(gates) = report["gates"].as_object() {
        for (name, g) in gates {
            let mark = if g["ok"].as_bool() == Some(true) {
                "ok  "
            } else {
                "FAIL"
            };
            println!("[blender] {mark} {name}: {}", g["detail"]);
        }
    }
    if report["ok"].as_bool() == Some(true) {
        println!(
            "[blender] PASS (Blender {}) — renders in {}",
            report["blender"].as_str().unwrap_or("?"),
            out.display()
        );
        true
    } else {
        eprintln!("[blender] FAIL: {}", report["failed"]);
        if let Some(e) = report["error"].as_str() {
            eprintln!("{e}");
        }
        false
    }
}

fn castle64(root: &Path, rest: &[&str]) -> ExitCode {
    models_script(
        root,
        rest,
        "castle64",
        "castle64_models.py",
        "blender_castle64",
    )
}

/// Solid Eleven's models (`tools/blender/solid_eleven_models.py`): pitch
/// tiles, stadium, goal, ball, player parts (console + PC), markers and the
/// animated rig; the script also regenerates the game's pose tables
/// (`examples/solid-eleven/src/render/clips_gen.rs`).
fn solid_eleven(root: &Path, rest: &[&str]) -> ExitCode {
    models_script(
        root,
        rest,
        "solid-eleven",
        "solid_eleven_models.py",
        "blender_solid_eleven",
    )
}

/// Draw the lamplighter's model sheet, then check that its views agree: a
/// sheet that disagrees with itself is found before anything is modeled on it.
fn lamplighter_sheet(root: &Path) -> ExitCode {
    let Some(blender) = find_blender() else {
        eprintln!("[blender] Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*)");
        return ExitCode::FAILURE;
    };
    let sheet = root.join("art/lamplighter/sheet.json");
    let check_args = [OsStr::new("--check"), sheet.as_os_str()];
    let checked = script_report(
        root,
        &blender,
        "lamplighter_sheet.py",
        &[],
        "LAMPLIGHTER_SHEET ",
    )
    .and_then(|_| {
        script_report(
            root,
            &blender,
            "ref_tools.py",
            &check_args,
            "TRINO_REF_CHECK ",
        )
    });
    let check = match checked {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[blender] {e}");
            return ExitCode::FAILURE;
        }
    };
    if check["ok"].as_bool() == Some(true) {
        println!("[blender] ok   {}: its views agree", sheet.display());
        return ExitCode::SUCCESS;
    }
    for f in check["findings"].as_array().into_iter().flatten() {
        eprintln!("[blender] FAIL {}", f.as_str().unwrap_or("?"));
    }
    ExitCode::FAILURE
}

/// Run a script of `tools/blender` headless and parse the JSON line it prints after `tag`.
fn script_report(
    root: &Path,
    blender: &Path,
    script: &str,
    args: &[&OsStr],
    tag: &str,
) -> Result<serde_json::Value, String> {
    let output = Command::new(blender)
        .args(["--background", "--factory-startup"])
        .args(["--python-exit-code", "1", "--python"])
        .arg(root.join("tools/blender").join(script))
        .arg("--")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("failed to run {}: {e}", blender.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().find_map(|l| l.strip_prefix(tag));
    line.and_then(|l| serde_json::from_str(l).ok())
        .ok_or_else(|| {
            let stderr = String::from_utf8_lossy(&output.stderr);
            format!("{script}: no report — Blender output:\n{stdout}\n{stderr}")
        })
}

/// Run a model-building Blender script and print its `TRINO_BLENDER_MODELS`
/// report: one line per model with its triangles against the budget.
fn models_script(root: &Path, rest: &[&str], label: &str, script: &str, qa: &str) -> ExitCode {
    let Some(blender) = find_blender() else {
        eprintln!("[blender] Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*)");
        return ExitCode::FAILURE;
    };
    println!("[blender] {} building {label} models", blender.display());
    let output = Command::new(&blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(root.join("tools/blender").join(script))
        .arg("--")
        .args(rest)
        .current_dir(root)
        .output();
    let output = match output {
        Ok(o) => o,
        Err(e) => {
            eprintln!("[blender] failed to run {}: {e}", blender.display());
            return ExitCode::FAILURE;
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(line) = stdout
        .lines()
        .find_map(|l| l.strip_prefix("TRINO_BLENDER_MODELS "))
    else {
        eprintln!(
            "[blender] no report — Blender output:\n{}\n{}",
            stdout,
            String::from_utf8_lossy(&output.stderr)
        );
        return ExitCode::FAILURE;
    };
    let report: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[blender] bad report ({e}): {line}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(models) = report["models"].as_object() {
        for (name, m) in models {
            let mark = if m["ok"].as_bool() == Some(true) {
                "ok  "
            } else {
                "FAIL"
            };
            match m["error"].as_str() {
                Some(e) => println!("[blender] {mark} {name}: {e}"),
                None => println!(
                    "[blender] {mark} {name}: {} tris (budget {})",
                    m["triangles"], m["budget"]
                ),
            }
        }
    }
    if report["ok"].as_bool() == Some(true) {
        println!(
            "[blender] {label} models written (Blender {}); QA renders in {}",
            report["blender"].as_str().unwrap_or("?"),
            root.join("target").join(qa).display()
        );
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
