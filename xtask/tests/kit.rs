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
fn a_kit_naming_a_palette_the_project_lacks_fails() {
    let p = project(Mutation::None);
    let file = p.path().join("kits/grey.kit.ron");
    let kit = std::fs::read_to_string(&file).unwrap();
    let kit = kit.replacen("footprint:", "palette: \"surfaces/none\", footprint:", 1);
    std::fs::write(&file, kit).unwrap();
    let o = xtask(p.path(), &["kit", "check", "grey", "--json"]);
    let report: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(!o.status.success());
    let errors = errors(&report);
    assert!(
        errors
            .iter()
            .any(|(part, m)| part == "kit" && m.contains("`palette`") && m.contains("none")),
        "{errors:#?}"
    );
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

/// A four-sided house's footings and walls on a 20 degree slope.
const ON_A_SLOPE: &str = r#"(version: 18, name: "slope", entities: [
    (name: "hill", tags: ["ground"],
     transform: (pos: (0.0, 2.185, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     collider: Some((shape: Ramp(size: (12.0, 4.37, 12.0), dir: PosX)))),
    (name: "north_base",
     transform: (pos: (0.0, 3.0, -1.5), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/footing")),
     kit: Some((kit: "kits/grey", part: "footing"))),
    (name: "north_wall",
     transform: (pos: (0.0, 3.0, -1.5), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/wall_a")),
     kit: Some((kit: "kits/grey", part: "wall")),
     loosen: Some((seed: 1, turn: 20.0, offset: 0.5, scale: 0.2))),
    (name: "south_base",
     transform: (pos: (0.0, 3.0, 1.5), rot: (0.0, 180.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/footing")),
     kit: Some((kit: "kits/grey", part: "footing"))),
    (name: "south_wall",
     transform: (pos: (0.0, 3.0, 1.5), rot: (0.0, 180.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/wall_door")),
     kit: Some((kit: "kits/grey", part: "wall_door"))),
    (name: "east_base",
     transform: (pos: (1.5, 3.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/footing")),
     kit: Some((kit: "kits/grey", part: "footing"))),
    (name: "east_wall",
     transform: (pos: (1.5, 3.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/wall_b")),
     kit: Some((kit: "kits/grey", part: "wall"))),
    (name: "west_base",
     transform: (pos: (-1.5, 3.0, 0.0), rot: (0.0, -90.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/footing")),
     kit: Some((kit: "kits/grey", part: "footing"))),
    (name: "west_wall",
     transform: (pos: (-1.5, 3.0, 0.0), rot: (0.0, -90.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/grey/wall_a")),
     kit: Some((kit: "kits/grey", part: "wall"))),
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
    assert!(said.contains("north_wall: `loosen` cut to"), "{said}");
    let (ok, said) = on(Mutation::Foundation);
    assert!(!ok, "{said}");
    for side in ["west_base", "north_base", "south_base"] {
        assert!(
            said.contains(&format!("{side}: the foundation floats"))
                && said.contains("above the ground"),
            "{side}: {said}"
        );
    }
    assert!(
        !said.contains("east_base: the foundation floats"),
        "the uphill side sits in the hill: {said}"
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
    let street = kits.iter().find(|k| k["name"] == "old_street").unwrap();
    assert_eq!(street["parts"].as_u64().unwrap(), 25, "{street}");
    assert_eq!(
        street["runs"],
        serde_json::json!(["retaining_wall", "garden_wall"])
    );
    let o = run(&["kit", "check", "old_street", "--json"]);
    let street_report: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(street_report["errors"], 0, "{:#?}", errors(&street_report));
    assert!(o.status.success(), "{street_report:#}");
    let o = run(&["scene", "check", "scenes/old_town_kit.scene.ron"]);
    let said = text(&o.stdout) + &text(&o.stderr);
    assert!(o.status.success() && !said.contains("warning"), "{said}");
}

/// A kit of one part, the engine's trim doorway (issue #369) with its layout
/// and sheets, and `extra` fields of the kit.
fn doorway_kit(extra: &str) -> tempfile::TempDir {
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let copy = |from: &str, to: &str| {
        let to = dir.path().join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(root().join(from), to).unwrap_or_else(|e| panic!("{from}: {e}"));
    };
    copy(
        "assets/trims/doorway.trim.ron",
        "assets/trims/doorway.trim.ron",
    );
    copy(
        "assets/shared/models/trim_doorway.glb",
        "assets/shared/models/trim_doorway.glb",
    );
    for png in ["stone", "wood", "doorway_n"] {
        copy(
            &format!("assets/shared/trims/{png}.png"),
            &format!("assets/shared/trims/{png}.png"),
        );
    }
    write(
        "trino.toml",
        "[project]\nname = \"door\"\ntitle = \"Door\"\ndescription = \"A trim kit\"\n\
         author = \"\"\nplatforms = [\"pc\"]\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[sprites.trim_stone]\nfile = \"trims/stone.png\"\n\n\
         [sprites.trim_wood]\nfile = \"trims/wood.png\"\n\n\
         [sprites.trim_doorway_n]\nfile = \"trims/doorway_n.png\"\nkind = \"normal\"\n\
         mipmaps = true\n\n\
         [models.trim_doorway]\nfile = \"models/trim_doorway.glb\"\n\
         texture = \"sprites/trim_stone\"\n",
    );
    write(
        "prefabs/door.prefab.ron",
        "(version: 9, root: (name: \"door\", model: Some((path: \"models/trim_doorway\"))))\n",
    );
    write(
        "kits/door.kit.ron",
        &format!(
            "(footprint: (6.0, 6.0, 6.0), snap: 1.5, foundation: 0.0, {extra}\n \
             parts: [(name: \"door\", kind: \"wall\", prefabs: [\"prefabs/door\"])])\n"
        ),
    );
    dir
}

/// The warnings and errors of `kit check door`, without the part's socket
/// warning.
fn doorway_problems(dir: &Path) -> (bool, Vec<(String, String)>) {
    doorway_checked(dir, &[])
}

/// [`doorway_problems`] with more of `kit check`'s flags.
fn doorway_checked(dir: &Path, flags: &[&str]) -> (bool, Vec<(String, String)>) {
    let args = [&["kit", "check", "door", "--json"], flags].concat();
    let o = xtask(dir, &args);
    let report: Value = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)));
    let problems = report["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let s = |k: &str| p[k].as_str().unwrap().to_string();
            (s("level"), s("message"))
        })
        .filter(|(_, m)| !m.contains("snap."))
        .collect();
    (o.status.success(), problems)
}

/// `texel_density` and `trims` (issues #363, #369) are checked: the doorway
/// holds them, and each broken on purpose is told.
#[test]
fn a_kits_texel_density_and_trims_are_checked() {
    let good = doorway_kit("texel_density: 256, trims: \"doorway\",");
    assert_eq!(doorway_problems(good.path()), (true, Vec::new()));

    // A relief strip moves points and keeps their UVs: the sheets are held to
    // the mesh as authored, so a relieved part is told nothing new.
    let relieved = doorway_kit("texel_density: 256, trims: \"doorway\",");
    let assets = relieved.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/sprites")).unwrap();
    std::fs::copy(
        root().join("assets/shared/sprites/brick.png"),
        assets.join("shared/sprites/stone_h.png"),
    )
    .unwrap();
    std::fs::create_dir_all(assets.join("materials")).unwrap();
    std::fs::write(
        assets.join("materials/stone.material.ron"),
        "(version: 1, maps: (height: \"sprites/stone_h\", relief_mm: 60))",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(assets.join("manifest.toml")).unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        manifest
            + "relief_edges = { material = \"materials/stone\", width = 0.1, divisions = 4 }\n\
               [sprites.stone_h]\nfile = \"sprites/stone_h.png\"\nkind = \"height\"\n",
    )
    .unwrap();
    assert_eq!(doorway_problems(relieved.path()), (true, Vec::new()));

    // Made for a quarter of what its pictures give.
    let dense = doorway_kit("texel_density: 64,");
    let (ok, problems) = doorway_problems(dense.path());
    assert!(ok, "a density is a warning: {problems:?}");
    assert!(
        problems.iter().any(|(level, m)| level == "warning"
            && m.contains("part `door`")
            && m.contains("sprites/trim_stone 512x512")
            && m.contains("over the kit's texel_density 64")),
        "{problems:?}"
    );

    // A console alone holds no density, and says so.
    for platform in ["n64", "web"] {
        let (ok, problems) = doorway_checked(dense.path(), &["--platform", platform]);
        assert!(ok, "{platform}: {problems:?}");
        assert!(
            problems.iter().any(|(level, m)| level == "warning"
                && m.contains("`texel_density`")
                && m.contains("not checked without `pc`"))
                && !problems.iter().any(|(_, m)| m.contains("over the kit's")),
            "{platform}: {problems:?}"
        );
    }

    // A layout whose strips are half as high: faces lie across two of them.
    let moved = doorway_kit("trims: \"trims/doorway\",");
    let layout = moved.path().join("assets/trims/doorway.trim.ron");
    let halved = std::fs::read_to_string(&layout)
        .unwrap()
        .replace("y: 0, h: 128", "y: 0, h: 64")
        .replace("y: 128, h: 128", "y: 64, h: 64")
        .replace("y: 256, h: 128", "y: 128, h: 64")
        .replace("y: 384, h: 64", "y: 192, h: 64");
    std::fs::write(&layout, halved).unwrap();
    let (ok, problems) = doorway_problems(moved.path());
    assert!(!ok, "{problems:?}");
    assert!(
        problems.iter().any(|(level, m)| level == "error"
            && m.contains("part `door`")
            && m.contains("trim `doorway`")
            && m.contains("face ")),
        "{problems:?}"
    );

    // A layout nobody wrote.
    let missing = doorway_kit("trims: \"window\",");
    let (ok, problems) = doorway_problems(missing.path());
    assert!(!ok);
    assert!(
        problems.iter().any(|(level, m)| level == "error"
            && m.contains("no layout `window`")
            && m.contains("doorway")),
        "{problems:?}"
    );
}

/// Walls the Blender `age` helper bent (`cargo xtask blender arch-smoke`
/// exports them and runs this same check on its own): aged with their borders
/// locked they join, with nothing locked `kit check` refuses the join (the
/// bent ends reach into each other and z-fight).
#[test]
fn aged_pieces_join_only_with_their_borders_locked() {
    let from = root().join("xtask/tests/data/kit_aged");
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let mut open = vec![PathBuf::new()];
    while let Some(rel) = open.pop() {
        for entry in std::fs::read_dir(from.join(&rel)).unwrap() {
            let entry = entry.unwrap();
            let file = rel.join(entry.file_name());
            if entry.path().is_dir() {
                std::fs::create_dir_all(dir.path().join(&file)).unwrap();
                open.push(file);
            } else {
                std::fs::copy(entry.path(), dir.path().join(&file)).unwrap();
            }
        }
    }
    let of = |kit: &str| {
        let o = xtask(dir.path(), &["kit", "check", kit, "--json"]);
        let report: Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)));
        (o.status.success(), errors(&report))
    };
    let (ok, errors_) = of("aged");
    assert!(ok, "{errors_:#?}");
    let (ok, errors_) = of("open");
    assert!(!ok, "nothing locked passed");
    assert!(
        errors_
            .iter()
            .any(|(part, m)| part == "wall" && m.contains("where `wall.side` meets `wall.side`")),
        "{errors_:#?}"
    );
}
