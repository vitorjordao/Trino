//! `cargo xtask unity check-export <dir>` (issue #172): validates a Unity
//! export against `docs/unity/EXPORT_FORMAT.md` §12.2.
//!
//! The export is written by the Unity package in `tools/unity/exporter/`;
//! the reader and every check are in the `trino-unity` crate, which the
//! importer (#173) shares.

use std::path::PathBuf;
use std::process::ExitCode;

use trino_unity::{Options, check};

const USAGE: &str = "\
usage: cargo xtask unity import <export-dir> [--project <dir>] [--rules <f.ron>] [--strict]
       cargo xtask unity check-export <dir> [--against <other-dir>] [--json]
  validates a Unity export (docs/unity/EXPORT_FORMAT.md): manifest, canonical
  JSON, ids, transforms, references, prefab instances, binaries, meshes,
  animation, images; --against compares two exports byte for byte";

pub fn run(rest: &[&str]) -> ExitCode {
    if rest.first() == Some(&"import") {
        return crate::unity_import::run(rest);
    }
    let json = rest.contains(&"--json");
    let mut against = None;
    let mut positional = Vec::new();
    let mut args = rest.iter().skip(1);
    while let Some(arg) = args.next() {
        match *arg {
            "--json" => {}
            "--against" => match args.next() {
                Some(dir) => against = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("xtask unity: --against needs a folder\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            flag if flag.starts_with("--") => {
                eprintln!("xtask unity: unknown option {flag}\n{USAGE}");
                return ExitCode::FAILURE;
            }
            dir => positional.push(dir),
        }
    }
    let (Some("check-export"), [dir]) = (rest.first().copied(), positional.as_slice()) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let dir = PathBuf::from(dir);
    if !dir.is_dir() {
        eprintln!("xtask unity: {} is not a folder", dir.display());
        return ExitCode::FAILURE;
    }
    if let Some(other) = &against
        && !other.is_dir()
    {
        eprintln!("xtask unity: {} is not a folder", other.display());
        return ExitCode::FAILURE;
    }
    let report = check(&dir, &Options { against });
    if json {
        print!("{}", report.json());
    } else {
        print!("{}", report.text());
    }
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
