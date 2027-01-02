//! `scene shot` and `access shot` draw a model with a material per part as
//! the scene player does (issue #177, ADR 0059), through the real binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "support/two_materials.rs"]
mod two_materials;

fn xtask(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("spawn xtask")
}

/// Two triangles side by side, `wall` on the left and `roof` on the right,
/// and an entity that gives each its material.
fn project() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/shot-materials");
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["assets/shared/models", "assets/materials", "scenes"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    two_materials::write_two_material_gltf(&dir.join("assets/shared/models"));
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"parts\"\ntitle = \"Parts\"\n\n[n64]\npackage = \"p\"\n\n\
         [3ds]\npackage = \"p\"\nbin = \"p\"\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.house]\nfile = \"models/house.gltf\"\nsubmeshes = true\n",
    );
    for (name, tint) in [("wall", "255, 0, 0"), ("roof", "0, 0, 255")] {
        write(
            &format!("assets/materials/{name}.material.ron"),
            &format!("(version: 1, tint: ({tint}, 255), shading: Unlit, double_sided: true)"),
        );
    }
    write(
        "scenes/house.scene.ron",
        "(version: 9, name: \"house\", environment: (
            camera: (eye: (1.5, 0.4, -5.0), target: (1.5, 0.4, 0.0), fov: 60.0),
         ), entities: [(name: \"house\", model: Some((
            path: \"models/house\",
            materials: [\"materials/wall\", \"materials/roof\"],
         )))])",
    );
    // The same house behind the card of a doorway, whose room is loaded.
    write(
        "assets/materials/card.material.ron",
        "(version: 1, tint: (0, 255, 0, 255), shading: Unlit, double_sided: true)",
    );
    write(
        "scenes/doorway.scene.ron",
        "(version: 18, name: \"doorway\", environment: (
            camera: (eye: (1.5, 0.4, -5.0), target: (1.5, 0.4, 0.0), fov: 60.0),
         ), entities: [
            (name: \"house\", model: Some((path: \"models/house\",
                materials: [\"materials/wall\", \"materials/roof\"]))),
            (name: \"room\", transform: (pos: (1.5, 0.5, 2.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                vis: Some(Cell(size: (4.0, 3.0, 3.0)))),
            (name: \"street\", transform: (pos: (1.5, 0.5, -3.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                vis: Some(Cell(size: (8.0, 6.0, 5.0)))),
            (name: \"door\", transform: (pos: (0.0, 0.0, -0.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                model: Some((path: \"models/house\", material: Some(\"materials/card\"))),
                vis: Some(Portal(size: (4.0, 3.0, 2.0), a: \"room\", b: \"street\",
                    open: false, stand_in: true))),
         ])",
    );
    dir
}

/// The second scene puts a green card, the `stand_in` of a doorway, in front of
/// the house: a game shows it only while the room behind is not loaded, so a shut
/// door on the street was a black one in every shot.
#[test]
fn a_shot_draws_each_part_in_its_own_material_and_no_doorways_card() {
    let dir = project();
    for (command, platform, scene) in [
        ("scene", "pc", "house"),
        ("scene", "3ds", "house"),
        ("access", "pc", "house"),
        ("access", "3ds", "house"),
        ("scene", "pc", "doorway"),
        ("access", "pc", "doorway"),
    ] {
        let png = format!("target/{command}-{platform}-{scene}.png");
        let file = format!("scenes/{scene}.scene.ron");
        let o = xtask(
            &dir,
            &[
                command,
                "shot",
                &file,
                "--platform",
                platform,
                "--size",
                "320x240",
                "--out",
                &png,
            ],
        );
        let said = String::from_utf8_lossy(&o.stderr);
        if !o.status.success() && said.contains("no GPU") {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
            return;
        }
        assert!(o.status.success(), "{command} {platform} {scene}: {said}");
        let picture = image::open(dir.join(&png)).unwrap().to_rgba8();
        let (w, h) = picture.dimensions();
        // 240 rows, 60 degrees, 5 m away: a meter is 41.6 pixels.
        let at = |x: f32, y: f32| {
            let px = w as f32 / 2.0 + (x - 1.5) * 41.6;
            let py = h as f32 / 2.0 - (y - 0.4) * 41.6;
            let [r, g, b, _] = picture.get_pixel(px as u32, py as u32).0;
            [r, g, b]
        };
        let (wall, roof) = (at(0.3, 0.3), at(2.3, 0.3));
        assert!(
            wall[0] > 240 && wall[2] < 10,
            "{command} {platform} {scene}: {wall:?}"
        );
        assert!(
            roof[2] > 240 && roof[0] < 10,
            "{command} {platform} {scene}: {roof:?}"
        );
    }
}
