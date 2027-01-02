//! A scene's run over a mesh ground (issue #370) bakes: the collision meshes
//! of the project's models reach the scene's library, through one scene's bake
//! and through the whole asset bake.

use std::path::Path;

use trino_asset_pipeline::{Platform, bake_all, bake_scene_for};

const MANIFEST: &str = r#"version = 1

[models.hill]
file = "models/hill.prim.ron"
collision = "visual"

[models.segment]
file = "models/segment.prim.ron"

[scenes.street]
file = "scenes/street.scene.ron"
"#;

const KIT: &str = r#"(
    footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 2.0,
    parts: [(name: "wall", kind: "wall", prefabs: ["prefabs/segment"])],
    runs: [(name: "wall", segments: ["prefabs/segment"], max_turn: 12)],
)"#;

const SEGMENT: &str = r#"(version: 13, root: (name: "segment",
    model: Some((path: "models/segment"))))"#;

const SCENE: &str = r#"(version: 18, name: "street", entities: [
    (name: "hill", tags: ["ground"], collider: Some((shape: Mesh("models/hill")))),
    (name: "wall", props: Some((kind: "line", fields: [(key: "points",
        value: Vec3s([(-6.0, 3.0, 0.0), (6.0, 3.0, 0.0)]))])),
        run: Some((kit: "kits/town", name: "wall", seed: 7, ground: Slope))),
])"#;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_run_over_a_mesh_ground_bakes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "assets/manifest.toml", MANIFEST);
    write(
        root,
        "assets/shared/models/hill.prim.ron",
        "(shape: Box(size: (20.0, 2.0, 8.0)), color: (128, 128, 128, 255))",
    );
    write(
        root,
        "assets/shared/models/segment.prim.ron",
        "(shape: Box(size: (3.0, 1.0, 0.5)), color: (128, 128, 128, 255))",
    );
    write(root, "kits/town.kit.ron", KIT);
    write(root, "prefabs/segment.prefab.ron", SEGMENT);
    write(root, "scenes/street.scene.ron", SCENE);
    let assets = root.join("assets");
    bake_scene_for(&assets, "scenes/street.scene.ron", Platform::Pc).unwrap();
    let report = bake_all(&assets, Platform::Pc, &root.join("out")).unwrap();
    assert!(report.entries.iter().any(|e| e.logical.contains("street")));
}
