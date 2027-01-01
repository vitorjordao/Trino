//! `cargo xtask scene path`: the places of an entity's path as a Blender tool reads them
//! (issue #375, ADR 0131). Placed as the editor places them, sampled by the engine's own
//! `trino_core::path`, held to stored values.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "lane", fields: [
        (key: "stops", default: Vec3s([]), gizmo: Path),
        (key: "curve", default: Vec3s([]), gizmo: Path(smooth: true)),
    ]),
    (kind: "beat", fields: [
        (key: "round", default: Vec3s([]), gizmo: Path(scaled: true, offset: "from", closed: "loop")),
        (key: "from", default: Vec3((0.0, 0.0, 0.0))),
        (key: "loop", default: Bool(false)),
    ]),
])"#;

/// `turned` is scaled and turned a quarter: its path keeps its metres. `bends` is smooth.
const SCENE: &str = r#"(version: 15, name: "p", entities: [
    (name: "street", transform: (pos: (10.0, 2.0, 5.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), children: [
        (name: "turned", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (2.0, 2.0, 2.0)),
         props: Some((kind: "lane", fields: [
            (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (4.0, 1.0, 3.0)])),
        ]))),
    ]),
    (name: "bends", props: Some((kind: "lane", fields: [
        (key: "curve", value: Vec3s([(0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (4.0, 0.0, 4.0)])),
    ]))),
    (name: "both", props: Some((kind: "lane", fields: [
        (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)])),
        (key: "curve", value: Vec3s([(0.0, 0.0, 0.0), (2.0, 0.0, 0.0)])),
    ]))),
    (name: "guard", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 2.0, 2.0)),
     props: Some((kind: "beat", fields: [
        (key: "round", value: Vec3s([(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 0.0, 1.0)])),
        (key: "from", value: Vec3((0.0, 0.0, 1.0))),
        (key: "loop", value: Bool(true)),
    ]))),
    (name: "ground", transform: (pos: (1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))),
])"#;

fn project(dir: &Path) {
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join("assets/props.schema.ron"), SCHEMA).unwrap();
    std::fs::write(dir.join("scenes/p.scene.ron"), SCENE).unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"lanes\"\ntitle = \"Lanes\"\n\n[n64]\npackage = \"lanes\"\n\n\
         [3ds]\npackage = \"lanes\"\nbin = \"lanes\"\n",
    )
    .unwrap();
}

fn path(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "path", "scenes/p.scene.ron"])
        .args(args)
        .arg("--project")
        .arg(dir)
        .output()
        .unwrap()
}

fn asked(dir: &Path, args: &[&str]) -> Value {
    let o = path(dir, args);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).expect("JSON and nothing else on stdout")
}

#[test]
fn the_places_of_a_path_are_the_stored_ones() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());

    // Placed at the entity and its parent, turned, and not scaled: 4 m and then sqrt(10) m.
    let turned = asked(tmp.path(), &["street/turned", "--step", "2", "--json"]);
    assert_eq!(turned["key"], "stops");
    assert_eq!(turned["smooth"], false);
    assert_eq!(turned["closed"], false);
    assert_eq!(turned["length"], json!(7.1623));
    assert_eq!(
        turned["points"],
        json!([[10.0, 2.0, 5.0], [10.0, 2.0, 1.0], [13.0, 3.0, 1.0]])
    );
    assert_eq!(
        turned["samples"],
        json!([
            [10.0, 2.0, 5.0],
            [10.0, 2.0, 3.0],
            [10.0, 2.0, 1.0],
            [11.5, 2.5, 1.0],
            [13.0, 3.0, 1.0]
        ])
    );

    // Smooth from the schema: the engine's curve goes outside the corner's chord.
    let bends = asked(tmp.path(), &["bends", "--step", "2", "--json"]);
    assert_eq!(bends["smooth"], true);
    assert_eq!(bends["length"], json!(8.1719));
    // The same places as a centripetal Catmull-Rom worked out apart from the engine gives
    // them (Barry and Goldman's form, ends going on straight), to 0.2 mm.
    assert_eq!(
        bends["samples"],
        json!([
            [0.0, 0.0, 0.0],
            [1.3546, 0.0, -0.1301],
            [2.7069, 0.0, -0.289],
            [4.0, 0.0, 0.0],
            [4.2891, 0.0, 1.2932],
            [4.1301, 0.0, 2.6454],
            [4.0, 0.0, 4.0]
        ])
    );

    // In the ground's own space: the ground stands 1 m along x.
    let inside = asked(
        tmp.path(),
        &["bends", "--step", "100", "--within", "ground", "--json"],
    );
    assert_eq!(
        inside["samples"],
        json!([[-1.0, 0.0, 0.0], [3.0, 0.0, 0.0], [3.0, 0.0, 4.0]])
    );

    // `--closed` without a schema saying so: the first place is not repeated.
    let closed = asked(
        tmp.path(),
        &["street/turned", "--closed", "--step", "100", "--json"],
    );
    assert_eq!(closed["closed"], true);
    assert_eq!(closed["samples"].as_array().unwrap().len(), 3);

    // A gizmo in the entity's scale, from its offset, closed by a field of the block: two
    // sides of 2 m and the way back, sqrt(8) m.
    let beat = asked(tmp.path(), &["guard", "--step", "100", "--json"]);
    assert_eq!(beat["closed"], true);
    assert_eq!(beat["length"], json!(6.8284));
    assert_eq!(
        beat["samples"],
        json!([[0.0, 0.0, 2.0], [2.0, 0.0, 2.0], [2.0, 0.0, 4.0]])
    );

    // For a person.
    let o = path(tmp.path(), &["bends"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "path `curve` of `bends`: 3 points, smooth, open, 8.17 m, 19 samples"
    );
}

#[test]
fn a_path_that_is_not_there_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    for (args, says) in [
        (&["nobody"][..], "no entity `nobody`"),
        (&["ground"][..], "`ground` has no list of points"),
        (&["both"][..], "(lane.stops, lane.curve)"),
        (
            &["bends", "--key", "stops"][..],
            "no list of points `stops`",
        ),
        (&["bends", "--step", "0"][..], "--step needs metres above 0"),
    ] {
        let o = path(tmp.path(), args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && err.contains(says), "{args:?}: {err}");
        assert!(o.stdout.is_empty(), "{args:?}");
    }
    let o = path(tmp.path(), &["both", "--key", "curve"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
