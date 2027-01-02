//! `cargo xtask paint fill|info|transfer --json` through the real binary
//! (issue #372), on a throwaway project whose model then changes.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const SCENE: &str = r#"(
    version: 18,
    name: "yard",
    entities: [
        // The wall the fill goes on.
        (name: "wall", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box"))),
    ],
)
"#;

fn prim(height: f32) -> String {
    format!(
        "(shape: Box(size: (1.0, {height:?}, 1.0)), color: (220, 210, 200, 255), pivot: Bottom)"
    )
}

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
fn fill_info_and_transfer_follow_a_changed_model() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/paint-cli");
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["assets/shared/models", "scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"paint-cli\"\ntitle = \"Paint\"\nplatforms = [\"pc\"]\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.box]\nfile = \"models/box.prim.ron\"\n",
    );
    write("assets/shared/models/box.prim.ron", &prim(1.0));
    write("scenes/yard.scene.ron", SCENE);
    let scene = "scenes/yard.scene.ron";

    let fill = [
        "paint",
        "fill",
        scene,
        "wall",
        "--channel",
        "dirt",
        "--value",
        "0.8",
        "--where",
        "y < 0.5",
        "--json",
    ];
    let o = xtask(&dir, &fill);
    let made = json(&o);
    assert!(o.status.success(), "{made}");
    assert_eq!(made["file"], "paint/yard/wall.tpnt");
    let (painted, of) = (
        made["vertices"].as_u64().unwrap(),
        made["of"].as_u64().unwrap(),
    );
    assert!(painted > 0 && painted < of, "{painted} of {of}");
    assert!(dir.join("paint/yard/wall.tpnt").is_file());
    // The scene names it, and keeps what was written beside it.
    let text = std::fs::read_to_string(dir.join(scene)).unwrap();
    assert!(text.contains("\"paint/yard/wall\""), "{text}");
    assert!(text.contains("// The wall the fill goes on."), "{text}");

    let o = xtask(&dir, &["paint", "info", scene, "--json"]);
    let info = json(&o);
    assert_eq!(info["painted"][0]["entity"], "wall");
    assert_eq!(info["painted"][0]["matches_model"], true);
    assert_eq!(info["painted"][0]["channels"][0]["channel"], "dirt");
    assert_eq!(info["painted"][0]["channels"][0]["vertices"], painted);

    // The budget says what the paint costs: the wall is a draw of its own on
    // the PC's CPU T&L.
    let o = xtask(
        &dir,
        &["scene", "budget", scene, "--platform", "pc", "--json"],
    );
    let budget = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{budget}");
    serde_json::from_str::<Value>(&budget).expect("budget JSON");
    assert!(budget.contains("\"reason\":\"painted\""), "{budget}");

    // A part of a prefab is painted in the instance, by its name below the
    // prefab's root, and the scene still checks.
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    write(
        "prefabs/hut.prefab.ron",
        "(version: 1, root: (name: \"hut\", children: [\n    (name: \"side\", model: \
         Some((path: \"models/box\"))),\n]))\n",
    );
    write(
        "scenes/huts.scene.ron",
        "(version: 18, name: \"huts\", entities: [\n    (name: \"hut\", prefab: Some((path: \
         \"prefabs/hut\")), transform: (position: (0.0, 0.0, 0.0))),\n])\n",
    );
    let huts = "scenes/huts.scene.ron";
    let mut part = fill;
    (part[2], part[3]) = (huts, "hut/hut/side");
    let made = xtask(&dir, &part);
    assert!(made.status.success(), "{}", json(&made));
    let o = xtask(&dir, &["paint", "info", huts, "--json"]);
    assert_eq!(json(&o)["painted"][0]["entity"], "hut/hut/side");
    let o = xtask(&dir, &["scene", "check", huts]);
    let said = [o.stdout, o.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    assert!(o.status.success() && !said.contains("not found"), "{said}");

    // A wrong condition names the thing that is wrong.
    let o = xtask(
        &dir,
        &[
            "paint",
            "fill",
            scene,
            "wall",
            "--channel",
            "rust",
            "--value",
            "1",
            "--json",
        ],
    );
    assert!(!o.status.success());
    let said = json(&o)["error"].as_str().unwrap().to_string();
    assert!(said.contains("rust"), "{said}");

    // The model grows: the paint is of another mesh until it is carried over.
    write("assets/shared/models/box.prim.ron", &prim(1.5));
    let o = xtask(&dir, &["paint", "info", scene, "--json"]);
    assert_eq!(json(&o)["painted"][0]["matches_model"], false);
    let o = xtask(&dir, &fill);
    assert!(!o.status.success());
    let said = json(&o)["error"].as_str().unwrap().to_string();
    assert!(said.contains("paint transfer"), "{said}");

    let before = std::fs::read(dir.join("paint/yard/wall.tpnt")).unwrap();
    let o = xtask(&dir, &["paint", "transfer", scene, "--dry-run", "--json"]);
    assert_eq!(json(&o)["carried"][0]["written"], false);
    assert_eq!(
        std::fs::read(dir.join("paint/yard/wall.tpnt")).unwrap(),
        before
    );
    let o = xtask(&dir, &["paint", "transfer", scene, "--json"]);
    let carried = json(&o);
    assert!(o.status.success(), "{carried}");
    assert_eq!(carried["carried"][0]["written"], true);
    let o = xtask(&dir, &["paint", "info", scene, "--json"]);
    assert_eq!(json(&o)["painted"][0]["matches_model"], true);
}

/// A duplicate copies its `paint:` line, a new entity takes the name a
/// painted one had, another scene names the same file: nobody paints a file
/// that is another instance's too.
#[test]
fn an_instance_never_paints_anothers_file() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/paint-cli-shared");
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["assets/shared/models", "scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
    let read = |path: &str| std::fs::read(dir.join(path)).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"paint-shared\"\ntitle = \"Paint\"\nplatforms = [\"pc\"]\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.box]\nfile = \"models/box.prim.ron\"\n",
    );
    write("assets/shared/models/box.prim.ron", &prim(1.0));
    let scene = "scenes/yard.scene.ron";
    write(scene, SCENE);
    let fill = |entity: &str, channel: &str| {
        let args = [
            "paint",
            "fill",
            scene,
            entity,
            "--channel",
            channel,
            "--value",
            "1",
            "--json",
        ];
        let o = xtask(&dir, &args);
        let made = json(&o);
        assert!(o.status.success(), "{made}");
        made
    };
    assert_eq!(fill("wall", "dirt")["file"], "paint/yard/wall.tpnt");

    // The painted wall is renamed, a copy of it is made, and a new wall.
    let entity = |name: &str, art: &str| {
        format!(
            "(name: \"{name}\", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/box\")), {art}), "
        )
    };
    let line = "paint: Some(\"paint/yard/wall\")";
    write(
        scene,
        &format!(
            "(version: 18, name: \"yard\", entities: [{}{}{}])",
            entity("old", line),
            entity("copy", line),
            entity("wall", ""),
        ),
    );
    let first = read("paint/yard/wall.tpnt");

    // The new wall's default path is the old one's file.
    assert_eq!(fill("wall", "wet")["file"], "paint/yard/wall-2.tpnt");
    assert_eq!(read("paint/yard/wall.tpnt"), first);

    // The copy starts from what it showed, in a file of its own.
    let made = fill("copy", "occlusion");
    assert_eq!(made["file"], "paint/yard/copy.tpnt");
    assert_eq!(made["copied_from"], "paint/yard/wall.tpnt");
    assert_eq!(read("paint/yard/wall.tpnt"), first);
    let o = xtask(&dir, &["paint", "info", scene, "copy", "--json"]);
    let info = json(&o);
    let channels = info["painted"][0]["channels"].as_array().unwrap();
    let names: Vec<&str> = (channels.iter())
        .map(|c| c["channel"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["dirt", "occlusion"], "{info}");

    // Alone on its file now, the old wall paints it.
    assert_eq!(fill("old", "wet")["file"], "paint/yard/wall.tpnt");

    // Another scene names the same file: the next stroke takes a copy.
    write(
        "scenes/night.scene.ron",
        &format!(
            "(version: 18, name: \"night\", entities: [{}])",
            entity("lamp", line)
        ),
    );
    let second = read("paint/yard/wall.tpnt");
    assert_eq!(fill("old", "occlusion")["file"], "paint/yard/old.tpnt");
    assert_eq!(read("paint/yard/wall.tpnt"), second);
}
