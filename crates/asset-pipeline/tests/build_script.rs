//! `build.rs` itself, compiled and run as cargo does, with the folders and
//! the environment of the build it is told about: what it makes of the lock
//! file (`src/record/lock.rs` has the reading of one).
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The script, compiled once.
fn script() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "pipeline-build-script{}",
            std::env::consts::EXE_SUFFIX
        ));
        let done = Command::new(rustc())
            .args(["--edition", "2024", "--crate-name", "build_script", "-o"])
            .arg(&exe)
            .arg(here().join("build.rs"))
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{errors}");
        exe
    })
}

fn rustc() -> String {
    std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into())
}

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A project whose lock file names the engine's libraries.
struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Project {
        let p = Project(tempfile::tempdir().unwrap());
        std::fs::create_dir_all(p.out()).unwrap();
        p.lock(&engines_lock());
        p
    }

    fn out(&self) -> PathBuf {
        self.0.path().join("target/debug/build/pipeline/out")
    }

    fn lock(&self, text: &str) {
        std::fs::write(self.0.path().join("Cargo.lock"), text).unwrap();
    }

    /// What the script tells the crate, in a build with `env` set besides.
    fn build(&self, env: &[(&str, &Path)]) -> Told {
        let mut run = Command::new(script());
        for key in [
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            "CARGO_BUILD_BUILD_DIR",
        ] {
            run.env_remove(key);
        }
        let done = run
            .current_dir(here())
            .env("CARGO_MANIFEST_DIR", here())
            .env("OUT_DIR", self.out())
            .env("RUSTC", rustc())
            .env("TARGET", "x86_64-unknown-linux-gnu")
            .env("OPT_LEVEL", "0")
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{errors}");
        let text = String::from_utf8(done.stdout).unwrap();
        let told = |what: &str| {
            let key = format!("cargo:rustc-env=TRINO_PIPELINE_{what}=");
            let line = text.lines().find_map(|l| l.strip_prefix(&key));
            line.unwrap_or_else(|| panic!("{what}: {text}")).to_string()
        };
        assert!(!told("COMPILER").is_empty());
        Told {
            sources: told("SOURCES"),
            libraries: told("LIBRARIES"),
            names: told("LIBRARY_NAMES"),
            lock: told("LOCK"),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Told {
    sources: String,
    libraries: String,
    names: String,
    lock: String,
}

impl Told {
    /// The record goes by the program itself.
    fn unknown(&self) -> bool {
        self.sources.is_empty()
    }
}

fn engines_lock() -> String {
    let text = std::fs::read_to_string(here().join("../../Cargo.lock")).unwrap();
    text.replace("\r\n", "\n")
}

/// `lock` with `[patch.crates-io] <name> = { path = ".." }`: cargo then
/// writes neither where the library is from nor a checksum.
fn patched(lock: &str, name: &str) -> String {
    let start = lock.find(&format!("name = \"{name}\"\n")).unwrap();
    let len = lock[start..].find("\n\n").unwrap();
    let kept: Vec<&str> = lock[start..start + len]
        .lines()
        .filter(|l| !l.starts_with("source") && !l.starts_with("checksum"))
        .collect();
    let out = format!(
        "{}{}{}",
        &lock[..start],
        kept.join("\n"),
        &lock[start + len..]
    );
    assert_ne!(out, lock);
    out
}

#[test]
fn a_build_beside_its_lock_file_goes_by_it() {
    let p = Project::new();
    let told = p.build(&[]);
    assert!(!told.unknown() && !told.libraries.is_empty(), "{told:?}");
    assert_eq!(Path::new(&told.lock), p.0.path().join("Cargo.lock"));
    // The libraries of the bake, and those below them.
    let names: Vec<&str> = told.names.split(' ').collect();
    assert!(names.contains(&"hound") && names.contains(&"flate2"));
    assert!(!names.contains(&"cpal"), "{names:?}");
    // Another version of a library the bake uses.
    let lock = engines_lock();
    let at = lock.find("name = \"hound\"\nversion = \"").unwrap();
    let other = format!(
        "{}{}",
        &lock[..at],
        lock[at..].replacen("\"\nsource", "9\"\nsource", 1)
    );
    p.lock(&other);
    let newer = p.build(&[]);
    assert!(!newer.unknown(), "{newer:?}");
    assert_ne!(newer.libraries, told.libraries);
    assert_eq!(newer.sources, told.sources);
}

#[test]
fn a_target_folder_moved_by_the_environment_leaves_the_lock_unknown() {
    let p = Project::new();
    for key in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
    ] {
        // Into the target folder of a project with a lock file: another's.
        let told = p.build(&[(key, &p.0.path().join("target"))]);
        assert!(
            told.unknown() && told.libraries.is_empty(),
            "{key}: {told:?}"
        );
    }
}

#[test]
fn a_library_in_a_folder_is_not_known_by_its_lock() {
    let p = Project::new();
    p.lock(&patched(&engines_lock(), "hound"));
    let told = p.build(&[]);
    assert!(told.unknown(), "{told:?}");
    // One the bake doesn't use changes nothing.
    p.lock(&patched(&engines_lock(), "cpal"));
    assert!(!p.build(&[]).unknown());
}

#[test]
fn a_build_with_no_lock_file_beside_it_is_not_known() {
    let p = Project::new();
    std::fs::remove_file(p.0.path().join("Cargo.lock")).unwrap();
    let told = p.build(&[]);
    assert!(told.unknown() && told.lock.is_empty(), "{told:?}");
}

#[test]
fn a_packaged_build_omits_the_lock_file_path() {
    let p = Project::new();
    let dev = p.build(&[]);
    assert!(!dev.lock.is_empty(), "dev build should record Cargo.lock");
    let pkg = p.build(&[("TRINO_PACKAGED", Path::new("1"))]);
    assert!(
        pkg.lock.is_empty(),
        "packaged build leaked Cargo.lock path: {}",
        pkg.lock
    );
}
