//! Two sheets of one trim layout swapped on one prefab (issue #369): the same
//! mesh, a golden of each. `TRINO_BLESS=1` rewrites
//! `tests/golden/pc/trim_doorway_{stone,oak}.png`; review them. And its bevel
//! strip: a flat chamfer under a material with the layout's normal map is lit
//! as the rounding painted there.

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

/// A project of its own: the doorway with the stone sheet, worn with and
/// without the layout's normal map, the light from one side or the other.
fn bevel_project() -> PathBuf {
    let dir = root().join("target/test-projects/trim-bevel");
    let _ = std::fs::remove_dir_all(&dir);
    for (from, to) in [
        (
            "assets/shared/trims/stone.png",
            "assets/shared/trims/stone.png",
        ),
        (
            "assets/shared/trims/doorway_n.png",
            "assets/shared/trims/doorway_n.png",
        ),
        (
            "assets/shared/models/trim_doorway.glb",
            "assets/shared/models/trim_doorway.glb",
        ),
    ] {
        let to = dir.join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(root().join(from), to).unwrap();
    }
    let write = |file: &str, text: &str| {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    // (Without it `xtask` takes the engine's own content.)
    write(
        "trino.toml",
        "[project]\nname = \"bevel\"\ntitle = \"Bevel\"\ndescription = \"A lit bevel\"\n\
         author = \"\"\nplatforms = [\"pc\"]\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\
         [sprites.trim_stone]\nfile = \"trims/stone.png\"\n\
         [sprites.trim_doorway_n]\nfile = \"trims/doorway_n.png\"\nkind = \"normal\"\n\
         [models.trim_doorway]\nfile = \"models/trim_doorway.glb\"\n\
         texture = \"sprites/trim_stone\"\n",
    );
    for (name, maps) in [
        ("flat", ""),
        ("mapped", ", maps: (normal: \"sprites/trim_doorway_n\")"),
    ] {
        write(
            &format!("assets/materials/{name}.material.ron"),
            &format!("(version: 1, texture: Some(\"sprites/trim_stone\"){maps})"),
        );
        // The light travels to the left or to the right.
        for (side, x) in [("right", -0.5), ("left", 0.5)] {
            write(
                &format!("scenes/{name}-{side}.scene.ron"),
                &format!(
                    "(version: 11, name: \"{name}-{side}\", environment: (
                        clear: (0, 0, 0),
                        camera: (eye: (-0.644, 1.0, 1.4), target: (-0.644, 1.0, 0.3), fov: 10.0),
                        light: (dir: ({x:?}, -0.3, -0.81), color: (255, 255, 255), ambient: 0.25, ambient_color: (255, 255, 255)),
                     ), entities: [(name: \"door\", model: Some((
                        path: \"models/trim_doorway\", material: Some(\"materials/{name}\"))))])"
                ),
            );
        }
    }
    dir
}

/// A chamfer of two triangles catches the light as the rounding its bevel
/// strip paints. Without the normal map both its halves change alike when the
/// light comes from the other side. With it, the half by the edge (the left of
/// the picture), whose normals turn further from the face's, changes more than
/// the half by the face.
#[test]
fn the_bevel_strip_is_lit_through_its_normal_map() {
    let dir = bevel_project();
    // The chamfer spans columns 172..280 of the picture: a band of each half,
    // away from its edges. The texture's own light and dark cancel between
    // the two lights.
    let halves = |scene: &str| -> Option<[f32; 2]> {
        let png = dir.join(format!("{scene}.png"));
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["scene", "shot", &format!("scenes/{scene}.scene.ron")])
            .args(["--size", "480x360", "--out", png.to_str().unwrap()])
            .current_dir(&dir)
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        if !o.status.success() && said.contains("no GPU") {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
            return None;
        }
        assert!(
            o.status.success(),
            "{said}\n{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let (width, _, rgba) = read_png(&png).unwrap();
        // The half by the edge, then the one by the jamb's face.
        Some([178..222u32, 230..274u32].map(|columns| {
            let mut sum = 0u64;
            for y in 60..300u32 {
                for x in columns.clone() {
                    let at = ((y * width + x) * 4) as usize;
                    sum += rgba[at..at + 3].iter().map(|&c| u64::from(c)).sum::<u64>();
                }
            }
            assert!(sum > 0, "{scene}: nothing drawn");
            sum as f32
        }))
    };
    // How many times more the half by the edge changes between the two lights
    // than the half by the face.
    let turns = |material: &str| -> Option<f32> {
        let right = halves(&format!("{material}-right"))?;
        let left = halves(&format!("{material}-left"))?;
        Some((right[0] / left[0]) / (right[1] / left[1]))
    };
    let (Some(flat), Some(mapped)) = (turns("flat"), turns("mapped")) else {
        return;
    };
    eprintln!("edge half against face half, across two lights: flat {flat:.3}, mapped {mapped:.3}");
    assert!((flat - 1.0).abs() < 0.05, "without a map: {flat}");
    assert!(mapped > 1.3, "the rounding turns with the light: {mapped}");
}
