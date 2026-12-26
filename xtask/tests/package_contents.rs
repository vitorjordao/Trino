//! Issue #283 acceptance tests:
//!
//! 1. Packaged PC executables and release `trino.wasm` modules carry none of
//!    the build machine's home, cargo, rustup, engine or project paths, even
//!    when paths contain spaces, while preserving `.cargo/config.toml`
//!    rustflags, keeping crate/file/line in panic messages, and leaving
//!    development `cargo build` caches completely untouched.
//! 2. Packaged PC and Web asset folders of the example project hold only the
//!    extensions that platform reads (no 3DS or N64 files), load and run
//!    without missing assets, and keep strict mode and `--profile demo`
//!    working.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::Command;

use trino_asset_pipeline::profile::{Profile, select};
use trino_asset_pipeline::{BakeOptions, Platform, bake_with_options};
use trino_core::{GroupId, LoadState, Platform as _, PlayersInput};
use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig, HeadlessError};

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn host_triple() -> String {
    let out = Command::new("rustc").arg("-vV").output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host:").map(|s| s.trim().to_string()))
        .expect("rustc -vV host")
}

fn has_wasm32_target() -> bool {
    Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == "wasm32-unknown-unknown")
        })
}

fn bindgen_version() -> String {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    let lock = std::fs::read_to_string(lock).unwrap();
    let at = lock.split("name = \"wasm-bindgen\"").nth(1).unwrap();
    at.split('"').nth(1).unwrap().to_string()
}

/// Real rustc + cargo compilation through `xtask package pc` and
/// `xtask build web --release` in a workspace whose path contains a space:
/// - `.cargo/config.toml` rustflags are preserved (enforced by compile_error!)
/// - neither the compiled PC binary nor the release `trino.wasm` contains
///   the user's home folder, the project folder or the engine folder
/// - a panic from the packaged PC binary still names the crate, file and line
/// - a second `cargo build` compiles zero crates.
#[test]
fn packaged_pc_binary_and_release_wasm_contain_no_build_paths_and_keep_panic_locations() {
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    // Space in the project directory path: would break plain `RUSTFLAGS`.
    // `external dep` sits outside the workspace so Cargo hands rustc its
    // absolute path (just like registry crates and an external engine checkout),
    // which would leak `$HOME` and the engine path into both binaries if
    // `--remap-path-prefix` were missing.
    let proj = base.path().join("my space game");
    let ext_dep = base.path().join("external dep");
    let write_at = |root: &Path, rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    let write = |rel: &str, text: &str| write_at(&proj, rel, text);

    let host = host_triple();
    write(
        ".cargo/config.toml",
        &format!(
            "[target.{host}]\nrustflags = [\"--cfg=trino_keep_pc_cfg\"]\n\
             [target.wasm32-unknown-unknown]\nrustflags = [\"--cfg=trino_keep_wasm_cfg\"]\n"
        ),
    );
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"pc\", \"web\"]\n",
    );
    write_at(
        &ext_dep,
        "Cargo.toml",
        "[package]\nname = \"sample-dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_at(
        &ext_dep,
        "src/lib.rs",
        "#[inline(never)]\npub fn boom() -> ! {\n    panic!(\"deliberate failure\");\n}\n",
    );
    write(
        "pc/Cargo.toml",
        "[package]\nname = \"sample-pc\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [[bin]]\nname = \"sample\"\npath = \"src/main.rs\"\n\
         [dependencies]\nsample-dep = { path = \"../../external dep\" }\n",
    );
    write(
        "pc/src/main.rs",
        "#[cfg(not(trino_keep_pc_cfg))]\ncompile_error!(\"PC .cargo/config.toml rustflags were lost\");\n\
         fn main() {\n\
             let _root = match option_env!(\"TRINO_PACKAGED\") {\n\
                 Some(_) => std::path::PathBuf::new(),\n\
                 None => std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"..\"),\n\
             };\n\
             if std::env::var_os(\"TRIGGER_PANIC\").is_some() {\n\
                 sample_dep::boom();\n\
             }\n\
             println!(\"ok\");\n\
         }\n",
    );
    write(
        "web/Cargo.toml",
        "[package]\nname = \"sample-web\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [lib]\ncrate-type = [\"cdylib\"]\n\
         [dependencies]\nsample-dep = { path = \"../../external dep\" }\n",
    );
    write(
        "web/src/lib.rs",
        "#[cfg(not(trino_keep_wasm_cfg))]\ncompile_error!(\"Web .cargo/config.toml rustflags were lost\");\n\
         #[no_mangle]\npub extern \"C\" fn trigger() -> ! {\n\
             sample_dep::boom();\n\
         }\n",
    );
    write(
        "trino.toml",
        "[project]\nname = \"sample\"\ntitle = \"Sample\"\nplatforms = [\"pc\", \"web\"]\n\
         [pc]\npackage = \"sample-pc\"\n\
         [web]\npackage = \"sample-web\"\n",
    );
    write("assets/manifest.toml", "version = 1\n");

    let run_dev_build = || {
        Command::new("cargo")
            .args(["build", "-p", "sample-pc"])
            .current_dir(&proj)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo build")
    };

    // 1. Initial dev build populates `target/debug`.
    let dev1 = run_dev_build();
    assert!(
        dev1.status.success(),
        "dev build 1 failed:\n{}",
        String::from_utf8_lossy(&dev1.stderr)
    );

    // 2. Real `package pc` compilation through xtask (even if mksquashfs is
    //    missing on Linux, cargo rustc + asset bake + audit all run first).
    let _pkg = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["package", "pc", "--project"])
        .arg(&proj)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("xtask package pc");
    let exe_name = if cfg!(windows) {
        "sample.exe"
    } else {
        "sample"
    };
    let exe = proj.join("target/dist").join(exe_name);
    assert!(
        exe.is_file(),
        "packaged binary was not produced at {}\nstderr:\n{}",
        exe.display(),
        String::from_utf8_lossy(&_pkg.stderr)
    );

    let engine_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap();
    let proj_canon = proj.canonicalize().unwrap();
    let forbidden: Vec<String> = [
        std::env::var("HOME").ok(),
        std::env::var("USERPROFILE").ok(),
        Some(proj.display().to_string()),
        Some(proj_canon.display().to_string()),
        Some(engine_root.display().to_string()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect();

    let exe_bytes = std::fs::read(&exe).unwrap();
    for needle in &forbidden {
        assert!(
            !contains_bytes(&exe_bytes, needle.as_bytes()),
            "packaged PC binary leaks build-machine path `{needle}`"
        );
    }

    // Panic message keeps crate/file/line and contains no build-machine path.
    let panic_run = Command::new(&exe)
        .env("TRIGGER_PANIC", "1")
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("run packaged binary");
    assert!(!panic_run.status.success());
    let stderr = String::from_utf8_lossy(&panic_run.stderr);
    let stderr_norm = stderr.replace('\\', "/");
    assert!(
        stderr_norm.contains("external dep/src/lib.rs:3"),
        "panic lost crate/file/line:\n{stderr}"
    );
    for needle in &forbidden {
        assert!(
            !stderr.contains(needle),
            "panic output leaks build-machine path `{needle}`:\n{stderr}"
        );
    }

    // 3. Real `build web --release` compilation through xtask (using a
    //    stand-in `wasm-bindgen` script that copies the real compiled `.wasm`
    //    to `trino_bg.wasm`, so this runs without installing wasm-bindgen-cli).
    let require_wasm = std::env::var_os("TRINO_REQUIRE_WASM32").is_some();
    if !has_wasm32_target() {
        assert!(
            !require_wasm,
            "TRINO_REQUIRE_WASM32 is set, but wasm32-unknown-unknown target is not installed"
        );
        eprintln!(
            "SKIPPED: release trino.wasm check (wasm32-unknown-unknown target is not installed; \
             CI's Web job runs it with TRINO_REQUIRE_WASM32=1)"
        );
    } else if !cfg!(unix) {
        assert!(
            !require_wasm,
            "TRINO_REQUIRE_WASM32 is set on non-Unix host"
        );
        eprintln!("SKIPPED: release trino.wasm fake-bindgen shim requires Unix shell");
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let bindgen = base.path().join("fake-wasm-bindgen");
            let script = format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = --version ]; then echo \"wasm-bindgen {}\"; exit 0; fi\n\
                 while [ $# -gt 0 ]; do [ \"$1\" = --out-dir ] && out=\"$2\"; last=\"$1\"; shift; done\n\
                 echo 'export default function(){{}}' > \"$out/trino.js\"\n\
                 cp \"$last\" \"$out/trino_bg.wasm\"\n",
                bindgen_version()
            );
            std::fs::write(&bindgen, script).unwrap();
            std::fs::set_permissions(&bindgen, std::fs::Permissions::from_mode(0o755)).unwrap();

            let web_out = proj.join("target/web-out");
            let web = Command::new(env!("CARGO_BIN_EXE_xtask"))
                .args(["build", "web", "--release", "--out"])
                .arg(&web_out)
                .arg("--project")
                .arg(&proj)
                .env("TRINO_WASM_BINDGEN", &bindgen)
                .env_remove("CARGO_TARGET_DIR")
                .env_remove("CARGO_ENCODED_RUSTFLAGS")
                .env_remove("RUSTFLAGS")
                .env_remove("TRINO_PROJECT")
                .output()
                .expect("xtask build web --release");
            assert!(
                web.status.success(),
                "build web --release failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&web.stdout),
                String::from_utf8_lossy(&web.stderr)
            );
            let wasm_bytes = std::fs::read(web_out.join("trino.wasm")).unwrap();
            for needle in &forbidden {
                assert!(
                    !contains_bytes(&wasm_bytes, needle.as_bytes()),
                    "release trino.wasm leaks build-machine path `{needle}`"
                );
            }
            assert!(
                contains_bytes(&wasm_bytes, b"external dep/src/lib.rs")
                    || contains_bytes(&wasm_bytes, br"external dep\src\lib.rs"),
                "release trino.wasm lost panic source file path"
            );
        }
    }

    // 4. Second dev `cargo build` must recompile NOTHING.
    let dev2 = run_dev_build();
    assert!(dev2.status.success());
    let dev2_err = String::from_utf8_lossy(&dev2.stderr);
    assert!(
        !dev2_err.contains("Compiling "),
        "dev build recompiled after packaging:\n{dev2_err}"
    );
}

/// An existing PC project whose `pc/src/main.rs` still calls
/// `env!("CARGO_MANIFEST_DIR")` fails `package pc` with the leaked path and
/// the one-line `trino_runner_pc::project_root!()` fix.
#[test]
fn existing_project_embedding_cargo_manifest_dir_is_caught_by_package_pc() {
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let proj = base.path().join("legacy-proj");
    let write = |rel: &str, text: &str| {
        let p = proj.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"pc\"]\n",
    );
    write(
        "pc/Cargo.toml",
        "[package]\nname = \"legacy-pc\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [[bin]]\nname = \"legacy\"\npath = \"src/main.rs\"\n",
    );
    // 1. Classic `pc/src/main.rs` calling `Path::new(env!("CARGO_MANIFEST_DIR")).join("..")`.
    write(
        "pc/src/main.rs",
        "fn main() {\n\
             let root = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"..\");\n\
             println!(\"{}\", root.display());\n\
         }\n",
    );
    write(
        "trino.toml",
        "[project]\nname = \"legacy\"\ntitle = \"Legacy\"\nplatforms = [\"pc\"]\n\
         [pc]\npackage = \"legacy-pc\"\n",
    );
    write("assets/manifest.toml", "version = 1\n");

    let run_pkg = || {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["package", "pc", "--project"])
            .arg(&proj)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTFLAGS")
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("xtask package pc")
    };

    let out = run_pkg();
    assert!(!out.status.success(), "leaking binary should have failed");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("still contains build-machine path(s)")
            && stderr.contains("trino_runner_pc::project_root!()"),
        "expected leak diagnostic with migration fix:\n{stderr}"
    );

    // 2. Compiled binary whose only occurrence of `env!("CARGO_MANIFEST_DIR")`
    //    is glued directly to adjacent ASCII text (as LLVM `.rodata` packs
    //    `&str` literals in larger binaries: `...CARGO/home/.../pc..called...`).
    write(
        "pc/src/main.rs",
        "fn main() {\n\
             let s = concat!(\"CARGO\", env!(\"CARGO_MANIFEST_DIR\"), \"..called\");\n\
             println!(\"{s}\");\n\
         }\n",
    );
    let out2 = run_pkg();
    assert!(
        !out2.status.success(),
        "glued CARGO_MANIFEST_DIR binary should have failed"
    );
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(
        stderr2.contains("still contains build-machine path(s)")
            && stderr2.contains("trino_runner_pc::project_root!()"),
        "expected leak diagnostic on glued binary:\n{stderr2}"
    );
}

/// Generated code in an external `CARGO_TARGET_DIR` (outside home and
/// project) and a symlinked project directory are both remapped so neither
/// the external target dir, the symlink path, nor the real target leaks.
#[test]
fn external_cargo_target_dir_and_symlinks_do_not_leak_into_packaged_binary() {
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let real_proj = base.path().join("real-target-proj");
    let ext_target = tempfile::tempdir().unwrap();
    let write = |rel: &str, text: &str| {
        let p = real_proj.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"pc\"]\n",
    );
    write(
        "pc/Cargo.toml",
        "[package]\nname = \"ext-pc\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [[bin]]\nname = \"ext\"\npath = \"src/main.rs\"\n",
    );
    // `build.rs` writes generated Rust code into `OUT_DIR` (under `ext_target`)
    // that panics, forcing rustc to embed `OUT_DIR/gen.rs` unless remapped.
    write(
        "pc/build.rs",
        "fn main() {\n\
             let out = std::path::PathBuf::from(std::env::var(\"OUT_DIR\").unwrap());\n\
             std::fs::write(out.join(\"gen.rs\"), \"#[inline(never)] pub fn gen_boom() -> ! { panic!(\\\"gen\\\"); }\").unwrap();\n\
         }\n",
    );
    write(
        "pc/src/main.rs",
        "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\
         fn main() { if std::env::var_os(\"BOOM\").is_some() { gen_boom(); } }\n",
    );
    write(
        "trino.toml",
        "[project]\nname = \"ext\"\ntitle = \"Ext\"\nplatforms = [\"pc\"]\n\
         [pc]\npackage = \"ext-pc\"\n",
    );
    write("assets/manifest.toml", "version = 1\n");

    #[cfg(unix)]
    let proj_arg = {
        let link = base.path().join("symlinked-proj");
        std::os::unix::fs::symlink(&real_proj, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let proj_arg = real_proj.clone();

    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["package", "pc", "--project"])
        .arg(&proj_arg)
        .env("CARGO_TARGET_DIR", ext_target.path())
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("xtask package pc");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("still contains build-machine path(s)"),
        "binary audit found leaked paths:\n{stderr}"
    );
    let exe_name = if cfg!(windows) { "ext.exe" } else { "ext" };
    let exe = ext_target.path().join("dist").join(exe_name);
    assert!(exe.is_file(), "expected {}:\n{stderr}", exe.display());
    let bytes = std::fs::read(&exe).unwrap();
    for p in [
        ext_target.path().display().to_string(),
        ext_target
            .path()
            .canonicalize()
            .unwrap()
            .display()
            .to_string(),
        proj_arg.display().to_string(),
        real_proj.canonicalize().unwrap().display().to_string(),
    ] {
        let p = p.strip_prefix(r"\\?\").unwrap_or(&p);
        assert!(
            !contains_bytes(&bytes, p.as_bytes()),
            "packaged binary leaked `{p}`"
        );
    }
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_files(root, &p, out);
        } else {
            out.push(
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| {
            let p = f.path();
            if p.is_dir() {
                dir_bytes(&p)
            } else {
                f.metadata().unwrap().len()
            }
        })
        .sum()
}

/// The engine's example project (`castle64`):
/// - lean PC package bake is smaller than dev bake, holds ONLY allowed PC
///   extensions (no `.3ds.sprite`, `.graded.model`, `.t3x`, `.wav64`, no
///   `preview_3ds`/`graded`/`n64_format`, no `SpritePreview3ds`/`ModelGraded`
///   in bundles), and runs headless + loads groups without missing assets;
/// - Web bake + bundles hold no 3DS/N64/BC entries;
/// - `--profile demo` + strict mode still work on the lean PC package bake.
#[test]
fn lean_pc_package_bake_of_example_loads_and_runs_with_strict_and_demo() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets");
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();

    let dev_dir = base.path().join("pc-dev");
    let pkg_dir = base.path().join("pc-pkg");
    let web_dir = base.path().join("web-bake");

    bake_with_options(&assets, Platform::Pc, &dev_dir, BakeOptions::dev(4)).unwrap();
    bake_with_options(
        &assets,
        Platform::Pc,
        &pkg_dir,
        BakeOptions::for_pc_package("native", 4),
    )
    .unwrap();
    bake_with_options(&assets, Platform::Web, &web_dir, BakeOptions::dev(4)).unwrap();

    let dev_size = dir_bytes(&dev_dir);
    let pkg_size = dir_bytes(&pkg_dir);
    eprintln!(
        "[package_contents] castle64 PC assets: dev={dev_size} bytes, packaged={pkg_size} bytes (-{} bytes, {:.1}%)",
        dev_size.saturating_sub(pkg_size),
        (dev_size.saturating_sub(pkg_size) as f64) * 100.0 / (dev_size.max(1) as f64)
    );
    assert!(
        pkg_size < dev_size,
        "lean PC package ({pkg_size}) should be smaller than dev bake ({dev_size})"
    );

    // Every file in the lean PC package has an allowed PC extension and zero console artifacts.
    let allowed_pc = [
        "toml", "sprite", "bc", "model", "sound", "mixer", "font", "blob", "tbnd",
    ];
    let mut pc_files = Vec::new();
    walk_files(&pkg_dir, &pkg_dir, &mut pc_files);
    for rel in &pc_files {
        assert!(!rel.ends_with(".3ds.sprite"), "3DS preview leaked: {rel}");
        assert!(
            !rel.ends_with(".graded.model"),
            "graded model leaked: {rel}"
        );
        assert!(
            !rel.ends_with(".t3x") && !rel.ends_with(".wav64") && !rel.ends_with(".ktx2"),
            "console/web file leaked: {rel}"
        );
        let ext = Path::new(rel)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        assert!(
            allowed_pc.contains(&ext),
            "disallowed PC extension `{ext}`: {rel}"
        );
        if ext == "tbnd" {
            let bytes = std::fs::read(pkg_dir.join(rel)).unwrap();
            let b = trino_core::bundle::Bundle::parse(&bytes).unwrap();
            for e in b.entries() {
                assert_ne!(e.kind, trino_core::bundle::EntryKind::SpritePreview3ds);
                assert_ne!(e.kind, trino_core::bundle::EntryKind::ModelGraded);
                assert_ne!(e.kind, trino_core::bundle::EntryKind::SpriteKtx2);
                assert_ne!(e.kind, trino_core::bundle::EntryKind::SpriteBc);
            }
        }
    }
    let index = std::fs::read_to_string(pkg_dir.join("index.toml")).unwrap();
    assert!(!index.contains("preview_3ds ="));
    assert!(!index.contains("graded ="));
    assert!(!index.contains("n64_format ="));
    assert!(!index.contains("compressed ="));
    assert!(index.contains(".bc\""), "no texture ships as blocks");

    // Web bundles hold no 3DS, N64 or PC BCn entries.
    let mut web_files = Vec::new();
    walk_files(&web_dir, &web_dir, &mut web_files);
    for rel in &web_files {
        assert!(
            !rel.ends_with(".3ds.sprite"),
            "3DS preview in web bake: {rel}"
        );
        assert!(
            !rel.ends_with(".graded.model"),
            "graded model in web bake: {rel}"
        );
        assert!(!rel.ends_with(".bc"), "PC BCn in web bake: {rel}");
        if rel.ends_with(".tbnd") {
            let bytes = std::fs::read(web_dir.join(rel)).unwrap();
            let b = trino_core::bundle::Bundle::parse(&bytes).unwrap();
            for e in b.entries() {
                assert_ne!(e.kind, trino_core::bundle::EntryKind::SpritePreview3ds);
                assert_ne!(e.kind, trino_core::bundle::EntryKind::SpriteBc);
                assert_ne!(e.kind, trino_core::bundle::EntryKind::ModelGraded);
            }
        }
    }

    // Boot castle64 headless from the lean PC package folder and load a group.
    let cfg = HeadlessConfig::new("castle64", SimProfile::Native)
        .assets(AssetSource::Baked(pkg_dir.clone()));
    let mut h = match Headless::new(cfg, castle64::Castle64Game::new) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping GPU half: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let input = PlayersInput::default();
    for _ in 0..10 {
        h.step(&input);
    }
    let level = GroupId::from_name("selftest_level");
    h.parts().2.load_group(level);
    h.step(&input);
    assert_eq!(h.parts().2.group_state(level), LoadState::Ready);
    drop(h);

    // Content profile (`demo`) + strict mode still work on a lean PC package.
    let demo_dir = base.path().join("pc-demo");
    select(Some(Profile {
        name: "demo".into(),
        groups: vec!["selftest_level".into(), "selftest_level2".into()],
    }));
    let res = bake_with_options(
        &assets,
        Platform::Pc,
        &demo_dir,
        BakeOptions::for_pc_package("native", 4),
    );
    select(None);
    res.unwrap();
    assert!(dir_bytes(&demo_dir) < pkg_size);
    let demo_cfg = HeadlessConfig::new("castle64", SimProfile::Native)
        .assets(AssetSource::Baked(demo_dir))
        .strict(true);
    let mut h = Headless::new(demo_cfg, castle64::Castle64Game::new).expect("GPU");
    h.parts().2.load_group(level);
    h.step(&input);
    assert_eq!(h.parts().2.group_state(level), LoadState::Ready);
    let missing = GroupId::from_name("strider");
    let p = catch_unwind(AssertUnwindSafe(|| h.parts().2.load_group(missing)))
        .expect_err("strict mode let a left-out group pass");
    let text = p.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        text.contains("strict mode") && text.contains("`strider`") && text.contains("`demo`"),
        "{text}"
    );
}
