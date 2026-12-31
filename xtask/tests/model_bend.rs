//! `cargo xtask model bend`, the deformation test (issue #393), through the
//! real binary: a declared model with its clips, a range of a project's own,
//! the sheet, the exit code of `--strict`, and what it says when it cannot.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn bend(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["model", "bend"])
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn json(args: &[&str]) -> Value {
    let o = bend(&[args, &["--json"]].concat());
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stderr)))
}

/// An elbow bent `deg` degrees.
fn elbow(dir: &Path, deg: f32) -> String {
    let path = dir.join("elbow.rom.ron");
    let text = format!(
        "(version: 1, joints: [(joint: \"leftLowerArm\", axis: Hinge, min_deg: 0.0, max_deg: {deg:.1}, kind: Bend)])\n"
    );
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

#[test]
fn a_declared_model_is_bent_through_its_clips() {
    let v = json(&["models/strider", "--clip", "walk"]);
    assert_eq!(v["platform"], "pc");
    assert_eq!(v["clips"].as_array().unwrap().len(), 1);
    assert_eq!(v["clips"][0]["name"], "walk");
    assert!(v["clips"][0]["frames"].as_u64().unwrap() > 5, "{v}");
    assert_eq!(v["crossfades"], 0);
    assert!(v["note"].as_str().unwrap().contains("push_joint_pose"));
    // The whole test: every clip and the fades between them.
    let v = json(&["models/strider", "--platform", "n64"]);
    assert_eq!(
        (v["platform"].as_str(), v["weights"].as_u64()),
        (Some("n64"), Some(1))
    );
    assert!(v["clips"].as_array().unwrap().len() > 3);
    assert!(
        v["crossfades"].as_u64().unwrap() > 100,
        "{}",
        v["crossfades"]
    );
    // It names its joints its own way, and the report says so.
    assert!(
        v["warnings"].to_string().contains("humanoid.rom.ron"),
        "{}",
        v["warnings"]
    );
}

#[test]
fn a_range_of_its_own_a_sheet_and_strict() {
    let dir = tempfile::tempdir().unwrap();
    let range = elbow(dir.path(), 150.0);
    let sheet = dir.path().join("out/sheet.png");
    let sheet_arg = sheet.display().to_string();
    let file = "assets/shared/models/lamplighter/lamplighter.glb";
    let args = [file, "--range", &range, "--sheet", &sheet_arg];
    let o = bend(&args);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "a fault is a report, not an error: {text}"
    );
    assert!(
        text.contains("leftLowerArm") && text.contains("FAIL") && text.contains("->"),
        "{text}"
    );
    assert!(!text.contains("clip `"), "the range alone: {text}");
    let png = std::fs::read(&sheet).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    let o = bend(&[&args[..], &["--strict"]].concat());
    assert!(!o.status.success(), "--strict");

    let gentle = elbow(dir.path(), 4.0);
    let o = bend(&[file, "--range", &gentle, "--strict"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn lamplighter_passes_on_every_target() {
    for (model, platform) in [
        ("models/lamplighter", "pc"),
        ("models/lamplighter", "web"),
        ("models/lamplighter_3ds", "3ds"),
        ("models/lamplighter_n64", "n64"),
        ("models/lamplighter_n64_far", "n64"),
    ] {
        let o = bend(&[model, "--platform", platform, "--strict"]);
        let text = String::from_utf8_lossy(&o.stdout);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            o.status.success(),
            "{model} on {platform} failed --strict:\n{text}\n{err}"
        );
    }
}

/// Issue #398: the lamplighter's coat stays out of both upper and lower legs
/// through every clip and every crossfade, on both PC and 3DS.
#[test]
fn lamplighter_coat_clears_legs_through_clips_and_crossfades() {
    let pairs = [
        "--pair",
        "cloth_coat_*:leftUpperLeg",
        "--pair",
        "cloth_coat_*:rightUpperLeg",
        "--pair",
        "cloth_coat_*:leftLowerLeg",
        "--pair",
        "cloth_coat_*:rightLowerLeg",
    ];
    for (model, platform) in [
        ("models/lamplighter", "pc"),
        ("models/lamplighter_3ds", "3ds"),
    ] {
        let mut args = vec![model, "--platform", platform];
        args.extend_from_slice(&pairs);
        let v = json(&args);
        let clips = v["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 5, "{model} on {platform}: expected 5 clips");
        for c in clips {
            let name = c["name"].as_str().unwrap();
            let fails = c["failures"].as_array().unwrap();
            assert!(
                fails.is_empty(),
                "{model} on {platform}: clip `{name}` coat:legs failures: {fails:?}"
            );
        }
        assert!(
            v["crossfades"].as_u64().unwrap() >= 100,
            "{model} on {platform}: expected >= 100 crossfades"
        );
        let cf_fails = v["crossfade_failures"].as_array().unwrap();
        assert!(
            cf_fails.is_empty(),
            "{model} on {platform}: crossfade coat:legs failures: {cf_fails:?}"
        );
        // Also gate each clip's worst pair depth explicitly under 5 mm (default limit is 2 mm).
        for clip in ["idle", "walk", "run", "reach", "sit"] {
            let mut c_args = vec![model, "--platform", platform, "--clip", clip];
            c_args.extend_from_slice(&pairs);
            let cv = json(&c_args);
            for p in cv["pairs"].as_array().unwrap() {
                let depth_mm = p["depth"].as_f64().unwrap() * 1000.0;
                assert!(
                    depth_mm <= 5.0 && p["ok"].as_bool() == Some(true),
                    "{model} on {platform} clip `{clip}` {}->{}: {depth_mm:.2} mm ({p})",
                    p["part"],
                    p["into"]
                );
            }
        }
    }
}

#[test]
fn what_it_cannot_do_it_says() {
    for (args, why) in [
        (&["models/nobody"][..], "[models.nobody]"),
        (&["models/strider", "--clip", "swim"], "no clip `swim`"),
        (
            &["models/strider", "--clip", "walk", "--range"],
            "one or the other",
        ),
        (&["models/strider", "--pair", "coat"], "write a:b"),
        (&["models/strider", "--pair", "coat:hips"], "`coat`"),
        (&["models/strider", "--platform", "ps1"], "ps1"),
        (&["models/strider", "--loud"], "--loud"),
        (&[], "name a model"),
        (&["models/cube"], "no skeleton"),
    ] {
        let o = bend(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && err.contains(why), "{args:?}: {err}");
    }
}
