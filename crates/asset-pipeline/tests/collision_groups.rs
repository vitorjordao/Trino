//! A model's collision mesh is baked on every platform, whatever its model's
//! `platforms` say, and follows the model's asset groups on the consoles; a
//! boot model's stays resident from boot.

use std::path::Path;

use trino_asset_pipeline::memory::plan;
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::HwTier;

const CUBE: &str = "(shape: Box(size: (1.0, 1.0, 1.0)), color: (128, 128, 128, 255))";

const MANIFEST: &str = r#"version = 1

[groups.level]

[models.booted]
file = "models/cube.prim.ron"
collision = "visual"

[models.grouped]
file = "models/cube.prim.ron"
collision = "visual"
groups = ["level"]

[models.pc_only]
file = "models/cube.prim.ron"
collision = "visual"
platforms = ["pc"]
"#;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "assets/manifest.toml", MANIFEST);
    write(dir.path(), "assets/shared/models/cube.prim.ron", CUBE);
    dir
}

/// Each collision blob and the model it goes with.
fn collisions(root: &Path, platform: Platform) -> Vec<(String, Option<String>)> {
    let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let mut out: Vec<_> = trino_asset_pipeline::ui::bake(root, &manifest, platform)
        .unwrap()
        .into_iter()
        .filter(|b| b.logical.starts_with("collision/"))
        .map(|b| (b.logical, b.follows))
        .collect();
    out.sort();
    out
}

#[test]
fn a_collision_mesh_follows_its_models_groups_and_no_platforms() {
    let dir = project();
    let booted = ("collision/booted".to_string(), None);
    let grouped = (
        "collision/grouped".to_string(),
        Some("models/grouped".to_string()),
    );
    let proxy = ("collision/pc_only".to_string(), None);
    for console in [Platform::N64, Platform::N3ds] {
        // The stagers route a followed blob into its model's groups.
        assert_eq!(
            collisions(dir.path(), console),
            [booted.clone(), grouped.clone(), proxy.clone()]
        );
        let plan = plan(&dir.path().join("assets"), console, HwTier::Base).unwrap();
        let groups = |logical: &str| {
            plan.assets
                .iter()
                .find(|a| a.logical == logical)
                .map(|a| a.groups.clone())
        };
        assert_eq!(groups("collision/booted"), Some(vec!["boot".to_string()]));
        assert_eq!(groups("collision/grouped"), Some(vec!["level".to_string()]));
        assert_eq!(groups("collision/pc_only"), Some(vec!["boot".to_string()]));
    }
    // The PC and the Web have all three too.
    for platform in [Platform::Pc, Platform::Web] {
        let names: Vec<String> = collisions(dir.path(), platform)
            .into_iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(
            names,
            ["collision/booted", "collision/grouped", "collision/pc_only"]
        );
    }
}
