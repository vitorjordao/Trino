//! A scene that asks for sun cascades (ADR 0135) bakes on every platform, and
//! its blob carries them (TSCN v28); the consoles leave them alone.

use trino_asset_pipeline::{Platform, bake_all, bake_scene_for};
use trino_core::BakedScene;
use trino_scene::{Scene, ShadowsDef, Target};

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mut scene = Scene::new("street");
    scene.environment.shadows = Some(ShadowsDef {
        cascades: 3,
        ..Default::default()
    });
    let manifest = "version = 1\n[scenes.street]\nfile = \"scenes/street.scene.ron\"\n";
    for (file, text) in [
        ("scenes/street.scene.ron", scene.to_ron()),
        ("assets/manifest.toml", manifest.into()),
    ] {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

#[test]
fn a_scene_with_cascades_bakes_on_every_platform() {
    let dir = project();
    let assets = dir.path().join("assets");
    for platform in [Platform::Pc, Platform::N64, Platform::N3ds, Platform::Web] {
        let out = dir.path().join("out").join(platform.key());
        bake_all(&assets, platform, &out).unwrap_or_else(|e| panic!("{platform:?}: {e}"));
    }
    for target in Target::EVERY {
        let blob = bake_scene_for(&assets, "scenes/street.scene.ron", target)
            .unwrap_or_else(|e| panic!("{target:?}: {e}"));
        let baked = BakedScene::parse(blob.leak()).unwrap();
        assert_eq!(baked.shadows().unwrap().cascades, 3, "{target:?}");
    }
}
