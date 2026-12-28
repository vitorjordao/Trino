//! A level in several files (issue #337, ADR 0105) through the real binary:
//! every command that goes through the scenes of a project sees it once and
//! whole, and what the manifest names bakes to what one file would give.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn xtask(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .args(["--project", project.to_str().unwrap()])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)))
}

fn write(root: &Path, file: &str, text: &str) -> PathBuf {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

const CRATE: &str = "(shape: Box(size: (1.0, 1.0, 1.0)), color: (160, 120, 80, 255))";
const TOML: &str = "[project]\nname = \"isles\"\ntitle = \"Isles\"\n\n[n64]\npackage = \"isles\"\n\n\
                    [3ds]\npackage = \"isles\"\nbin = \"isles\"\n";

/// The files of `list` (a JSON array of objects), by the name in `key`.
fn names(list: &serde_json::Value, key: &str) -> Vec<String> {
    let all = list.as_array().unwrap().iter();
    all.map(|s| s[key].as_str().unwrap().replace('\\', "/"))
        .collect()
}

/// Parts in `scenes/` itself, beside their level. Alone each has something
/// wrong, that the level has not: the group of its crate is the level's, its
/// grading is for when it is opened alone, its gate leads to another file.
#[test]
fn the_checks_go_through_a_level_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\ngroups = [\"isle\"]\n\n\
         [groups.isle]\n",
    );
    let level = |parts: &str| {
        let text = format!(
            r#"(version: 17, name: "isle", requires: ["boot", "isle"], parts: [{parts}],
                entities: [(name: "lever")])"#
        );
        write(root, "scenes/isle.scene.ron", &text);
    };
    level(r#""east", "west""#);
    for name in ["east", "west"] {
        let text = format!(
            r#"(version: 13, name: "{name}",
                environment: (post: Some((grading: Some("luts/none")))),
                entities: [
                    (name: "{name}", model: Some((path: "models/crate")),
                     collider: Some((shape: Box(size: (1.0, 1.0, 1.0)))),
                     props: Some((kind: "gate", fields: [(key: "to", value: Entity("lever"))]))),
                ])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    }
    let isle = ["scenes/isle.scene.ron"];

    let o = xtask(root, &["assets", "check", "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    assert_eq!(names(&json(&o)["scenes"], "file"), isle);

    let o = xtask(root, &["physics", "check", "--json"]);
    let r = json(&o);
    assert_eq!(names(&r["scenes"], "scene"), isle);
    assert_eq!(r["scenes"][0]["solids"], 2, "the parts' are the level's");

    let o = xtask(root, &["post", "check", "--json"]);
    let r = json(&o);
    assert!(o.status.success(), "{r}");
    assert_eq!(r["findings"], serde_json::json!([]));

    let o = xtask(root, &["scene", "check"]);
    let out = text(&o.stdout);
    assert!(o.status.success(), "{out}{}", text(&o.stderr));
    assert!(out.contains("isle.scene.ron (3 draw items)"), "{out}");
    assert_eq!(out.matches("draw items").count(), 1, "{out}");
    assert!(out.contains(", 3 scene file(s)"), "{out}");
    // One of the three asked for: the same three.
    let o = xtask(root, &["scene", "check", "scenes/west.scene.ron"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), out);

    // Not in the level any more, a part is a scene of its own to all of them.
    level(r#""east""#);
    let both = ["scenes/isle.scene.ron", "scenes/west.scene.ron"];
    let o = xtask(root, &["assets", "check", "--json"]);
    assert!(!o.status.success());
    assert_eq!(names(&json(&o)["scenes"], "file"), both);
    let o = xtask(root, &["physics", "check", "--json"]);
    assert_eq!(names(&json(&o)["scenes"], "scene"), both);
    let o = xtask(root, &["post", "check", "--json"]);
    assert_eq!(json(&o)["errors"], 1, "{}", text(&o.stdout));
    let o = xtask(root, &["scene", "check"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains("west.scene.ron: west: props"));
}

/// ADR 0105 §4: a level that a console loads in pieces. Its two ends are 1.2 MB
/// each, of the N64's 1.8 MB for assets: one at a time.
#[test]
fn a_level_loaded_in_pieces_is_held_to_no_single_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(
        root,
        "scenes/isle.scene.ron",
        r#"(version: 17, name: "isle", parts: ["isle/east", "isle/west"], entities: [(name: "own")])"#,
    );
    let part = |name: &str, group: &str| {
        let text = format!(
            r#"(version: 11, name: "{name}", requires: ["boot", "{group}"],
                entities: [(name: "{name}")])"#
        );
        write(root, &format!("scenes/isle/{name}.scene.ron"), &text);
    };
    for name in ["east", "west"] {
        let path = root.join(format!("assets/shared/data/{name}.bin"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; 12 << 17]).unwrap();
        part(name, name);
    }
    let declare = |scenes: &[(&str, &str)]| {
        let mut manifest = String::from("version = 1\n");
        for name in ["east", "west"] {
            manifest += &format!(
                "\n[blobs.{name}]\nfile = \"data/{name}.bin\"\ngroups = [\"{name}\"]\n\n\
                 [groups.{name}]\n"
            );
        }
        for (name, file) in scenes {
            manifest += &format!("\n[scenes.{name}]\nfile = \"scenes/{file}.scene.ron\"\n");
        }
        write(root, "assets/manifest.toml", &manifest);
    };
    let check = || {
        let o = xtask(root, &["assets", "check", "--json"]);
        let r = json(&o);
        assert_eq!(o.status.success(), r["ok"] == true);
        let rows = r["scenes"].as_array().unwrap().iter();
        rows.map(|s| {
            let file = s["file"].as_str().unwrap();
            let file = file
                .trim_start_matches("scenes/")
                .trim_end_matches(".scene.ron");
            (file.to_string(), s["problems"].to_string())
        })
        .collect::<Vec<_>>()
    };
    let over = |p: &str| p.contains("N64 for assets") && p.contains("`east` + `west`");
    let report = || {
        let o = xtask(root, &["assets", "report", "--platform", "n64", "--json"]);
        let r = json(&o);
        let all = r["platforms"][0]["scenarios"].as_array().unwrap().clone();
        let scenes = all.into_iter().filter(|s| {
            let name = s["name"].as_str().unwrap();
            name.starts_with("scene ")
        });
        scenes
            .map(|s| (s["name"].as_str().unwrap().to_string(), s["fits"] == true))
            .collect::<Vec<_>>()
    };

    // The manifest names nothing: a level is loaded whole, and does not fit.
    declare(&[]);
    let rows = check();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].0 == "isle" && over(&rows[0].1), "{rows:?}");
    assert_eq!(report(), [("scene isle".to_string(), false)]);

    // Its parts: each is a scene, held to the budget, and the sum is never in RAM.
    declare(&[("east", "isle/east"), ("west", "isle/west")]);
    let rows = check();
    let files: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(files, ["isle", "isle/east", "isle/west"]);
    assert!(rows.iter().all(|r| r.1 == "[]"), "{rows:?}");
    let pieces = [
        ("scene east".to_string(), true),
        ("scene west".to_string(), true),
    ];
    assert_eq!(report(), pieces);
    let o = xtask(root, &["assets", "check"]);
    let out = text(&o.stdout);
    assert!(
        out.contains("isle.scene.ron (requires [\"boot\", \"east\", \"west\"], loaded in pieces)"),
        "{out}"
    );

    // One that needs both is over it, by itself.
    let two = r#"(version: 11, name: "west", requires: ["boot", "east", "west"], entities: [])"#;
    write(root, "scenes/isle/west.scene.ron", two);
    let rows = check();
    assert!(
        rows[0].1 == "[]" && rows[1].1 == "[]" && over(&rows[2].1),
        "{rows:?}"
    );

    // A part the manifest does not name is checked where it is: in the level.
    declare(&[("east", "isle/east")]);
    part("west", "north");
    let rows = check();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].1.contains("`north`"), "{rows:?}");

    // The level is named too: the game has it whole somewhere.
    part("west", "west");
    declare(&[
        ("east", "isle/east"),
        ("isle", "isle"),
        ("west", "isle/west"),
    ]);
    let rows = check();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        over(&rows[0].1) && rows[1].1 == "[]" && rows[2].1 == "[]",
        "{rows:?}"
    );
}

/// The level the manifest names, in one file and in three: `scene export` writes
/// the same code and the bake the same blob.
#[test]
fn a_declared_level_bakes_as_its_one_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\n\n\
         [scenes.level]\nfile = \"scenes/isle.scene.ron\"\n",
    );
    let own = r#"(name: "lever"),"#;
    let east = r#"(name: "gate", model: Some((path: "models/crate")), props: Some((
        kind: "gate", fields: [(key: "to", value: Entity("lever")), (key: "by", value: Entity("yard/post"))],
    ))),"#;
    let west = r#"(name: "yard", children: [(name: "post", collider: Some((shape: Box(size: (1.0, 2.0, 1.0)))))]),"#;
    let bake = || {
        let mut out = Vec::new();
        for platform in ["pc", "n64", "3ds"] {
            let code = root.join("out.rs");
            let args = [
                "scene",
                "export",
                "--platform",
                platform,
                "scenes/isle.scene.ron",
            ];
            let o = xtask(root, &[&args[..], &["out.rs"]].concat());
            assert!(o.status.success(), "{platform}: {}", text(&o.stderr));
            out.push(std::fs::read(code).unwrap());
        }
        let o = xtask(root, &["assets", "pc"]);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        let blobs = std::fs::read_dir(root.join("target/assets/pc")).unwrap();
        let blobs = blobs.map(|e| e.unwrap().path());
        let mut blobs: Vec<PathBuf> = blobs
            .filter(|p| std::fs::read(p).is_ok_and(|b| b.starts_with(b"TSCN")))
            .collect();
        blobs.sort();
        assert_eq!(blobs.len(), 1, "{blobs:?}");
        out.push(std::fs::read(&blobs[0]).unwrap());
        out
    };
    let whole = format!(r#"(version: 13, name: "isle", entities: [{own}{east}{west}])"#);
    write(root, "scenes/isle.scene.ron", &whole);
    let one = bake();
    write(
        root,
        "scenes/isle/east.scene.ron",
        &format!(r#"(version: 13, name: "east", entities: [{east}])"#),
    );
    let part = |west: &str| {
        let text = format!(r#"(version: 11, name: "west", entities: [{west}])"#);
        write(root, "scenes/isle/west.scene.ron", &text);
    };
    part(west);
    let level = format!(
        r#"(version: 17, name: "isle", parts: ["isle/east", "isle/west"], entities: [{own}])"#
    );
    write(root, "scenes/isle.scene.ron", &level);
    let three = bake();
    assert!(one == three, "the same bytes");
    assert!(text(&one[0]).contains("gate") && one[3].windows(4).any(|w| w == b"gate"));

    // The next bake takes a part's save.
    part(
        &west
            .replace("\"yard\"", "\"garden\"")
            .replace("post", "pole"),
    );
    let o = xtask(root, &["assets", "pc"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains("yard/post"), "{err}");
}
