//! `walk.tscn`, the collision every target walks on, stays in sync with its
//! scene. What is drawn (`street_pc.rs`, `street_n64.rs`) holds generated
//! meshes only `scene export` makes: `xtask/tests/scene_codegen.rs` holds it.

use std::path::PathBuf;

use trino_asset_pipeline::Platform;
use trino_scene::{Library, Scene};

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
