//! Two sheets of one trim layout swapped on one prefab (issue #369): the same
//! mesh, a golden of each. `TRINO_BLESS=1` rewrites
//! `tests/golden/pc/trim_doorway_{stone,oak}.png`; review them.

use std::path::PathBuf;
use std::process::Command;

use trino_runner_pc::golden::{Goldens, distance, read_png};
use trino_scene::{Library, Scene, resolve};

const SCENE: &str = "scenes/trim-doorway.scene.ron";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The shipped scene with its two doorways replaced by one, in the middle.
fn one(sheet: &str) -> Scene {
    let mut scene = Scene::load(&root().join(SCENE)).unwrap();
    let keep = if sheet == "stone" { "stone" } else { "oak" };
    let drop = if sheet == "stone" { "oak" } else { "stone" };
    scene
        .entities
        .retain(|e| e.name != drop && !e.name.starts_with("leaf"));
    let door = scene.entities.iter_mut().find(|e| e.name == keep).unwrap();
    door.transform.pos[0] = 0.0;
    scene.environment.camera.eye = [1.2, 1.7, 3.8];
    scene.environment.camera.target = [0.0, 1.45, 0.0];
    scene
}

/// What the doorway draws: its model and material.
fn drawn(scene: &Scene) -> (String, Option<String>, Option<u32>) {
    let lib = Library::load(&root());
    let all = resolve(scene, &lib, 0.0);
    let item = all
        .items
        .iter()
        .find(|i| {
            i.model
                .as_ref()
                .is_some_and(|m| m.1 == "models/trim_doorway")
        })
        .expect("the doorway");
    (
        item.model.as_ref().unwrap().1.clone(),
        item.material.clone(),
        item.params.texture.map(|t| t.0),
    )
}

#[test]
fn a_material_override_swaps_the_sheet_on_the_same_mesh() {
    let (stone, oak) = (drawn(&one("stone")), drawn(&one("oak")));
    assert_eq!(stone.0, oak.0, "one mesh");
    assert_eq!(stone.1.as_deref(), Some("materials/trim-stone"));
    assert_eq!(oak.1.as_deref(), Some("materials/trim-wood"));
    assert_eq!(stone.2, Some(trino_core::asset_id("sprites/trim_stone")));
    assert_eq!(oak.2, Some(trino_core::asset_id("sprites/trim_wood")));
}

#[test]
fn a_golden_of_each_sheet() {
    let dir = root().join("target/test-projects/trim-doorway");
    std::fs::create_dir_all(&dir).unwrap();
    let goldens = Goldens::new(root(), "pc");
    let mut pictures = Vec::new();
    let mut failures = Vec::new();
    for sheet in ["stone", "oak"] {
        let scene = dir.join(format!("{sheet}.scene.ron"));
        std::fs::write(&scene, one(sheet).to_ron()).unwrap();
        let out = dir.join(format!("{sheet}.png"));
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([
                "scene",
                "shot",
                scene.to_str().unwrap(),
                "--size",
                "480x360",
            ])
            .args(["--out", out.to_str().unwrap()])
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        if !o.status.success() && said.contains("no GPU") {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
            return;
        }
        assert!(
            o.status.success(),
            "{said}\n{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let picture = read_png(&out).unwrap();
        if let Err(e) = goldens.check(&format!("trim_doorway_{sheet}"), &picture) {
            failures.push(e.to_string());
        }
        pictures.push(picture);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The two sheets are two pictures.
    let (mean, _) = distance(&pictures[0].2, &pictures[1].2);
    assert!(mean > 8.0, "the sheets look alike: {mean}");
}
