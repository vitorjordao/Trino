//! Editor scenes exported to game code must stay in sync with their source:
//! `examples/showcase/src/showcase_gen.rs` is generated from
//! `scenes/showcase.scene.ron` (+ prefabs + materials). Fix a failure with
//!
//! ```sh
//! cargo xtask scene export scenes/showcase.scene.ron examples/showcase/src/showcase_gen.rs
//! cargo xtask scene export --platform n64 scenes/showcase.scene.ron examples/showcase/src/showcase_gen_n64.rs
//! ```

use std::path::PathBuf;
use std::process::Command;

#[test]
fn showcase_codegen_matches_the_scene() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scene = trino_scene::Scene::load(&root.join("scenes/showcase.scene.ron")).unwrap();
    let mut lib = trino_scene::Library::load(&root);
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&root.join("assets"));
    assert!(lib.errors.is_empty(), "{:?}", lib.errors);
    let (code, warnings) = trino_scene::codegen::to_rust(&scene, &lib);
    assert!(warnings.is_empty(), "scene has issues: {warnings:?}");
    let committed =
        std::fs::read_to_string(root.join("examples/showcase/src/showcase_gen.rs")).unwrap();
    assert!(
        committed == code,
        "examples/showcase/src/showcase_gen.rs is stale — regenerate it with \
         `cargo xtask scene export scenes/showcase.scene.ron examples/showcase/src/showcase_gen.rs`"
    );
}

/// The N64's export (`showcase_gen_n64.rs`, the scene with its N64
/// variants) stays in sync too: the N64 build and the host's N64
/// predictions play it.
#[test]
fn showcase_n64_codegen_matches_the_scene() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scene = trino_scene::Scene::load(&root.join("scenes/showcase.scene.ron")).unwrap();
    let mut lib = trino_scene::Library::load(&root);
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&root.join("assets"));
    let (code, warnings) =
        trino_scene::codegen::to_rust_for(&scene, &lib, trino_scene::Target::N64);
    assert!(warnings.is_empty(), "scene has issues: {warnings:?}");
    let committed =
        std::fs::read_to_string(root.join("examples/showcase/src/showcase_gen_n64.rs")).unwrap();
    assert!(
        committed == code,
        "examples/showcase/src/showcase_gen_n64.rs is stale — regenerate it with `cargo xtask \
         scene export --platform n64 scenes/showcase.scene.ron \
         examples/showcase/src/showcase_gen_n64.rs`"
    );
}

/// The lamps' test scene (issue #176), what the browser self-test draws.
#[test]
fn lanterns_codegen_matches_the_scene() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scene = trino_scene::Scene::load(&root.join("scenes/lanterns.scene.ron")).unwrap();
    let mut lib = trino_scene::Library::load(&root);
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&root.join("assets"));
    let (code, warnings) = trino_scene::codegen::to_rust(&scene, &lib);
    assert!(warnings.is_empty(), "scene has issues: {warnings:?}");
    let file = root.join("examples/showcase/src/lanterns_gen.rs");
    assert!(
        std::fs::read_to_string(file).unwrap() == code,
        "examples/showcase/src/lanterns_gen.rs is stale — regenerate it with `cargo xtask scene \
         export scenes/lanterns.scene.ron examples/showcase/src/lanterns_gen.rs`"
    );
}

/// The old street's exports (issue #361) hold generated meshes (its decals),
/// which only the command makes: it is run, and its file compared.
fn old_street_export(platform: &[&str], file: &str) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(file);
    let done = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .current_dir(&root)
        .args(["scene", "export"])
        .args(platform)
        .arg("scenes/old-street.scene.ron")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let path = format!("examples/old-street/src/{file}");
    assert!(
        std::fs::read_to_string(root.join(&path)).unwrap()
            == std::fs::read_to_string(&out).unwrap(),
        "{path} is stale: cargo xtask scene export {} scenes/old-street.scene.ron {path}",
        platform.join(" ")
    );
}

#[test]
fn the_whole_street_matches_the_street_scene() {
    old_street_export(&[], "street_pc.rs");
}

#[test]
fn the_consoles_street_matches_the_street_scene() {
    old_street_export(&["--platform", "n64"], "street_n64.rs");
}
