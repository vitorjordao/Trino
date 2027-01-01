//! Texel density through the real binary (issue #363, ADR 0120): `model
//! inspect`, `scene check`, `scene budget` and `texture report` on a project
//! with `[art]`, and the same project without it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .arg("--project")
        .arg(project)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(o)))
}

/// A 1 m box (one repeat a metre) with a 64x64 checker, once in a scene at
/// scale 1, and `art` as the manifest's `[art]`.
fn project(dir: &Path, art: &str) {
    std::fs::create_dir_all(dir.join("assets/shared/models")).unwrap();
    std::fs::create_dir_all(dir.join("assets/shared/textures")).unwrap();
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(
        dir.join("assets/shared/models/cube.prim.ron"),
        "(shape: Box(size: (1.0, 1.0, 1.0)))",
    )
    .unwrap();
    let file = std::fs::File::create(dir.join("assets/shared/textures/check.png")).unwrap();
    let mut enc = png::Encoder::new(file, 64, 64);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            let v = if (i % 64 / 8 + i / 64 / 8) % 2 == 0 {
                230
            } else {
                40
            };
            [v, v, v, 255]
        })
        .collect();
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
    std::fs::write(
        dir.join("assets/manifest.toml"),
        format!(
            "version = 1\n{art}\n[sprites.check]\nfile = \"textures/check.png\"\n\
             formats = {{ n64 = \"auto\" }}\n\
             [models.cube]\nfile = \"models/cube.prim.ron\"\ntexture = \"sprites/check\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("scenes/room.scene.ron"),
        "(version: 12, name: \"room\", environment: (camera: (eye: (0.5, 0.5, 3.0), \
         target: (0.0, 0.5, 0.0), fov: 60.0)), entities: [(name: \"box\", transform: (pos: \
         (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \
         \"models/cube\")))])",
    )
    .unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"boxes\"\ntitle = \"Boxes\"\n\n[n64]\npackage = \"boxes\"\n\n\
         [3ds]\npackage = \"boxes\"\nbin = \"boxes\"\n",
    )
    .unwrap();
}

#[test]
fn a_declared_target_is_read_by_every_command() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dir = tmp.path();
    project(
        dir,
        "[art]\ntexel_density = { pc = 32 }\nmax_texture = { pc = 32 }\n\
         texture_budget_mb = { pc = 1.0 }\n",
    );

    let o = xtask(dir, &["model", "inspect", "models/cube"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("64x64: 64.0") && text(&o).contains("target 32: over"),
        "{}",
        text(&o)
    );

    let o = xtask(dir, &["scene", "check"]);
    assert!(o.status.success(), "warnings only: {}", text(&o));
    assert!(
        text(&o).contains("box (models/cube") && text(&o).contains("64 px/m"),
        "{}",
        text(&o)
    );

    let o = xtask(
        dir,
        &[
            "scene",
            "budget",
            "scenes/room.scene.ron",
            "--platform",
            "pc",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let doc = json(&o);
    let found = doc.to_string();
    assert!(found.contains("\"texel_density\""), "{found}");
    assert!(found.contains("\"verdict\":\"over\""), "{found}");

    let o = xtask(dir, &["texture", "report", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let doc = json(&o);
    assert_eq!(
        doc["art"]["over_max_texture"][0]["texture"], "sprites/check",
        "{doc}"
    );
    assert!(
        doc["art"]["budgets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["platform"] == "pc" && t["name"] == "boot"),
        "{doc}"
    );

    // Over the budget, the report fails and says which total.
    project(dir, "[art]\ntexture_budget_mb = { pc = 0.0001 }\n");
    let o = xtask(dir, &["texture", "report"]);
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("OVER"), "{}", text(&o));
}

#[test]
fn the_report_totals_and_sorts_by_memory_mips_included() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dir = tmp.path();
    project(dir, "");
    // The same pixels with a chain, last by name: as big on disk, bigger in
    // memory.
    let manifest = dir.join("assets/manifest.toml");
    let mut declared = std::fs::read_to_string(&manifest).unwrap();
    declared.push_str("[sprites.zmipped]\nfile = \"textures/check.png\"\nmipmaps = true\n");
    std::fs::write(manifest, declared).unwrap();

    let o = xtask(dir, &["texture", "report", "--platform", "pc", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let doc = json(&o);
    let of = |i: usize| &doc["textures"][i]["platforms"][0];
    assert_eq!(doc["textures"][0]["texture"], "sprites/zmipped", "{doc}");
    let memory = |i: usize| of(i)["memory_bytes"].as_u64().unwrap();
    assert!(memory(0) > memory(1), "{doc}");
    let total = memory(0) + memory(1);
    assert_eq!(doc["totals"][0]["memory_bytes"].as_u64(), Some(total));
    assert!(doc["note"].as_str().unwrap().contains("RGBA8"), "{doc}");

    let o = xtask(dir, &["texture", "report", "--platform", "pc"]);
    let out = text(&o);
    assert!(
        out.contains(&format!("{total} B in memory with mips")) && out.contains("decoded to RGBA8"),
        "{out}"
    );
}

#[test]
fn an_expanded_console_is_budgeted_with_its_own_variants() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dir = tmp.path();
    project(dir, "[art]\ntexel_density = { n64 = 32 }\n");
    let manifest = dir.join("assets/manifest.toml");
    let mut declared = std::fs::read_to_string(&manifest).unwrap();
    declared
        .push_str("[models.other]\nfile = \"models/cube.prim.ron\"\ntexture = \"sprites/check\"\n");
    std::fs::write(manifest, declared).unwrap();
    let scene = dir.join("scenes/room.scene.ron");
    let text_of = std::fs::read_to_string(&scene).unwrap().replace(
        "name: \"box\",",
        "name: \"box\", platforms: Some((n64_expanded: Some((model: Some(\"models/other\"))))),",
    );
    std::fs::write(scene, text_of).unwrap();

    let texel = |platform: &str| {
        let o = xtask(
            dir,
            &[
                "scene",
                "budget",
                "scenes/room.scene.ron",
                "--platform",
                platform,
                "--json",
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
        let found = json(&o).to_string();
        let at = found.find("\"texel_density\"").expect("a reading");
        found[at..].to_string()
    };
    assert!(texel("n64").contains("models/cube"));
    let expanded = texel("n64_expanded");
    assert!(expanded.contains("models/other"), "{expanded}");
}

#[test]
fn a_project_without_art_is_told_nothing() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dir = tmp.path();
    project(dir, "");
    for args in [
        vec!["model", "inspect", "models/cube"],
        vec!["scene", "check"],
        vec!["scene", "budget", "scenes/room.scene.ron"],
        vec!["texture", "report"],
    ] {
        let o = xtask(dir, &args);
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        let out = text(&o);
        for word in ["texel", "px/m", "max_texture", "budgets"] {
            assert!(!out.contains(word), "{args:?} says {word}: {out}");
        }
    }
}
