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
//! `cargo xtask blender old-town [--only a,b] [--no-render]` — build the parts
//! of `kits/old_town.kit.ron` (`tools/blender/old_town_kit.py`, issue #370)
//! into `assets/shared/models/old_town/`.
//!
//! `cargo xtask blender lamplighter [pc] [3ds] [n64] [--sheet | --shots]` — the
//! reference character (issue #387): its models, its sheet or every picture of
//! its page (`lamplighter.rs`).
//!
//! `cargo xtask blender old-street [--only a,b] [--layout] [--paint]` — the reference
//! street (issue #361): its kit, its ground and, when asked, its prefabs and
//! scene (`old_street.rs`).
//!
//! `cargo xtask blender arch-smoke [--no-render] [--json]` — the building
//! helpers (issue #371) on a small house, twice (`arch_smoke.rs`).
//!
//! `cargo xtask blender smoke [--no-render]` — run the toolkit's smoke scripts
//! headless and print one report: `smoke_test.py` builds a static prop and a
//! rigid-part character, exports them and gates them with the engine's own bake
//! (see the `blender-asset` skill), `smoke_measure.py` holds the measures to
//! known sizes, `smoke_topo.py` the topology check to fixtures of one defect
//! each, `smoke_pictures.py` the numbers on the QA pictures to their pixels,
//! `smoke_body.py` every build of the base body to that check, `smoke_ref.py`
//! the model sheet tools to a sheet with known answers, `smoke_bend.py` holds
//! `bend_quads` to known angles, `smoke_mesh.py` repairs a damaged file
//! until `model intake` calls it ready, `smoke_trim.py` maps faces onto a trim
//! layout and holds `model inspect` to them, and `smoke_arch.py` holds the
//! building helpers to planted defects. Skips cleanly (exit 0) when Blender is
//! absent, so it is safe in any checklist.
//!
//! Blender is found via `$TRINO_BLENDER`, then `blender` on PATH, then the
//! portable installs under `~/.local/opt/blender*/`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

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
        ["arch-smoke", rest @ ..] => crate::arch_smoke::run(root, find_blender(), rest),
        ["castle64", rest @ ..] => castle64(root, rest),
        ["solid-eleven", rest @ ..] => solid_eleven(root, rest),
        ["old-town", rest @ ..] => models_script(
            root,
            rest,
            "old-town",
            "old_town_kit.py",
            "blender_old_town",
        ),
        ["lamplighter", rest @ ..] => crate::lamplighter::run(root, find_blender(), rest),
        ["old-street", rest @ ..] => crate::old_street::run(root, find_blender(), rest),
        _ => {
            eprintln!(
                "xtask: usage: cargo xtask blender smoke [--no-render] | arch-smoke [--no-render] [--json] | castle64|solid-eleven|old-town [--only a,b] [--no-render] | lamplighter [pc] [3ds] [n64] [--sheet | --shots] | old-street [--only a,b] [--layout] [--paint]"
            );
            ExitCode::FAILURE
        }
    }
}

const SMOKE_SCRIPTS: &[&str] = &[
    "smoke_test.py",
    "smoke_measure.py",
    "smoke_topo.py",
    "smoke_pictures.py",
    "smoke_body.py",
    "smoke_ref.py",
    "smoke_bend.py",
    "smoke_mesh.py",
    "smoke_trim.py",
    "smoke_arch.py",
    "smoke_ground.py",
];

const ART_TEST_CASES: &[&str] = &["body", "hair", "cloth", "face"];

fn smoke(root: &Path, rest: &[&str]) -> ExitCode {
    let Some(blender) = find_blender() else {
        println!(
            "[blender] Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*) — skipped"
        );
        return ExitCode::SUCCESS;
    };
    let out = root.join("target/blender_smoke");
    println!("[blender] {} -> {}", blender.display(), out.display());
    let mut blender_version = String::from("?");
    let mut all_ok = true;
    let mut failed = Vec::new();
    // Each script is a Blender of its own on files of its own: they run side by side.
    let children: Vec<_> = SMOKE_SCRIPTS
        .iter()
        .map(|script| {
            let child = Command::new(&blender)
                .args(["--background", "--factory-startup", "--python"])
                .arg(root.join("tools/blender").join(script))
                .arg("--")
                // The building helpers' files keep to a folder of their own.
                .arg(if *script == "smoke_arch.py" {
                    out.join("arch")
                } else {
                    out.clone()
                })
                .args(rest)
                .current_dir(root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            (script, child)
        })
        .collect();
    let art_children: Vec<_> = ART_TEST_CASES
        .iter()
        .map(|case| {
            let child = Command::new(&blender)
                .args(["--background", "--factory-startup", "--python"])
                .arg(root.join("tools/blender/test_art_tools.py"))
                .arg("--")
                .arg(case)
                .current_dir(root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            (case, child)
        })
        .collect();
    let (runs, art_runs): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
        let waits: Vec<_> = children
            .into_iter()
            .map(|(script, child)| {
                (
                    script,
                    scope.spawn(move || child.and_then(|c| c.wait_with_output())),
                )
            })
            .collect();
        let art_waits: Vec<_> = art_children
            .into_iter()
            .map(|(case, child)| {
                (
                    case,
                    scope.spawn(move || child.and_then(|c| c.wait_with_output())),
                )
            })
            .collect();
        (
            waits
                .into_iter()
                .map(|(script, wait)| (script, wait.join().expect("waiting for Blender")))
                .collect(),
            art_waits
                .into_iter()
                .map(|(case, wait)| (case, wait.join().expect("waiting for Blender")))
                .collect(),
        )
    });
    for (script, output) in runs {
        let output = match output {
            Ok(o) => o,
            Err(e) => {
                eprintln!(
                    "[blender] failed to run {} ({script}): {e}",
                    blender.display()
                );
                return ExitCode::FAILURE;
            }
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let Some(line) = stdout
            .lines()
            .find_map(|l| l.strip_prefix("TRINO_BLENDER_SMOKE "))
        else {
            eprintln!(
                "[blender] {script}: no report — Blender output:\n{}\n{}",
                stdout,
                String::from_utf8_lossy(&output.stderr)
            );
            return ExitCode::FAILURE;
        };
        let report: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[blender] {script}: bad report ({e}): {line}");
                return ExitCode::FAILURE;
            }
        };
        if let Some(v) = report["blender"].as_str() {
            blender_version = v.to_string();
        }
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
        if report["ok"].as_bool() != Some(true) {
            all_ok = false;
            if let Some(arr) = report["failed"].as_array() {
                for f in arr {
                    if let Some(s) = f.as_str() {
                        failed.push(format!("{script}:{s}"));
                    }
                }
            }
            if let Some(e) = report["error"].as_str() {
                eprintln!("[blender] {script} error:\n{e}");
            }
        }
    }
    for (case, output) in art_runs {
        let output = match output {
            Ok(o) => o,
            Err(e) => {
                eprintln!(
                    "[blender] failed to run {} (test_art_tools.py {case}): {e}",
                    blender.display()
                );
                return ExitCode::FAILURE;
            }
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let prefix = format!("ART_TEST {case} ");
        let Some(line) = stdout.lines().find(|l| l.starts_with(&prefix)) else {
            eprintln!(
                "[blender] test_art_tools.py {case}: no report — Blender output:\n{}\n{}",
                stdout,
                String::from_utf8_lossy(&output.stderr)
            );
            return ExitCode::FAILURE;
        };
        let ok = line.starts_with(&format!("ART_TEST {case} ok")) && output.status.success();
        let rest = line.strip_prefix(&prefix).unwrap_or(line);
        let mark = if ok { "ok  " } else { "FAIL" };
        println!("[blender] {mark} art_{case}: {rest}");
        if !ok {
            all_ok = false;
            failed.push(format!("test_art_tools.py:{case}"));
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                eprintln!("[blender] test_art_tools.py {case} stderr:\n{stderr}");
            }
        }
    }
    if all_ok {
        println!(
            "[blender] PASS (Blender {blender_version}) — renders in {}",
            out.display()
        );
        ExitCode::SUCCESS
    } else {
        eprintln!("[blender] FAIL: {failed:?}");
        ExitCode::FAILURE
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
