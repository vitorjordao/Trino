//! `cargo xtask physics check|query|layers` through the real binary (issue
//! #66): what an agent runs after writing colliders by hand — against the
//! physics playground the repo ships and a fixture with one of each
//! problem.

use std::path::PathBuf;
use std::process::{Command, Output};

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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}\n{}", text(&o.stdout), text(&o.stderr)))
}

const PLAYGROUND: &str = "scenes/physics_playground.scene.ron";

#[test]
fn check_counts_the_playground_and_its_budget() {
    let o = xtask(&["physics", "check", PLAYGROUND, "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let r = json(&o);
    assert_eq!(r["ok"], true);
    let s = &r["scenes"][0];
    assert_eq!(s["one_way"], 1);
    assert_eq!(s["ramps"], 2);
    assert_eq!(s["meshes"][0]["model"], "models/rock");
    assert_eq!(s["meshes"][0]["triangles"], 28);
    assert_eq!(s["triggers"][0], "goal-zone");
    let step = s["characters"][0]["step_height"].as_f64().unwrap();
    assert!((step - 0.3).abs() < 1e-6, "{step}");
    let n64 = s["budget"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["platform"] == "n64")
        .unwrap();
    assert_eq!(
        (n64["collision_tris"].as_u64(), n64["fits"].as_bool()),
        (Some(28), Some(true))
    );
    let issues = s["issues"].as_array().unwrap();
    assert!(
        issues
            .iter()
            .any(|i| i["level"] == "info" && i["message"].as_str().unwrap().contains("ramp-50")),
        "{issues:?}"
    );
    // The text form says the same in a line.
    let o = xtask(&["physics", "check", PLAYGROUND]);
    assert!(text(&o.stdout).contains("2 ramp(s), 1 mesh collider(s) (28 triangles)"));
}

#[test]
fn check_reports_each_problem_and_fails() {
    let o = xtask(&[
        "physics",
        "check",
        "xtask/tests/physics_fixtures/problems.scene.ron",
        "--json",
    ]);
    assert!(!o.status.success());
    let r = json(&o);
    assert_eq!(r["ok"], false);
    let messages: Vec<(String, String)> = r["scenes"][0]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["level"].as_str().unwrap().to_string(),
                i["message"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let has =
        |level: &str, part: &str| messages.iter().any(|(l, m)| l == level && m.contains(part));
    assert!(
        has("warning", "`floor` and `sunk-crate` overlap"),
        "{messages:?}"
    );
    assert!(
        has("error", "trigger `Entity 3` has no name"),
        "{messages:?}"
    );
    assert!(has("error", "no collision layer `ghosts`"), "{messages:?}");
    assert!(
        has(
            "error",
            "mesh collider `models/crate` has no baked collision"
        ),
        "{messages:?}"
    );
}

const TURNED: &str = "xtask/tests/physics_fixtures/turned.scene.ron";

const QUARTERS: &str = "xtask/tests/physics_fixtures/turned_quarters.scene.ron";

/// A box repeats every 90° and is stored folded to ±45°: the check shows the
/// angle as authored, and the stored one when it differs (a 60° box used to
/// read -30.0°).
#[test]
fn check_shows_the_authored_angle_of_a_box_turned_past_45_degrees() {
    let o = xtask(&["physics", "check", QUARTERS, "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let r = json(&o);
    let s = &r["scenes"][0];
    let angles = |name: &str| {
        let c = s["colliders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["entity"] == name)
            .unwrap_or_else(|| panic!("no collider {name}: {s}"))
            .clone();
        (
            c["yaw_deg"].as_f64().unwrap(),
            c["yaw_stored_deg"].as_f64().unwrap(),
        )
    };
    for (name, authored, stored) in [
        ("beam-60", 60.0, -30.0),
        ("beam-140", 140.0, -40.0),
        ("beam-minus-110", -110.0, -20.0),
        ("beam-30", 30.0, 30.0),
    ] {
        let (a, st) = angles(name);
        assert!((a - authored).abs() < 0.1, "{name}: authored {a}");
        assert!((st - stored).abs() < 0.1, "{name}: stored {st}");
    }
    let o = xtask(&["physics", "check", QUARTERS]);
    let out = text(&o.stdout);
    assert!(
        out.contains("yawed: `beam-60` 60.0° (stored as -30.0°"),
        "{out}"
    );
    assert!(
        out.contains("yawed: `beam-minus-110` -110.0° (stored as -20.0°"),
        "{out}"
    );
    // A turn the fold left alone is one number.
    assert!(out.contains("yawed: `beam-30` 30.0°\n"), "{out}");
    let infos: Vec<&str> = s["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["message"].as_str())
        .collect();
    assert!(
        infos
            .iter()
            .any(|m| m.contains("`beam-60` is turned 60.0° (stored as -30.0°")),
        "{infos:?}"
    );
    assert!(
        !infos.iter().any(|m| m.contains("-30.0° about")),
        "{infos:?}"
    );
}

#[test]
fn check_reports_each_colliders_path() {
    let o = xtask(&["physics", "check", TURNED, "--json"]);
    // Warnings do not fail the check, as for every warning today.
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let r = json(&o);
    assert_eq!(r["ok"], true);
    let s = &r["scenes"][0];
    assert_eq!(
        (s["paths"]["yawed"].as_u64(), s["paths"]["bounds"].as_u64()),
        (Some(3), Some(2))
    );
    let path_of = |name: &str| {
        s["colliders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["entity"] == name)
            .unwrap_or_else(|| panic!("no collider {name}: {s}"))
            .clone()
    };
    let beam = path_of("beam-30");
    assert_eq!(beam["path"], "yawed");
    assert!(
        (beam["yaw_deg"].as_f64().unwrap() - 30.0).abs() < 0.5,
        "{beam}"
    );
    // A turned trigger and a turned one-way box are yawed too.
    assert_eq!(path_of("zone-45")["path"], "yawed");
    assert_eq!(path_of("deck-20")["path"], "yawed");
    assert_eq!(path_of("tilted-16")["reason"], "tilted");
    assert_eq!(path_of("ramp-30")["reason"], "ramp_off_axis");
    let issues = s["issues"].as_array().unwrap();
    let count = |level: &str, part: &str| {
        issues
            .iter()
            .filter(|i| i["level"] == level && i["message"].as_str().unwrap().contains(part))
            .count()
    };
    assert_eq!(
        count("warning", "collides as its bounding box"),
        2,
        "{issues:?}"
    );
    assert_eq!(
        count("info", "exact in rays, casts, overlaps and triggers"),
        3,
        "{issues:?}"
    );
    // The text form names each yawed and bounds collider.
    let o = xtask(&["physics", "check", TURNED]);
    let out = text(&o.stdout);
    assert!(out.contains("paths: bounds 2, yawed 3"), "{out}");
    assert!(out.contains("yawed: `beam-30` 30.0°"), "{out}");
    assert!(out.contains("bounds: `tilted-16` (tilted)"), "{out}");
}

#[test]
fn turned_solids_overlap_by_their_footprints_not_their_bounds() {
    let o = xtask(&[
        "physics",
        "check",
        "xtask/tests/physics_fixtures/turned_overlap.scene.ron",
        "--json",
    ]);
    let r = json(&o);
    let messages: Vec<&str> = r["scenes"][0]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["message"].as_str().unwrap())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`diag` and `along` overlap")),
        "{messages:?}"
    );
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("`diag` and `across` overlap")),
        "{messages:?}"
    );
}

#[test]
fn queries_answer_with_turned_boxes() {
    let q = |args: &[&str]| {
        let mut all = vec!["physics", "query", TURNED];
        all.extend_from_slice(args);
        all.push("--json");
        let o = xtask(&all);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        json(&o)
    };
    // A ray along X at mid height meets the 30° beam's long face at x = -1,
    // not its bounds at x = -2.5 (and not its end face).
    let r = q(&["--ray", "-5,1,0", "1,0,0"]);
    assert_eq!(r["hit"]["entity"], "beam-30");
    assert_eq!(r["hit"]["kind"], "yawed");
    let t = r["hit"]["t"].as_f64().unwrap();
    assert!((t - 4.0).abs() < 5e-3, "{r}");
    let (nx, nz) = (
        r["hit"]["normal"][0].as_f64().unwrap(),
        r["hit"]["normal"][2].as_f64().unwrap(),
    );
    assert!((nx + 0.5).abs() < 5e-3 && (nz + 0.866).abs() < 5e-3, "{r}");
    // A capsule inside the beam's long face is pushed out along it.
    let r = q(&["--penetration", "capsule:0.3,1.2", "-0.5,1,0.6"]);
    assert_eq!(r["contacts"].as_array().unwrap().len(), 1, "{r}");
    let d = &r["deepest"];
    assert_eq!(
        (d["entity"].as_str(), d["kind"].as_str()),
        (Some("beam-30"), Some("yawed"))
    );
    assert!((d["depth"].as_f64().unwrap() - 0.53).abs() < 5e-3, "{r}");
    assert!((d["normal"][0].as_f64().unwrap() - 0.5).abs() < 5e-3, "{r}");
    // Clear of everything: no contact.
    let r = q(&["--penetration", "sphere:0.3", "-20,1,0"]);
    assert!(
        r["deepest"].is_null() && r["contacts"].as_array().unwrap().is_empty(),
        "{r}"
    );
    // The 45° trigger answers for its footprint: (12.3, 1, 0.3) is inside,
    // (13, 1, 0) is only in its bounds.
    for (at, inside) in [("12.3,1,0.3", true), ("13.0,1,0.0", false)] {
        let r = q(&["--overlap", at, "0.1,0.5,0.1"]);
        assert_eq!(
            !r["triggers"].as_array().unwrap().is_empty(),
            inside,
            "{at}: {r}"
        );
    }
    // The text form of a penetration.
    let o = xtask(&[
        "physics",
        "query",
        TURNED,
        "--penetration",
        "capsule:0.3,1.2",
        "-0.5,1,0.6",
    ]);
    assert!(
        text(&o.stdout).contains("1 contact(s), deepest `beam-30` (yawed)"),
        "{}",
        text(&o.stdout)
    );
}

#[test]
fn queries_answer_like_the_engine() {
    let q = |args: &[&str]| {
        let mut all = vec!["physics", "query", PLAYGROUND];
        all.extend_from_slice(args);
        all.push("--json");
        let o = xtask(&all);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        json(&o)
    };
    // Down onto the 30° ramp: its slope's normal.
    let r = q(&["--ray", "-7,10,-4", "0,-1,0"]);
    assert_eq!(r["hit"]["entity"], "ramp-30");
    assert_eq!(r["hit"]["kind"], "ramp");
    let ny = r["hit"]["normal"][1].as_f64().unwrap();
    assert!((ny - 30f64.to_radians().cos()).abs() < 1e-3, "{r}");
    // Onto the dome's triangles.
    let r = q(&["--ray", "-6,10,6.5", "0,-1,0"]);
    assert_eq!(
        (r["hit"]["entity"].as_str(), r["hit"]["kind"].as_str()),
        (Some("dome"), Some("mesh"))
    );
    // A character dropped on the 50° ramp slides off its low end (+Z) to
    // the ground.
    let r = q(&["--drop", "-1,6,-5"]);
    assert_eq!(r["ground"]["entity"], "ground");
    assert!(r["feet"][2].as_f64().unwrap() > -3.6, "{r}");
    // One dropped on the stairs stands on a step; on the one-way, on top.
    let r = q(&["--drop", "5,3,-2.4", "--character", "0.3,1.7,45,0.3"]);
    assert!(
        r["ground"]["entity"]
            .as_str()
            .unwrap()
            .starts_with("stairs/step-"),
        "{r}"
    );
    let r = q(&["--drop", "9.5,4,-1.5"]);
    assert_eq!(r["ground"]["kind"], "one_way");
    // The goal zone is a trigger, not a solid.
    let r = q(&["--overlap", "1.5,1,9", "0.3,0.3,0.3"]);
    assert_eq!(r["triggers"][0], "goal-zone");
    assert!(r["solids"].as_array().unwrap().is_empty());
    // A box cast toward the 30° ramp stops on its wedge (#115: exact).
    let r = q(&["--cast", "box:0.3,0.3,0.3", "-7,0.6,4", "-7,0.6,-10"]);
    assert_eq!(r["hit"]["entity"], "ramp-30");
    // Casts land on the dome's triangles (#115), and on the ramp's slope
    // where its box would have stopped them higher.
    let r = q(&["--cast", "capsule:0.3,1.4", "-6,5,6.5", "-6,-1,6.5"]);
    assert_eq!(
        (r["hit"]["entity"].as_str(), r["hit"]["kind"].as_str()),
        (Some("dome"), Some("mesh"))
    );
    assert!(r["hit"]["triangle"].is_u64());
    let r = q(&["--cast", "sphere:0.25", "-7,5,-5", "-7,-1,-5"]);
    assert_eq!(r["hit"]["entity"], "ramp-30");
    assert!(r["hit"]["normal"][1].as_f64().unwrap() < 0.9, "{r}");
    // The fixed-point controller stands on the dome's fixed-point mesh
    // where the f32 one does (within a step of Q16.16).
    let a = q(&["--drop", "-6,4,6.5"]);
    let b = q(&["--drop", "-6,4,6.5", "--fixed"]);
    assert_eq!(b["fixed_point"], true);
    assert_eq!(a["ground"]["entity"], b["ground"]["entity"]);
    let (ya, yb) = (
        a["feet"][1].as_f64().unwrap(),
        b["feet"][1].as_f64().unwrap(),
    );
    assert!((ya - yb).abs() < 1e-3, "{ya} vs {yb}");
    // Bad arguments say what is wrong.
    let o = xtask(&["physics", "query", PLAYGROUND, "--ray", "1,2", "0,-1,0"]);
    assert!(!o.status.success() && text(&o.stderr).contains("expected x,y,z"));
}

#[test]
fn cells_stream_their_physics() {
    // The interior: a part per room and the outer walls in none, and the
    // bytes its baked physics section (TSCN v10) takes.
    let o = xtask(&["physics", "check", "scenes/interior.scene.ron", "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let s = &json(&o)["scenes"][0];
    let cells = s["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 4);
    assert_eq!(cells[1]["cell"], 1);
    assert_eq!(cells[1]["triggers"], 1);
    assert!(cells[3]["cell"].is_null() && cells[3]["solids"] == 4);
    assert!(s["section_bytes"].as_u64().unwrap() > 0);
    // Room B's floor holds a body only while its cell is loaded.
    let drop = |cells: &str| {
        let o = xtask(&[
            "physics",
            "query",
            "scenes/interior.scene.ron",
            "--drop",
            "12,2,4",
            "--cells",
            cells,
            "--json",
        ]);
        assert!(o.status.success(), "{}", text(&o.stderr));
        json(&o)
    };
    assert_eq!(drop("0b001")["on_ground"], false);
    let r = drop("0b011");
    assert_eq!(
        (r["on_ground"].as_bool(), r["ground"]["entity"].as_str()),
        (Some(true), Some("room-b/floor"))
    );
    // The trigger pad answers only with its room loaded.
    let pad = |cells: &str| {
        let o = xtask(&[
            "physics",
            "query",
            "scenes/interior.scene.ron",
            "--overlap",
            "12,1,4",
            "0.3,0.3,0.3",
            "--cells",
            cells,
            "--json",
        ]);
        json(&o)["triggers"].as_array().unwrap().len()
    };
    assert_eq!((pad("1"), pad("3")), (0, 1));
}

#[test]
fn layers_print_and_edit_the_matrix() {
    let dir = root().join("target/test-projects/physics-layers");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"layers\"\ntitle = \"Layers\"\n\n[n64]\npackage = \"layers\"\n\n\
         [3ds]\npackage = \"layers\"\nbin = \"layers\"\n",
    )
    .unwrap();
    let p = dir.to_str().unwrap();
    let run = |args: &[&str]| {
        let mut all = vec!["physics", "layers"];
        all.extend_from_slice(args);
        all.extend(["--project", p]);
        xtask(&all)
    };
    // No file: one `world` layer.
    let r = json(&run(&["--json"]));
    assert_eq!(r["layers"][0]["name"], "world");
    assert!(run(&["add", "player"]).status.success());
    assert!(run(&["add", "pickup"]).status.success());
    assert!(run(&["set", "player", "pickup", "off"]).status.success());
    let r = json(&run(&["--json"]));
    assert_eq!(r["layers"][1]["mask"], 0b011);
    assert_eq!(r["layers"][2]["mask"], 0b101);
    let file = std::fs::read_to_string(dir.join("assets/physics.ron")).unwrap();
    assert!(file.contains("(\"pickup\", \"player\")"), "{file}");
    assert!(!run(&["set", "player", "ghosts", "on"]).status.success());
    assert!(run(&["remove", "pickup"]).status.success());
    let r = json(&run(&["--json"]));
    assert_eq!(r["layers"].as_array().unwrap().len(), 2);
    assert!(r["ignore"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Issue #381: `check` and `query` answer for the platform asked, and
/// `check` names an entity whose collider a console has lost. A variant that
/// only hides an entity keeps it (ADR 0009 §1).
#[test]
fn a_platform_answers_with_its_own_colliders() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join("assets/manifest.toml"), "version = 1\n").unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"p\"\ntitle = \"P\"\nplatforms = [\"pc\", \"n64\"]\n\n\
         [n64]\npackage = \"p\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scenes/yard.scene.ron"),
        r#"(version: 11, name: "yard", entities: [
            (name: "ground", collider: Some((shape: Box(size: (8.0, 0.2, 8.0)))),
             platforms: (n64: Some((disabled: true)), n3ds: Some((disabled: true)))),
            (name: "shelf", transform: (pos: (0.0, 2.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
             collider: Some((shape: Box(size: (1.0, 0.2, 1.0)))),
             platforms: (n64: Some((visible: Some(false))))),
        ])"#,
    )
    .unwrap();
    let p = dir.to_str().unwrap();
    let scene = "scenes/yard.scene.ron";
    let run = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--json", "--project", p]);
        let o = xtask(&all);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        json(&o)
    };
    let warnings = |r: &serde_json::Value| -> Vec<String> {
        let all = r["scenes"][0]["issues"].as_array().unwrap().iter();
        all.filter(|i| i["level"] == "warning")
            .map(|i| i["message"].as_str().unwrap().to_string())
            .collect()
    };

    // The PC's level, and what the consoles the project builds have lost
    // (the 3DS is not one of them).
    let r = run(&["physics", "check", scene]);
    assert_eq!(r["scenes"][0]["platform"], "pc");
    assert_eq!(r["scenes"][0]["solids"], 2);
    let w = warnings(&r);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].starts_with("`ground`: its collider is on the PC and not on N64, N64+Pak"),
        "{w:?}"
    );

    let r = run(&["physics", "check", scene, "--platform", "n64"]);
    assert_eq!(r["scenes"][0]["platform"], "n64");
    assert_eq!(r["scenes"][0]["solids"], 1, "the hidden shelf stays solid");
    assert_eq!(r["scenes"][0]["budget"].as_array().unwrap().len(), 1);
    assert!(warnings(&r)[0].contains("and not on N64:"), "{r}");

    let down = |x: &str, platform: &str| {
        let ray = ["--ray", x, "0,-1,0"];
        let mut args = vec!["physics", "query", scene, "--platform", platform];
        args.extend(ray);
        run(&args).to_string()
    };
    assert!(down("3,5,0", "pc").contains("ground"));
    assert!(!down("3,5,0", "n64").contains("ground"));
    assert!(down("0,5,0", "n64").contains("shelf"));
}
