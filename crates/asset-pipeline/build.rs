//! The pipeline's own version, for the bake record (`src/record.rs`): a hash
//! of the sources a bake's bytes come from (this crate, the core and the
//! scene formats), as `TRINO_PIPELINE_SOURCES`. An engine with one line
//! changed there never reuses an older engine's bake. The versions of the
//! external crates are the record's to add (`record::tool_version`).
//!
//! Empty when a source folder is not where the engine's repository has it
//! (a vendored copy): the record then goes by the running program itself.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let mut files = Vec::new();
    let mut whole = true;
    for krate in ["asset-pipeline", "core", "scene"] {
        let dir = here.join("..").join(krate);
        let src = dir.join("src");
        println!("cargo:rerun-if-changed={}", src.display());
        whole &= walk(&src, &format!("{krate}/src"), &mut files);
    }
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for (name, path) in &files {
        match std::fs::read(path) {
            Ok(bytes) => {
                eat(name.as_bytes());
                eat(&(bytes.len() as u64).to_le_bytes());
                eat(&bytes);
            }
            Err(_) => whole = false,
        }
    }
    let version = if whole {
        format!("{h:016x}")
    } else {
        String::new()
    };
    println!("cargo:rustc-env=TRINO_PIPELINE_SOURCES={version}");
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
