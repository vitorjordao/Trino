//! `cargo xtask scene shot --view <view> --probe x,y --json` (issue #362, ADR
//! 0119) through the real binary with no display: every view of a small
//! project, its values against the scene's own numbers.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_core::DebugView;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .env_remove("TRINO_VIEW")
        // (No display: what a machine of CI's has.)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("spawn xtask")
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A shot needs a GPU: skip without one, unless `TRINO_REQUIRE_GPU` is set.
fn gpu_missing(o: &Output) -> bool {
    let missing = !o.status.success() && said(o).contains("no GPU");
    assert!(
        !missing || std::env::var("TRINO_REQUIRE_GPU").is_err(),
        "{}",
        said(o)
    );
    missing
}

/// A box of 2 m whose front face is 4 m ahead of the camera, drawn by its
/// first lighter mesh, in a material with a shine.
fn project(name: &str) -> PathBuf {
    let dir = root().join("target/test-projects").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["assets/shared/models", "assets/materials", "scenes"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let shape = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (200, 100, 50, 255))";
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"views\"\ntitle = \"Views\"\n\n[n64]\npackage = \"v\"\n\n\
         [3ds]\npackage = \"v\"\nbin = \"v\"\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.near]\nfile = \"models/near.prim.ron\"\n\n\
         [models.far]\nfile = \"models/far.prim.ron\"\n",
    );
    write("assets/shared/models/near.prim.ron", shape);
    write("assets/shared/models/far.prim.ron", shape);
    write(
        "assets/materials/shiny.material.ron",
        "(version: 1, gloss: 51, metal: 102)",
    );
    write(
        "scenes/box.scene.ron",
        "(version: 7, name: \"box\", environment: (
            camera: (eye: (0.0, 0.0, -5.0), target: (0.0, 0.0, 0.0), fov: 60.0),
            light: (dir: (0.3, -0.7, 0.6), color: (255, 255, 255), ambient: 0.3,
                ambient_color: (255, 255, 255)),
         ), entities: [(name: \"box\", model: Some((
            path: \"models/near\", material: Some(\"materials/shiny\"),
            lod: [(distance: 3.0, path: Some(\"models/far\"))],
         )))])",
    );
    dir
}

fn numbers(v: &serde_json::Value) -> Vec<f64> {
    match v {
        serde_json::Value::Array(all) => all.iter().filter_map(|n| n.as_f64()).collect(),
        one => one.as_f64().into_iter().collect(),
    }
}

#[test]
fn every_view_answers_with_no_display() {
    let dir = project("view-cli");
    for view in DebugView::active() {
        let png = format!("target/{}.png", view.key());
        let args = [
            "scene",
            "shot",
            "scenes/box.scene.ron",
            "--view",
            view.key(),
            "--probe",
            "48,27",
            "--probe",
            "2,2",
            "--size",
            "96x54",
            "--out",
            &png,
            "--json",
        ];
        let o = xtask(&dir, &args);
        if gpu_missing(&o) {
            return;
        }
        assert!(o.status.success(), "{}: {}", view.key(), said(&o));
        // JSON and nothing else.
        let j: serde_json::Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{}: {e}: {}", view.key(), said(&o)));
        assert_eq!(j["view"], view.key());
        assert_eq!((&j["width"], &j["height"]), (&96.into(), &54.into()));
        assert!(dir.join(&png).is_file(), "{}", view.key());
        let (hit, sky) = (&j["probes"][0], &j["probes"][1]);
        assert_eq!((&hit["x"], &hit["y"]), (&48.into(), &27.into()));
        assert_eq!(sky["value"], serde_json::Value::Null, "{}", view.key());
        assert_eq!(sky["text"], "nothing", "{}", view.key());
        let painted = [200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0];
        let want: &[f64] = match view {
            DebugView::Base | DebugView::Masks => &painted,
            DebugView::Normals => &[0.0, 0.0, -1.0],
            DebugView::Depth => &[4.0],
            DebugView::Gloss => &[0.2],
            DebugView::Metal => &[0.4],
            DebugView::Occlusion | DebugView::Overdraw => &[1.0],
            // (No parallax on the box.)
            DebugView::Steps => &[0.0],
            DebugView::Lod => {
                assert_eq!(hit["value"], "LOD 1");
                continue;
            }
            DebugView::Batches => {
                assert_eq!(numbers(&hit["value"]).len(), 1, "{hit}");
                continue;
            }
            // (The face's diagonal goes through its middle or not, by how
            // the box was cut: only that it reads.)
            DebugView::Wire => {
                assert!((0.0..=1.0).contains(&numbers(&hit["value"])[0]), "{hit}");
                continue;
            }
            DebugView::Off => unreachable!(),
        };
        let got = numbers(&hit["value"]);
        assert_eq!(got.len(), want.len(), "{}: {hit}", view.key());
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 0.006, "{}: {hit}, not {want:?}", view.key());
        }
    }
}

#[test]
fn a_view_is_asked_for_by_name_and_says_what_it_can_not_do() {
    let dir = project("view-cli-errors");
    let shot = |extra: &[&str]| {
        let mut args = vec!["scene", "shot", "scenes/box.scene.ron"];
        args.extend(extra);
        xtask(&dir, &args)
    };
    // Nothing here needs a GPU: it is refused before one is asked for.
    for (args, why) in [
        (&["--view", "bogus"][..], "overdraw"),
        (&["--probe", "4,4"], "--view"),
        (&["--view", "depth", "--probe", "4"], "--probe 4"),
        (&["--view", "depth", "--range", "9"], "--range 9"),
    ] {
        let o = shot(args);
        assert!(!o.status.success(), "{args:?}");
        assert!(said(&o).contains(why), "{args:?}: {}", said(&o));
    }
    let o = shot(&["--view", "depth", "--size", "96x54", "--probe", "96,0"]);
    if gpu_missing(&o) {
        return;
    }
    assert!(
        !o.status.success() && said(&o).contains("96x54"),
        "{}",
        said(&o)
    );
    // A console's look has four of them.
    let o = shot(&["--platform", "n64", "--view", "normals"]);
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("base, masks, lod, wire"), "{}", said(&o));
    // For a person: the legend's range and the value in words.
    let args = ["--view", "depth", "--range", "2,8", "--size", "96x54"];
    let o = shot(&[&args[..], &["--probe", "48,27"]].concat());
    assert!(o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("48,27: 4.00 m"), "{}", said(&o));
    let o = shot(&[&args[..], &["--json"]].concat());
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(j["legend"][0]["label"], "2 m", "{j}");
    assert_eq!(j["legend"][1]["label"], "8 m", "{j}");
}
