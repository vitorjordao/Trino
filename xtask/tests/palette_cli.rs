//! `cargo xtask palette list|inspect|check` through the real binary (issue
//! #367, ADR 0123), on a project of its own.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../../crates/asset-pipeline/tests/common/mod.rs"]
mod common;

use common::write_png;

fn xtask(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("palette")
        .args(args)
        .current_dir(project)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

fn write(project: &Path, file: &str, text: &str) {
    let path = project.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn palette_lists_inspects_and_checks_a_projects_palettes() {
    let project =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/palette-cli");
    let _ = std::fs::remove_dir_all(&project);
    write_png(
        &project.join("assets/shared/sprites/brick.png"),
        16,
        16,
        [180, 60, 30, 255],
    );
    write(
        &project,
        "trino.toml",
        "[project]\nname = \"wall\"\ntitle = \"Wall\"\nplatforms = [\"pc\"]\n",
    );
    write(
        &project,
        "assets/manifest.toml",
        "version = 1\n\
         [sprites.brick]\nfile = \"sprites/brick.png\"\npalette_only = true\n\
         [palettes.town]\nfile = \"surfaces/town.palette.ron\"\n",
    );
    write(
        &project,
        "assets/surfaces/town.palette.ron",
        r##"(
            version: 1,
            span_m: 1.0,
            entries: [(index: 3, name: "brick", color: "sprites/brick", tint: "walls")],
            tints: [(name: "walls", color: "#e8d9b0")],
        )"##,
    );

    let o = xtask(&project, &["list", "--json"]);
    assert!(o.status.success());
    let list = json(&o);
    let town = &list["palettes"][0];
    assert_eq!(town["palette"], "surfaces/town", "{list}");
    assert_eq!(town["surfaces"], 1, "{list}");
    assert_eq!(town["tints"][0], "walls", "{list}");

    let o = xtask(&project, &["inspect", "surfaces/town", "--json"]);
    assert!(o.status.success());
    let shown = json(&o);
    let brick = &shown["surfaces"][0];
    assert_eq!(brick["index"], 3, "{shown}");
    assert_eq!(brick["mean"], "#b43c1e", "{shown}");
    assert_eq!(shown["layers"], 2, "never one layer: {shown}");
    assert!(shown["texture_bytes"].as_u64().unwrap() > 0, "{shown}");
    let o = xtask(&project, &["inspect", "surfaces/town", "--platform", "n64"]);
    assert!(!o.status.success(), "the consoles have no arrays");

    let o = xtask(&project, &["check", "--json"]);
    assert!(o.status.success(), "{}", json(&o));
    std::fs::remove_file(project.join("assets/shared/sprites/brick.png")).unwrap();
    let o = xtask(&project, &["check", "--json"]);
    assert!(!o.status.success());
    let said = json(&o).to_string();
    assert!(said.contains("brick"), "{said}");
}
