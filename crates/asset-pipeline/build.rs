//! The pipeline's own version, for the bake record (`src/record.rs`):
//! - `TRINO_PIPELINE_SOURCES`: a hash of the sources a bake's bytes come
//!   from (this crate, the core and the scene formats). An engine with one
//!   line changed there never reuses an older engine's bake. Empty when
//!   something the bytes come from can't be named: a source folder is not
//!   where the engine's repository has it (a vendored copy), a library is a
//!   folder (a `[patch]`), or the build's `Cargo.lock` is not known (the
//!   target folder was moved). The record then goes by the running program
//!   itself.
//! - `TRINO_PIPELINE_LIBRARIES`: a hash of the libraries this build links,
//!   by the `Cargo.lock` of the workspace being built (`src/record/lock.rs`).
//! - `TRINO_PIPELINE_LIBRARY_NAMES`: their names, a space between two.
//! - `TRINO_PIPELINE_LOCK`: that file, for the program to check that it is
//!   its own workspace's (`src/record/program.rs`).
//! - `TRINO_PIPELINE_COMPILER`: the compiler, the target and the
//!   optimization level.

use std::path::{Path, PathBuf};

#[path = "src/record/lock.rs"]
#[allow(dead_code)] // The crate uses the rest of it.
mod lock;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let here = PathBuf::from(var("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    let mut whole = true;
    let mut required = Vec::new();
    for krate in ["asset-pipeline", "core", "scene"] {
        let dir = here.join("..").join(krate);
        let src = dir.join("src");
        println!("cargo:rerun-if-changed={}", src.display());
        whole &= walk(&src, &format!("{krate}/src"), &mut files);
        let manifest = dir.join("Cargo.toml");
        println!("cargo:rerun-if-changed={}", manifest.display());
        match std::fs::read_to_string(&manifest) {
            Ok(text) => required.extend(lock::required(&text)),
            Err(_) => whole = false,
        }
    }
    files.sort();
    let mut h = Fnv::new();
    for (name, path) in &files {
        match std::fs::read(path) {
            Ok(bytes) => {
                h.eat(name.as_bytes());
                h.eat(&bytes);
            }
            Err(_) => whole = false,
        }
    }
    let mut redirected = false;
    for key in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        redirected |= std::env::var_os(key).is_some();
    }
    let lock = lock::of_build(Path::new(&var("OUT_DIR")), redirected);
    let libraries = lock.as_ref().and_then(|path| {
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(path).ok()?;
        lock::libraries(&text, &required)
    });
    // What a library does is part of the bytes too: with no lock file to
    // go by, or one that can't name a library's content, nothing is known.
    whole &= libraries.is_some();
    emit("SOURCES", whole.then(|| h.text()));
    emit(
        "LIBRARY_NAMES",
        libraries.as_ref().map(|l| {
            let names: Vec<&str> = l.lines().filter_map(|l| l.split(' ').next()).collect();
            names.join(" ")
        }),
    );
    emit(
        "LIBRARIES",
        libraries.map(|l| {
            let mut h = Fnv::new();
            h.eat(l.as_bytes());
            h.text()
        }),
    );

    println!("cargo:rerun-if-env-changed=TRINO_PACKAGED");
    let packaged = std::env::var_os("TRINO_PACKAGED").is_some();

    emit(
        "LOCK",
        (!packaged)
            .then(|| lock.map(|path| path.display().to_string()))
            .flatten(),
    );

    let rustc = std::process::Command::new(var("RUSTC")).arg("-vV").output();
    let mut h = Fnv::new();
    h.eat(&rustc.map(|o| o.stdout).unwrap_or_default());
    h.eat(var("TARGET").as_bytes());
    h.eat(var("OPT_LEVEL").as_bytes());
    emit("COMPILER", Some(h.text()));
}

fn var(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("{key} is set by cargo"))
}

fn emit(what: &str, version: Option<String>) {
    let version = version.unwrap_or_default();
    println!("cargo:rustc-env=TRINO_PIPELINE_{what}={version}");
}

/// FNV-1a over pieces with their lengths.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn eat(&mut self, bytes: &[u8]) {
        for &b in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn text(&self) -> String {
        format!("{:016x}", self.0)
    }
}

/// Every file under `dir` as (name, path); false when it can't be listed.
fn walk(dir: &Path, name: &str, out: &mut Vec<(String, PathBuf)>) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut whole = true;
    for e in entries {
        let Ok(e) = e else { return false };
        let child = format!("{name}/{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            whole &= walk(&e.path(), &child, out);
        } else {
            out.push((child, e.path()));
        }
    }
    whole
}
