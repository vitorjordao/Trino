//! `cargo xtask blender old-street [--only a,b] [--layout] [--paint]`: the reference street of the
//! environment art epic (issue #361, `docs/OLD_STREET.md`), from its scripts.
//!
//! - with no flag, `tools/blender/old_street.py` rebuilds every model under
//!   `assets/shared/models/old_street/`: the kit's parts, the ground, the consoles'
//!   light copies. Two runs write the same bytes;
//! - `--only wall_a,street_ground` rebuilds those (`--only none`: no model);
//! - `--layout` also writes the prefabs, the materials and the scene again from the
//!   tables of `old_street_layout.py`, over whatever was edited in them by hand;
//! - `--paint` also paints the leaves and the consoles' walls (`old_street_paint.py`).
//!
//! Its pictures and numbers: `cargo test -p xtask --test old_street_shots -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub const USAGE: &str = "cargo xtask blender old-street [--only a,b] [--layout] [--paint]";

pub fn run(root: &Path, blender: Option<PathBuf>, rest: &[&str]) -> ExitCode {
    match work(root, blender, rest) {
        Ok(line) => {
            println!("[old-street] {line}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("[old-street] {e}");
            ExitCode::FAILURE
        }
    }
}

fn work(root: &Path, blender: Option<PathBuf>, rest: &[&str]) -> Result<String, String> {
    let mut args = rest.iter();
    while let Some(a) = args.next() {
        match *a {
            "--layout" | "--paint" => {}
            "--only" => {
                args.next().ok_or("--only needs names: wall_a,roof_a")?;
            }
            other => return Err(format!("unknown argument {other}; usage: {USAGE}")),
        }
    }
    let blender =
        blender.ok_or("Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*)")?;
    let done = Command::new(blender)
        .args(["--background", "--factory-startup"])
        .args(["--python-exit-code", "3", "--python"])
        .arg(root.join("tools/blender/old_street.py"))
        .arg("--")
        .args(rest)
        .current_dir(root)
        .output()
        .map_err(|e| format!("Blender did not run: {e}"))?;
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    match text
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("OLD_STREET "))
    {
        Some(line) if done.status.success() => Ok(line.to_string()),
        _ => Err(format!(
            "{}\n{text}\n{}",
            done.status,
            String::from_utf8_lossy(&done.stderr)
        )),
    }
}
