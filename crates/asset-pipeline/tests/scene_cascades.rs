//! A scene that asks for sun cascades (ADR 0135): TSCN has no field for them,
//! so every platform bakes it (at one map) and `scene check` says so.

use std::path::Path;

use trino_asset_pipeline::scene_check::{Checker, Level};
use trino_asset_pipeline::{Platform, bake_all, bake_scene_for};
use trino_core::BakedScene;
use trino_scene::{Library, Scene, ShadowsDef, Target};

fn project(declared: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mut scene = Scene::new("street");
    scene.environment.shadows = Some(ShadowsDef {
        cascades: 3,
        ..Default::default()
    });
    let manifest = if declared {
        "version = 1\n[scenes.street]\nfile = \"scenes/street.scene.ron\"\n"
    } else {
        "version = 1\n"
    };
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
    let dir = project(true);
    let assets = dir.path().join("assets");
    for platform in [Platform::Pc, Platform::N64, Platform::N3ds, Platform::Web] {
        let out = dir.path().join("out").join(platform.key());
        bake_all(&assets, platform, &out).unwrap_or_else(|e| panic!("{platform:?}: {e}"));
    }
    for target in Target::EVERY {
        let blob = bake_scene_for(&assets, "scenes/street.scene.ron", target)
            .unwrap_or_else(|e| panic!("{target:?}: {e}"));
        let baked = BakedScene::parse(blob.leak()).unwrap();
        assert_eq!(baked.shadows().unwrap().cascades, 1, "{target:?}");
    }
}

#[test]
fn scene_check_says_a_baked_scene_keeps_one_map() {
    for declared in [true, false] {
        let dir = project(declared);
        let lib = Library::load(dir.path());
        let mut check = Checker::new(dir.path(), &lib);
        check.scene_file(&dir.path().join(Path::new("scenes/street.scene.ron")));
        let said: Vec<_> = check
            .report
            .problems
            .iter()
            .filter(|p| p.message.contains("cascades"))
            .collect();
        assert_eq!(said.len(), usize::from(declared), "{said:?}");
        assert!(said.iter().all(|p| p.level == Level::Warning));
        assert_eq!(check.report.errors().count(), 0);
    }
}
