//! `cargo xtask curve <check|export>` — keyframe curves as text
//! (`trino_scene::curve`, issue #183).
//!
//! - `curve check <file.curve.ron>..` parses each file and resolves its keys.
//! - `curve export <in.curve.ron> <out.rs> [--name NAME]` writes the curve as
//!   `const` Rust (`<NAME>_KEYS` and `<NAME>`, `NAME` defaulting to the file
//!   name in `UPPER_SNAKE_CASE`) for `trino_core::curve::Curve`: no parser on
//!   any target, the same bits everywhere.

use std::path::Path;
use std::process::ExitCode;

use trino_scene::curve::{CurveDef, const_name};

const USAGE: &str = "xtask: usage:
  cargo xtask curve check <file.curve.ron>..
  cargo xtask curve export <in.curve.ron> <out.rs> [--name NAME]";

pub fn run(args: &[&str]) -> ExitCode {
    match args {
        ["check", files @ ..] if !files.is_empty() => check(files),
        ["export", input, output] => export(input, output, None),
        ["export", input, output, "--name", name] => export(input, output, Some(name)),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn check(files: &[&str]) -> ExitCode {
    let mut failed = false;
    for f in files {
        let loaded = CurveDef::load(Path::new(f))
            .and_then(|d| d.keys().map(|k| (d, k)).map_err(|e| format!("{f}: {e}")));
        match loaded {
            Ok((d, keys)) => {
                let (a, b) = (keys[0].time, keys[keys.len() - 1].time);
                println!(
                    "ok  {f}: {} key(s) over {a}..{b}, before {:?}, after {:?}",
                    keys.len(),
                    d.pre,
                    d.post
                );
            }
            Err(e) => {
                eprintln!("error: {e}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn export(input: &str, output: &str, name: Option<&str>) -> ExitCode {
    let src = Path::new(input);
    let name = match name.map(str::to_string).or_else(|| const_name(src)) {
        Some(n) => n,
        None => {
            eprintln!("error: {input} is not a `<name>.curve.ron` file; give --name");
            return ExitCode::FAILURE;
        }
    };
    let file = src.file_name().and_then(|n| n.to_str()).unwrap_or(input);
    let code = CurveDef::load(src)
        .and_then(|d| d.to_rust(&name, file).map_err(|e| format!("{input}: {e}")));
    match code.and_then(|c| std::fs::write(output, c).map_err(|e| format!("{output}: {e}"))) {
        Ok(()) => {
            println!("wrote {output} ({name})");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
