//! `cargo xtask kit check|stress|list` through the real binary (issue #370),
//! on a grey kit written here as text glTF with its `snap.*` empties. Each
//! mutation of a part (a border vertex moved, an origin off, a foundation too
//! short, two coplanar faces) must fail with a message naming the part.

mod kit_fixture;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kit_fixture::{Mutation, grey_kit};
use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .args(["--project", project.to_str().unwrap()])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn project(mutation: Mutation) -> tempfile::TempDir {
    // Under target/, never the system temp dir (a RAM disk on some machines).
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    grey_kit(dir.path(), mutation);
    dir
}

/// `kit check --json`: its exit status and report.
fn check(mutation: Mutation) -> (bool, Value) {
    let p = project(mutation);
    let o = xtask(p.path(), &["kit", "check", "grey", "--json"]);
    let report = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)));
    (o.status.success(), report)
}

fn errors(report: &Value) -> Vec<(String, String)> {
    report["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["level"] == "error")
        .map(|p| {
            (
                p["part"].as_str().unwrap().to_string(),
                p["message"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn the_grey_kit_passes_on_every_platform() {
    let (ok, report) = check(Mutation::None);
    assert!(ok, "{:#?}", errors(&report));
    assert_eq!(report["errors"], 0);
    let variants = report["variants"].as_array().unwrap();
    // Six parts, one of two variants, and the four pieces of the run.
    assert_eq!(variants.len(), 11);
    for v in variants {
        let platforms: Vec<&str> = v["costs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["platform"].as_str().unwrap())
            .collect();
        assert_eq!(platforms, ["pc", "n64", "3ds", "web"], "{v}");
        assert!(v["costs"][0]["tris"].as_u64().unwrap() >= 12, "{v}");
        assert!(v["costs"][0]["draws"].as_u64().unwrap() >= 1, "{v}");
    }
}

/// The mutated part is named, with what is wrong.
fn fails(mutation: Mutation, part: &str, says: &str) {
    let (ok, report) = check(mutation);
    let errors = errors(&report);
    assert!(!ok, "{mutation:?} passed");
    assert!(
        errors
            .iter()
            .any(|(p, m)| p == part && m.contains(&format!("`{part}`")) && m.contains(says)),
        "{mutation:?}: no `{says}` about `{part}` in {errors:#?}"
    );
}

#[test]
fn a_border_vertex_moved_fails() {
    fails(Mutation::BorderVertex, "wall", "borders do not match");
}

#[test]
fn an_origin_off_fails() {
    fails(Mutation::Origin, "wall_door", "is its origin in the middle");
    fails(Mutation::Origin, "wall_door", "off the kit's 0.75 m grid");
}

#[test]
fn a_foundation_too_short_fails() {
    fails(
        Mutation::Foundation,
        "footing",
        "its foundation reaches 1.00 m down, the kit asks for 2.00 m",
    );
}

#[test]
fn a_cap_shorter_than_a_segment_fails() {
    fails(
        Mutation::ShortCap,
        "retaining_wall",
        "the cap's -x end is 1.40 m from its origin",
    );
}

#[test]
fn a_run_end_that_leaves_a_gap_fails() {
    fails(
        Mutation::LooseEnd,
        "retaining_wall",
        "the end reaches from x 0.20 to 0.60 m",
    );
}

#[test]
fn two_coplanar_faces_fail() {
    fails(Mutation::Coplanar, "wall", "they will z-fight");
}

#[test]
fn stress_writes_the_same_scene_twice_and_its_sheet_is_the_golden() {
    let p = project(Mutation::None);
    let run = |scene: &str, sheet: Option<&str>| -> Value {
        let mut args = vec!["kit", "stress", "grey", "--scene", scene, "--json"];
        if let Some(out) = sheet {
            args.extend(["--out", out, "--size", "320x240"]);
        }
        let o = xtask(p.path(), &args);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let first = run("a.scene.ron", Some("sheet.png"));
    run("b.scene.ron", None);
    let read = |name: &str| std::fs::read(p.path().join(name)).unwrap();
    assert_eq!(read("a.scene.ron"), read("b.scene.ron"));
    let views: Vec<&str> = first["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for want in ["variants", "ring", "stack", "corners", "stair"] {
        assert!(
            views.contains(&format!("view-{want}").as_str()),
            "{want} in {views:?}: {}",
            first["notes"]
        );
    }
    // The scene opens as any other: `scene check` is clean on it.
    let o = xtask(p.path(), &["scene", "check", "a.scene.ron"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let sheet = trino_golden::read_png(&p.path().join("sheet.png")).unwrap();
    trino_golden::Goldens::new(root(), "pc")
        .check("kit_stress", &sheet)
        .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn list_names_the_kits_and_their_parts() {
    let p = project(Mutation::None);
    let o = xtask(p.path(), &["kit", "list", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["kits"][0]["name"], "grey");
    assert_eq!(v["kits"][0]["parts"], 6);
    assert_eq!(v["kits"][0]["variants"], 7);
    assert_eq!(v["kits"][0]["runs"][0], "retaining_wall");
}

/// A house's footing and walls on a 20 degree slope.
const ON_A_SLOPE: &str = r#"(version: 18, name: "slope", entities: [
    (name: "hill", tags: ["ground"],
     transform: (pos: (0.0, 2.185, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     collider: Some((shape: Ramp(size: (12.0, 4.37, 12.0), dir: PosX)))),
    (name: "base",
     transform: (pos: (0.0, 3.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/footing")),
     kit: Some((kit: "kits/grey", part: "footing"))),
    (name: "wall",
     transform: (pos: (0.0, 3.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/wall_a")),
     kit: Some((kit: "kits/grey", part: "wall")),
     loosen: Some((seed: 1, turn: 20.0, offset: 0.5, scale: 0.2))),
])"#;

#[test]
fn a_house_on_a_slope_floats_nowhere_until_its_foundation_is_cut_short() {
    let on = |mutation| {
        let p = project(mutation);
        std::fs::create_dir_all(p.path().join("scenes")).unwrap();
        std::fs::write(p.path().join("scenes/slope.scene.ron"), ON_A_SLOPE).unwrap();
        let o = xtask(p.path(), &["scene", "check", "scenes/slope.scene.ron"]);
        (o.status.success(), text(&o.stdout) + &text(&o.stderr))
    };
    let (ok, said) = on(Mutation::None);
    assert!(ok, "{said}");
    assert!(said.contains("wall: `loosen` cut to"), "{said}");
    let (ok, said) = on(Mutation::Foundation);
    assert!(!ok, "{said}");
    assert!(
        said.contains("base: the foundation floats") && said.contains("above the ground"),
        "{said}"
    );
}

/// The same footing as a part of a house prefab, the house placed twice on
/// the slope: once where it stands and once where it was lifted off.
#[test]
fn a_foundation_inside_a_prefab_is_checked_where_each_instance_stands() {
    let p = project(Mutation::None);
    std::fs::create_dir_all(p.path().join("scenes")).unwrap();
    std::fs::write(
        p.path().join("prefabs/grey/house.prefab.ron"),
        r#"(version: 15, root: (name: "house", children: [
            (name: "base", prefab: Some((path: "prefabs/grey/footing")),
             kit: Some((kit: "kits/grey", part: "footing")))]))"#,
    )
    .unwrap();
    let house = |name: &str, y: f32| {
        format!(
            "(name: \"{name}\", transform: (pos: (0.0, {y:.1}, 0.0), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0)), prefab: Some((path: \"prefabs/grey/house\"))),"
        )
    };
    let ground = "(name: \"floor\", tags: [\"ground\"], \
                  transform: (pos: (0.0, -0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
                  collider: Some((shape: Box(size: (12.0, 1.0, 12.0))))),";
    let scene = format!(
        "(version: 18, name: \"s\", entities: [{ground}{}{}])",
        house("down", 0.0),
        house("lifted", 6.0),
    );
    std::fs::write(p.path().join("scenes/s.scene.ron"), scene).unwrap();
    let o = xtask(p.path(), &["scene", "check", "scenes/s.scene.ron"]);
    let said = text(&o.stdout) + &text(&o.stderr);
    assert!(!o.status.success(), "{said}");
    assert!(
        said.contains("lifted/house/base: the foundation floats"),
        "{said}"
    );
    assert!(
        !said.contains("down/house/base: the foundation floats"),
        "{said}"
    );
}

/// The engine's own kit, the one of the acceptance criteria: 12 to 20 original
/// parts that pass on every platform, and a level built from them.
#[test]
fn the_old_town_kit_passes_and_its_scene_checks() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(args)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask")
    };
    let o = run(&["kit", "check", "old_town", "--json"]);
    let report: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(report["errors"], 0, "{:#?}", errors(&report));
    assert_eq!(report["warnings"], 0, "{report:#}");
    assert!(o.status.success());
    let o = run(&["kit", "list", "--json"]);
    let list: Value = serde_json::from_slice(&o.stdout).unwrap();
    let kits = list["kits"].as_array().unwrap();
    let town = kits.iter().find(|k| k["name"] == "old_town").unwrap();
    let parts = town["parts"].as_u64().unwrap();
    assert!((12..=20).contains(&parts), "{parts}");
    let o = run(&["scene", "check", "scenes/old_town_kit.scene.ron"]);
    let said = text(&o.stdout) + &text(&o.stderr);
    assert!(o.status.success() && !said.contains("warning"), "{said}");
}
