//! The build step of an install or an update.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::git::exec;

/// What builds the editor in the managed checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    /// `<cargo> build --release -p trino-editor`, with the cargo binary's
    /// folder first on `PATH` (so rustup's proxies find their siblings).
    Cargo { cargo: PathBuf },
    /// An arbitrary command run in the checkout (tests).
    Command(Vec<String>),
    /// No build (`--no-build`).
    Skip,
}

/// Lines of build output an error keeps.
const TAIL: usize = 20;

/// Run `build` in `engine`, every output line (stdout and stderr) going to
/// `progress`. No timeout: a first build takes many minutes. An error carries
/// the last lines of the output.
pub(crate) fn run(
    engine: &Path,
    build: &Build,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let mut cmd = match build {
        Build::Skip => {
            progress("skipping the build");
            return Ok(());
        }
        Build::Cargo { cargo } => {
            let mut c = Command::new(cargo);
            c.args(["build", "--release", "-p", "trino-editor"]);
            if let Some(dir) = cargo.parent().filter(|d| !d.as_os_str().is_empty()) {
                let mut paths = vec![dir.to_path_buf()];
                if let Some(old) = std::env::var_os("PATH") {
                    paths.extend(std::env::split_paths(&old));
                }
                if let Ok(joined) = std::env::join_paths(paths) {
                    c.env("PATH", joined);
                }
            }
            c
        }
        Build::Command(argv) => {
            let Some((prog, rest)) = argv.split_first() else {
                return Err("the build command is empty".into());
            };
            let mut c = Command::new(prog);
            c.args(rest);
            c
        }
    };
    cmd.current_dir(engine);
    let parked = park_running_binary(engine);
    let label = match build {
        Build::Cargo { cargo } => format!("{} build --release -p trino-editor", cargo.display()),
        Build::Command(argv) => argv.join(" "),
        Build::Skip => String::new(),
    };
    progress(&format!("building: {label}"));
    let mut tail: Vec<String> = Vec::new();
    let status = exec(&mut cmd, &label, None, false, &mut |_, line| {
        if tail.len() == TAIL {
            tail.remove(0);
        }
        tail.push(line.to_string());
        progress(line);
    });
    match status {
        Ok(s) if s.success() => Ok(()),
        other => {
            // The build that never started, or failed: the editor that was
            // there comes back (over whatever a failed link left).
            if let Some((old, binary)) = parked {
                let _ = std::fs::remove_file(&binary);
                let _ = std::fs::rename(old, binary);
            }
            let status = other?;
            Err(format!(
                "the build failed ({status}); last lines:\n{}",
                tail.join("\n")
            ))
        }
    }
}

/// Windows refuses to write over a running program, and the editor that
/// asked for the update is the program the build links. It can be renamed
/// while it runs, so the old binary steps aside (`trino-editor.old.exe`) and
/// the build writes a new file; a failed build puts it back. Nothing to do
/// on the other systems, where a running binary can be replaced.
fn park_running_binary(engine: &Path) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(windows) {
        return None;
    }
    let release = engine.join("target").join("release");
    let binary = release.join("trino-editor.exe");
    let old = release.join("trino-editor.old.exe");
    if !binary.is_file() {
        return None;
    }
    // (The one a previous update left; it is free once that editor closed.)
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&binary, &old).ok().map(|()| (old, binary))
}
