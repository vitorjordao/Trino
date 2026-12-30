//! The standard humanoid from Blender to the engine (issue #395):
//! `tools/blender/rig_test.py` rigs an adult and a child on three tiers and
//! exports their clips; here the engine bakes, measures and plays them.
//!
//!   cargo test -p xtask --test blender_rig -- --ignored
//!
//! Without Blender it says so and passes.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use trino_asset_pipeline::anim::{ClipMetrics, Limits, clip_metrics, stance_drift};
use trino_asset_pipeline::{ModelOptions, bake_model, humanoid, joints};

#[path = "../../crates/asset-pipeline/tests/common/mod.rs"]
mod common;
use common::humanoid::{Body, upper_body_graph};

const BUILDS: [&str; 2] = ["adult", "child"];
const TIERS: [&str; 3] = ["full", "low", "parts"];
/// Meters a planted foot may slide, a frame and over the whole step.
const SLIDE: f32 = 0.01;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// `$TRINO_BLENDER`, `PATH`, `~/.local/opt/blender*`: where `cargo xtask
/// blender` looks.
fn blender() -> Option<PathBuf> {
    let exe = format!("blender{}", std::env::consts::EXE_SUFFIX);
    let mut at: Vec<PathBuf> = std::env::var_os("TRINO_BLENDER")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        at.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    let dirs = |d: &Path| -> Vec<PathBuf> {
        let list = std::fs::read_dir(d).into_iter().flatten().flatten();
        list.map(|e| e.path()).collect()
    };
    if let Some(home) = std::env::var_os("HOME") {
        for d in dirs(&Path::new(&home).join(".local/opt")) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("blender"))
            {
                at.push(d.join(&exe));
                at.extend(dirs(&d).into_iter().map(|s| s.join(&exe)));
            }
        }
    }
    at.into_iter().find(|p| p.is_file())
}

fn options(tier: &str) -> ModelOptions {
    ModelOptions {
        anim_fps: 30.0,
        smooth: tier != "parts",
        weights: if tier == "full" { 4 } else { 2 },
        ..ModelOptions::default()
    }
}

#[test]
#[ignore = "needs Blender"]
fn one_source_walks_on_every_tier_in_two_builds() {
    let Some(blender) = blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let out = root().join("target/blender_rig");
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(root().join("tools/blender/rig_test.py"))
        .arg("--")
        .arg(&out)
        .arg("--no-render")
        .output()
        .expect("start Blender");
    let said = String::from_utf8_lossy(&run.stdout);
    let report: Value = said
        .lines()
        .find_map(|l| l.strip_prefix("TRINO_BLENDER_SMOKE "))
        .map(|l| serde_json::from_str(l).unwrap())
        .unwrap_or_else(|| panic!("{said}\n{}", String::from_utf8_lossy(&run.stderr)));
    assert!(report["ok"] == true && run.status.success(), "{report:#}");
    // A gate that is not there does not pass.
    for gate in [
        "unweighted",
        "bad_sum",
        "over_limit",
        "cross_side",
        "sides_differ",
    ] {
        let gate = format!("finds_{gate}");
        assert_eq!(report["gates"][&gate]["ok"], true, "{gate}");
    }
    let tables = std::fs::read_to_string(out.join("skeleton.json")).unwrap();
    same_skeleton(&serde_json::from_str(&tables).unwrap());

    let bake = |build: &str, tier: &str| {
        let file = out.join(format!("{build}_{tier}.glb"));
        let opts = options(tier);
        Body {
            path: format!("models/{build}"),
            tmdl: bake_model(&file, &opts).unwrap_or_else(|e| panic!("{build} {tier}: {e}")),
            joints: joints(&file, &opts).unwrap(),
        }
    };
    let measure = |tmdl: &[u8], what: &str| -> ClipMetrics {
        let m = clip_metrics(tmdl, "walk", Limits::default()).unwrap();
        let drift = stance_drift(tmdl, "walk").unwrap();
        println!(
            "{what}: {:.2} m/s, slides {:.2} cm a frame and {:.2} cm a step, lowest {:.2} cm",
            m.speed,
            m.foot_slide * 100.0,
            drift * 100.0,
            m.lowest * 100.0
        );
        assert!(m.speed > 0.3, "{what} stands still");
        assert!(m.foot_slide < SLIDE && drift < SLIDE, "{what} slides");
        assert!(m.lowest > -0.005, "{what} walks under the floor");
        m
    };
    for tier in TIERS {
        let bodies = BUILDS.map(|b| bake(b, tier));
        for (build, body) in BUILDS.iter().zip(&bodies) {
            let names: Vec<&str> = body.joints.iter().map(|j| j.name.as_str()).collect();
            assert!(humanoid::check(&names).is_humanoid, "{build} {tier}");
            let m = measure(&body.tmdl, &format!("{build} {tier}"));
            // The same clip on the smaller skeletons: the same pace.
            let full = clip_metrics(&bake(build, "full").tmdl, "walk", Limits::default()).unwrap();
            assert!(
                (m.speed - full.speed).abs() < 0.05 * full.speed,
                "{build} {tier}: {} m/s, {} on the full skeleton",
                m.speed,
                full.speed
            );
        }
        upper_body_graph(&bodies, "walk", "wave", "chest");
    }

    // And the adult's own walk on the child, across tiers.
    let fitted = out.join("fitted.glb");
    let done = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["anim", "fit", "walk", "--from"])
        .arg(out.join("adult_full.glb"))
        .arg("--to")
        .arg(out.join("child_low.glb"))
        .arg("--out")
        .arg(&fitted)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    measure(
        &bake_model(&fitted, &options("low")).unwrap(),
        "adult full on child low",
    );
}

/// The Blender tools carry the skeleton's tables; the RON is what they copy.
fn same_skeleton(python: &Value) {
    let spec = humanoid::standard();
    let helpers: serde_json::Map<String, Value> = spec
        .helpers
        .iter()
        .map(|h| (h.name.clone(), json!(h.parent)))
        .collect();
    assert_eq!(python["helpers"], Value::Object(helpers.clone()));
    let mut parents: serde_json::Map<String, Value> = spec
        .joints
        .iter()
        .map(|j| (j.name.clone(), json!(j.parent)))
        .collect();
    parents.extend(helpers);
    assert_eq!(python["parents"], Value::Object(parents.clone()));
    for tier in TIERS {
        let t = &spec.tiers[tier];
        assert_eq!(
            python["tiers"][tier],
            json!([t.max_joints, t.max_weights]),
            "{tier}"
        );
        for name in parents.keys() {
            let ron = spec.swallow_target(tier, name, |n| {
                let j = spec.joints.iter().find(|j| j.name == n);
                j.and_then(|j| j.parent.as_deref()).or_else(|| {
                    let h = spec.helpers.iter().find(|h| h.name == n);
                    h.map(|h| h.parent.as_str())
                })
            });
            assert_eq!(
                python["swallow"][tier]
                    .get(name)
                    .cloned()
                    .unwrap_or(Value::Null),
                json!(ron),
                "{name} on {tier}"
            );
        }
    }
}
