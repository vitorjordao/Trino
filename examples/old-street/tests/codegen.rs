//! The scenes the game compiles in stay in sync with their sources:
//! `walk.tscn` (the collision every target walks on), `street_pc.rs` and
//! `street_n64.rs` (what is drawn).

use std::path::PathBuf;

use trino_asset_pipeline::Platform;
use trino_scene::{Library, Scene, Target, codegen};

fn check(scene: &str, target: Target, file: &str, platform: &str) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let loaded = Scene::load(&root.join(scene)).unwrap();
    let mut lib = Library::load(&root);
    let bake = match target {
        Target::N64 => Platform::N64,
        _ => Platform::Pc,
    };
    trino_asset_pipeline::platform_model_facts(&root.join("assets"), bake).fill(&mut lib);
    lib.impostors = trino_asset_pipeline::impostor::baked(&root.join("assets"));
    assert!(lib.errors.is_empty(), "{:?}", lib.errors);
    let (code, _) = codegen::to_rust_for(&loaded, &lib, target);
    let committed = std::fs::read_to_string(root.join(file)).unwrap();
    assert!(
        committed == code,
        "{file} is stale: cargo xtask scene export {platform}{scene} {file}"
    );
}

#[test]
fn the_walk_collision_matches_its_scene() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = dir.join("../..");
    let loaded = Scene::load(&root.join("scenes/walk-street.scene.ron")).unwrap();
    let mut lib = Library::load(&root);
    trino_asset_pipeline::platform_model_facts(&root.join("assets"), Platform::Pc).fill(&mut lib);
    assert!(lib.errors.is_empty(), "{:?}", lib.errors);
    let (bytes, _) = trino_scene::bake::to_tscn(&loaded, &lib);
    let file = dir.join("src/walk.tscn");
    if std::env::var_os("TRINO_BLESS").is_some() {
        std::fs::write(&file, &bytes).unwrap();
    }
    assert!(
        std::fs::read(&file).unwrap() == bytes,
        "src/walk.tscn is stale: TRINO_BLESS=1 cargo test -p old-street --test codegen"
    );
}

#[test]
fn the_consoles_street_matches_the_street_scene() {
    check(
        "scenes/old-street.scene.ron",
        Target::N64,
        "examples/old-street/src/street_n64.rs",
        "--platform n64 ",
    );
}

#[test]
fn the_whole_street_matches_the_street_scene() {
    check(
        "scenes/old-street.scene.ron",
        Target::Pc,
        "examples/old-street/src/street_pc.rs",
        "",
    );
}
