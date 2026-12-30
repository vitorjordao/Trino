//! `cargo xtask anim fit` and `model inspect`'s humanoid line through the real
//! binary (issue #395), on humanoids generated here.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use trino_asset_pipeline::model::load_mesh_with;
use trino_asset_pipeline::{ModelOptions, clip_names};

#[path = "../../crates/asset-pipeline/tests/common/mod.rs"]
mod common;
use common::humanoid::{Humanoid, about, short, tall};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn json(args: &[&str]) -> Value {
    let o = xtask(args);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&o.stdout)))
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn fit_writes_the_clip_beside_what_the_file_had() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("tall.gltf"), dir.path().join("short.gltf"));
    let out = dir.path().join("new/short-walk.glb");
    tall().write(&a);
    // A node over the joints that is none, with a turn and a scale, and
    // joints with axes of their own: the file keeps them.
    let body = Humanoid {
        axes: about([0.0, 0.0, 1.0], 90.0),
        armature: Some((about([1.0, 0.0, 0.0], -90.0), 0.01)),
        ..short()
    };
    body.write(&b);
    let before = std::fs::read(&b).unwrap();
    let args = [
        "anim",
        "fit",
        "walk",
        "--from",
        path(&a),
        "--to",
        path(&b),
        "--out",
        path(&out),
    ];
    let v = json(&[&args[..], &["--json"]].concat());
    assert_eq!(v["ok"], true);
    assert!(v["out"]["foot_slide"].as_f64().unwrap() < 0.01, "{v}");
    assert!(v["out"]["stance_drift"].as_f64().unwrap() < 0.01, "{v}");
    let k = (body.leg() / tall().leg()) as f64;
    assert!((v["leg_scale"].as_f64().unwrap() - k).abs() < 1e-3, "{v}");
    assert!(v["warnings"].as_array().unwrap().is_empty(), "{v}");
    assert_eq!(
        std::fs::read(&b).unwrap(),
        before,
        "the source is not touched"
    );

    let mut names = clip_names(&out);
    names.sort();
    assert_eq!(names, ["still", "walk"]);
    let opts = ModelOptions::default();
    let (was, is) = (
        load_mesh_with(&b, &opts).unwrap(),
        load_mesh_with(&out, &opts).unwrap(),
    );
    assert_eq!(was.positions, is.positions);
    assert_eq!(was.indices, is.indices);
    assert_eq!(was.joint_names, is.joint_names);

    // `model inspect` measures the same slide.
    let i = json(&[
        "model",
        "inspect",
        path(&out),
        "--anim",
        "--smooth",
        "--fps",
        "30",
        "--json",
    ]);
    let walk = i["anim"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "walk")
        .unwrap();
    let (x, y) = (&walk["foot_slide"], &v["out"]["foot_slide"]);
    assert!(
        (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-6,
        "{x} {y}"
    );

    // Again onto the result: the clip is replaced, not doubled.
    let again = [
        "anim",
        "fit",
        "walk",
        "--from",
        path(&a),
        "--to",
        path(&out),
        "--out",
        path(&out),
    ];
    let o = xtask(&again);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let said = text(&o.stdout);
    assert!(
        said.contains("foot slide") && said.contains("wrote"),
        "{said}"
    );
    let mut names = clip_names(&out);
    names.sort();
    assert_eq!(names, ["still", "walk"]);
}

#[test]
fn fit_refuses_what_it_cannot_do() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.gltf"), dir.path().join("b.gltf"));
    tall().write(&a);
    Humanoid {
        without: vec!["leftHand"],
        ..short()
    }
    .write(&b);
    let out = dir.path().join("x.glb");
    let fails = |args: &[&str], needle: &str| {
        let o = xtask(args);
        assert!(!o.status.success(), "{args:?}");
        let e = text(&o.stderr);
        assert!(e.contains(needle), "{args:?}: {e}");
        assert!(!out.exists());
    };
    let (a, b, o) = (path(&a), path(&b), path(&out));
    fails(
        &["anim", "fit", "walk", "--from", a, "--to", b, "--out", o],
        "it has no leftHand",
    );
    fails(
        &["anim", "fit", "hop", "--from", a, "--to", a, "--out", o],
        "no clip `hop`",
    );
    fails(&["anim", "fit", "walk", "--from", a], "--to");
    fails(
        &["anim", "fit", "walk", "--from", "models/nobody", "--to", a],
        "models/nobody",
    );
    fails(
        &[
            "anim", "fit", "walk", "--from", a, "--to", a, "--out", "x.gltf",
        ],
        ".glb",
    );
}

#[test]
fn inspect_says_humanoid_only_of_a_skeleton_with_its_names() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("h.gltf");
    tall().write(&file);
    let o = xtask(&["model", "inspect", path(&file)]);
    let said = text(&o.stdout);
    assert!(
        said.contains(
            "humanoid: yes, 17 of 22, fingers 0 of 30 (missing optional: chest, upperChest, \
             neck, leftShoulder, rightShoulder)"
        ),
        "{said}"
    );
    let v = json(&["model", "inspect", path(&file), "--json"]);
    assert_eq!(v["humanoid"]["ok"], true);
    assert_eq!(v["humanoid"]["joints"], serde_json::json!([17, 22]));

    Humanoid {
        without: vec!["leftHand"],
        ..tall()
    }
    .write(&file);
    let v = json(&["model", "inspect", path(&file), "--json"]);
    assert_eq!(v["humanoid"]["ok"], false);
    assert_eq!(v["humanoid"]["missing"], serde_json::json!(["leftHand"]));

    // Two of its names are enough for the line to say what a rig of another
    // standard lacks; a model with none says nothing new.
    let v = json(&["model", "inspect", "models/strider", "--json"]);
    assert_eq!(v["humanoid"]["ok"], false);
    assert_eq!(v["humanoid"]["joints"], serde_json::json!([2, 22]));
    let boar = "assets/shared/models/castle64/boar.glb";
    let o = xtask(&["model", "inspect", boar]);
    assert!(!text(&o.stdout).contains("humanoid"));
    let v = json(&["model", "inspect", boar, "--json"]);
    assert!(v.get("humanoid").is_none());
}
