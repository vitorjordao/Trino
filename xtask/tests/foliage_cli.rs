//! `cargo xtask foliage paint|take|info` through the real binary (issue
//! #374), on a throwaway project: the lawn's file and its `paint:` line, the
//! same strokes the editor's brush makes.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const SCENE: &str = r#"(
    version: 18,
    name: "yard",
    entities: [
        (name: "ground", model: Some((path: "models/ground"))),
        // The grass by the door.
        (name: "lawn", transform: (pos: (0.0, 0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            foliage: Some((rules: "foliage/lawn", area: Box((8.0, 2.0, 8.0))))),
    ],
)
"#;

fn xtask(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn json(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

#[test]
fn a_lawn_is_painted_and_thinned_from_the_command_line() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/foliage-cli");
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["assets/shared", "assets/foliage", "scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"foliage-cli\"\ntitle = \"Foliage\"\nplatforms = [\"pc\"]\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.ground]\nfile = \"ground.prim.ron\"\n\n\
         [models.tuft]\nfile = \"tuft.prim.ron\"\n",
    );
    write(
        "assets/shared/ground.prim.ron",
        "(shape: Plane(size: (10.0, 10.0)), color: (90, 90, 90, 255))",
    );
    write(
        "assets/shared/tuft.prim.ron",
        "(shape: Box(size: (0.1, 0.2, 0.1)), color: (60, 140, 40, 255), pivot: Bottom)",
    );
    write(
        "assets/foliage/lawn.foliage.ron",
        "(species: [(model: \"models/tuft\", per_m2: 3.0)], seed: 4)",
    );
    write("scenes/yard.scene.ron", SCENE);
    let scene = "scenes/yard.scene.ron";
    let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();

    let o = xtask(
        &dir,
        &[
            "foliage",
            "paint",
            scene,
            "lawn",
            "--at",
            "-2,0; 2,0",
            "--radius",
            "0.8",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let said = json(&o);
    assert_eq!(said["file"], "paint/yard/lawn.plants.ron");
    assert!(said["cells"].as_u64().unwrap() > 40, "{said}");
    // The line is on the lawn, and the comment stayed.
    let text = read(scene);
    assert!(text.contains("paint: Some(\"paint/yard/lawn\")"), "{text}");
    assert!(text.contains("// The grass by the door."));

    // A plant out, beyond the painted way.
    let o = xtask(
        &dir,
        &[
            "foliage", "take", scene, "lawn", "--at", "0,2.5", "--radius", "2", "--json",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    assert_eq!(json(&o)["out"], 1);
    let info = json(&xtask(&dir, &["foliage", "info", scene, "--json"]));
    assert_eq!(info["lawns"][0]["out"], 1);
    assert!(info["lawns"][0]["bare"].as_u64().unwrap() > 20, "{info}");

    // The scene still checks, and a file that does not read is named.
    let o = xtask(&dir, &["scene", "check", "--project", "."]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let whole = read("paint/yard/lawn.plants.ron");
    write("paint/yard/lawn.plants.ron", "(version: 9)");
    let o = xtask(&dir, &["scene", "check", "--project", "."]);
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        !o.status.success() && all.contains("lawn.plants.ron"),
        "{all}"
    );
    write("paint/yard/lawn.plants.ron", &whole);

    // Refusals change nothing.
    for args in [
        vec!["foliage", "paint", scene, "ground", "--at", "0,0"],
        vec!["foliage", "paint", scene, "lawn", "--at", "0;0"],
        vec![
            "foliage", "paint", scene, "lawn", "--at", "0,0", "--value", "2",
        ],
        vec!["foliage", "take", scene, "lawn", "--at", "40,40"],
    ] {
        let o = xtask(&dir, &args);
        assert!(!o.status.success(), "{args:?}");
    }
    assert_eq!(read("paint/yard/lawn.plants.ron"), whole);

    // A second lawn with the same line (a duplicated entity) starts from what
    // the file holds and paints one of its own.
    let text = read(scene);
    let copy = "        (name: \"copy\", transform: (pos: (12.0, 0.5, 0.0), rot: (0.0, 0.0, 0.0), \
                scale: (1.0, 1.0, 1.0)), foliage: Some((rules: \"foliage/lawn\", \
                area: Box((8.0, 2.0, 8.0)), paint: Some(\"paint/yard/lawn\")))),\n    ],\n)";
    let at = text.rfind("    ],").expect("the entities end");
    write(scene, &format!("{}{copy}\n", &text[..at]));
    let o = xtask(
        &dir,
        &["foliage", "paint", scene, "copy", "--at", "12,-2", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    assert_eq!(json(&o)["file"], "paint/yard/copy.plants.ron");
    assert_eq!(json(&o)["out"], 1, "it kept what the shared file holds");
    assert!(json(&o)["warning"].is_null(), "{}", json(&o));
    assert_eq!(read("paint/yard/lawn.plants.ron"), whole, "the original");
    assert!(read(scene).contains("paint: Some(\"paint/yard/copy\")"));

    // Outside the area nothing reads the paint, and the command says so.
    let o = xtask(
        &dir,
        &["foliage", "paint", scene, "copy", "--at", "40,40", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let said = json(&o)["warning"].as_str().unwrap_or_default().to_string();
    assert!(said.contains("outside"), "{said}");

    // A full file is named, not "no plant there".
    let holes: String = (0..4096)
        .map(|i| format!("(at: (100.0, 0.0, {i}.0), r: 0.1),"))
        .collect();
    write(
        "paint/yard/lawn.plants.ron",
        &format!("(version: 1, out: [{holes}])"),
    );
    let o = xtask(
        &dir,
        &["foliage", "take", scene, "lawn", "--at", "0,0", "--json"],
    );
    let said = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(!o.status.success() && said.contains("4096"), "{said}");

    // A prefab's lawn would paint every instance: refused, nothing written.
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    write(
        "prefabs/bed.prefab.ron",
        "(version: 13, root: (name: \"bed\", children: [(name: \"grass\", \
         foliage: Some((rules: \"foliage/lawn\", area: Box((2.0, 2.0, 2.0)))))]))",
    );
    let text = read(scene);
    let bed = "        (name: \"bed\", prefab: Some((path: \"prefabs/bed\"))),\n    ],\n)";
    let at = text.rfind("    ],").expect("the entities end");
    write(scene, &format!("{}{bed}\n", &text[..at]));
    let scene_text = read(scene);
    let o = xtask(
        &dir,
        &[
            "foliage",
            "paint",
            scene,
            "bed/bed/grass",
            "--at",
            "0,0",
            "--json",
        ],
    );
    let said = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(!o.status.success() && said.contains("prefab"), "{said}");
    assert_eq!(read(scene), scene_text);
    assert!(!dir.join("paint/yard/bed.bed.grass.plants.ron").exists());
}
