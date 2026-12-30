//! `cargo xtask model shot` end-to-end tests (issue #391 part 3):
//!
//! - Byte-for-byte identity with `cargo xtask scene shot` of a scene with that
//!   model alone, for both a static model and an animated model at a time.
//! - Multi-view stitching, undeclared files, fixed `--camera`, `--background`,
//!   `--material`, `--platform n64`, JSON camera/scale/bounds output, and
//!   usage errors.
//!
//! GPU-gated like `post_cli.rs` and `scene_carried.rs` (`TRINO_REQUIRE_GPU=1`
//! fails instead of skipping without an adapter).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use serde_json::Value;
use trino_runner_pc::golden::read_png;

static BAKE: Mutex<()> = Mutex::new(());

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

fn gpu_missing(o: &Output) -> bool {
    let combined = text(&o.stdout) + &text(&o.stderr);
    let missing = !o.status.success() && combined.contains("no GPU");
    assert!(
        !missing || std::env::var("TRINO_REQUIRE_GPU").is_err(),
        "{combined}"
    );
    missing
}

fn write_single_model_scene(path: &Path, model: &str, cam: &Value, clip: Option<&str>) {
    let eye = cam["eye"].as_array().unwrap();
    let target = cam["target"].as_array().unwrap();
    let fov = cam["fov"].as_f64().unwrap();
    let mut scene = trino_scene::Scene::new("parity");
    scene.environment.camera = trino_scene::CameraDef {
        eye: [
            eye[0].as_f64().unwrap() as f32,
            eye[1].as_f64().unwrap() as f32,
            eye[2].as_f64().unwrap() as f32,
        ],
        target: [
            target[0].as_f64().unwrap() as f32,
            target[1].as_f64().unwrap() as f32,
            target[2].as_f64().unwrap() as f32,
        ],
        fov: fov as f32,
    };
    let mut ent = trino_scene::Entity::new("model");
    ent.model = Some(trino_scene::ModelComponent {
        path: model.to_string(),
        anim: clip.map(|c| trino_scene::AnimComponent {
            clip: c.to_string(),
            speed: 1.0,
        }),
        ..Default::default()
    });
    scene.entities.push(ent);
    scene.save(path).unwrap();
}

/// Acceptance criterion (#391): `model shot` equals `scene shot` of a scene
/// with that model alone BYTE FOR BYTE — for both a static model and an
/// animated model at a chosen time.
#[test]
fn model_shot_matches_scene_shot_byte_for_byte_static_and_animated() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root().join("target/test-projects/model-shot-parity");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Static model (`models/c64_boar`).
    let m_static = dir.join("boar-model.png");
    let s_static = dir.join("boar-scene.png");
    let o = xtask(&[
        "model",
        "shot",
        "models/c64_boar",
        "--platform",
        "pc",
        "--view",
        "three_quarter",
        "--size",
        "256x256",
        "--out",
        m_static.to_str().unwrap(),
        "--json",
    ]);
    if gpu_missing(&o) {
        return;
    }
    assert!(
        o.status.success(),
        "{}\n{}",
        text(&o.stdout),
        text(&o.stderr)
    );
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    let scene_file = dir.join("boar.scene.ron");
    write_single_model_scene(&scene_file, "models/c64_boar", &j["camera"], None);
    let o2 = xtask(&[
        "scene",
        "shot",
        scene_file.to_str().unwrap(),
        "--platform",
        "pc",
        "--size",
        "256x256",
        "--out",
        s_static.to_str().unwrap(),
    ]);
    assert!(
        o2.status.success(),
        "{}\n{}",
        text(&o2.stdout),
        text(&o2.stderr)
    );
    assert_eq!(
        std::fs::read(&m_static).unwrap(),
        std::fs::read(&s_static).unwrap(),
        "static `model shot` must equal `scene shot` byte for byte"
    );

    // 2. Animated model at t = 0.5 s (`models/robot`, clip `wave`).
    let m_anim = dir.join("robot-model.png");
    let s_anim = dir.join("robot-scene.png");
    let m_anim_t0 = dir.join("robot-model-t0.png");
    let o = xtask(&[
        "model",
        "shot",
        "models/robot",
        "--platform",
        "pc",
        "--view",
        "front",
        "--clip",
        "wave",
        "--time",
        "0.5",
        "--size",
        "256x256",
        "--out",
        m_anim.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        o.status.success(),
        "{}\n{}",
        text(&o.stdout),
        text(&o.stderr)
    );
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["clip"], "wave");
    assert!((j["time"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    // Front view places eye on +Z (greater z than target) to face the model.
    let eye_z = j["camera"]["eye"][2].as_f64().unwrap();
    let tgt_z = j["camera"]["target"][2].as_f64().unwrap();
    assert!(eye_z > tgt_z, "--view front must look from +Z: {j}");

    let anim_scene = dir.join("robot.scene.ron");
    write_single_model_scene(&anim_scene, "models/robot", &j["camera"], Some("wave"));
    let o2 = xtask(&[
        "scene",
        "shot",
        anim_scene.to_str().unwrap(),
        "--platform",
        "pc",
        "--time",
        "0.5",
        "--size",
        "256x256",
        "--out",
        s_anim.to_str().unwrap(),
    ]);
    assert!(
        o2.status.success(),
        "{}\n{}",
        text(&o2.stdout),
        text(&o2.stderr)
    );
    assert_eq!(
        std::fs::read(&m_anim).unwrap(),
        std::fs::read(&s_anim).unwrap(),
        "animated `model shot` must equal `scene shot` byte for byte"
    );

    // Sanity check: t = 0.0 differs from t = 0.5 (clip actually moved).
    let o0 = xtask(&[
        "model",
        "shot",
        "models/robot",
        "--platform",
        "pc",
        "--view",
        "front",
        "--clip",
        "wave",
        "--time",
        "0.0",
        "--size",
        "256x256",
        "--out",
        m_anim_t0.to_str().unwrap(),
    ]);
    assert!(o0.status.success(), "{}", text(&o0.stderr));
    assert_ne!(
        std::fs::read(&m_anim).unwrap(),
        std::fs::read(&m_anim_t0).unwrap(),
        "wave clip at t=0.5 must differ from t=0.0"
    );
}

#[test]
fn model_shot_multi_view_undeclared_file_fixed_camera_and_platforms() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root().join("target/test-projects/model-shot-opts");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Multi-view contact sheet + custom az:el + background color.
    let sheet = dir.join("sheet.png");
    let o = xtask(&[
        "model",
        "shot",
        "models/cube",
        "--view",
        "front,side,back,three_quarter,top,45:15",
        "--size",
        "128x128",
        "--background",
        "12,200,34",
        "--material",
        "stone",
        "--out",
        sheet.to_str().unwrap(),
        "--json",
    ]);
    if gpu_missing(&o) {
        return;
    }
    assert!(
        o.status.success(),
        "{}\n{}",
        text(&o.stdout),
        text(&o.stderr)
    );
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["width"], 128 * 6);
    assert_eq!(j["height"], 128);
    assert_eq!(j["views"].as_array().unwrap().len(), 6);
    assert!(j["scale"].as_f64().unwrap() > 0.0);
    assert!(j["bounds"]["radius"].as_f64().unwrap() > 0.0);
    let (w, h, rgba) = read_png(&sheet).unwrap();
    assert_eq!((w, h), (128 * 6, 128));
    // Corner pixel matches `--background 12,200,34`.
    assert_eq!(&rgba[0..4], &[12, 200, 34, 255]);

    // Fixed `--camera` on an undeclared `.prim.ron` file outside the manifest.
    let prim = dir.join("unlisted.prim.ron");
    std::fs::write(
        &prim,
        "(shape: Box(size: (1.0, 1.0, 1.0)), color: (220, 80, 60, 255))",
    )
    .unwrap();
    let fixed = dir.join("fixed.png");
    let o = xtask(&[
        "model",
        "shot",
        prim.to_str().unwrap(),
        "--camera",
        "0,1,3:0,0.5,0:50",
        "--size",
        "160x120",
        "--out",
        fixed.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        o.status.success(),
        "{}\n{}",
        text(&o.stdout),
        text(&o.stderr)
    );
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["camera"]["eye"], serde_json::json!([0.0, 1.0, 3.0]));
    assert_eq!(j["camera"]["target"], serde_json::json!([0.0, 0.5, 0.0]));
    assert_eq!(j["camera"]["fov"], 50.0);
    let (w, h, _) = read_png(&fixed).unwrap();
    assert_eq!((w, h), (160, 120));

    // Console platform (`--platform n64`): 320x240 per tile.
    let n64 = dir.join("n64.png");
    let o = xtask(&[
        "model",
        "shot",
        "models/c64_boar",
        "--platform",
        "n64",
        "--view",
        "front,side",
        "--out",
        n64.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        o.status.success(),
        "{}\n{}",
        text(&o.stdout),
        text(&o.stderr)
    );
    let (w, h, _) = read_png(&n64).unwrap();
    assert_eq!((w, h), (640, 240));
}

#[test]
fn model_shot_rejects_bad_arguments() {
    for (args, needle) in [
        (
            &[
                "model",
                "shot",
                "models/cube",
                "--camera",
                "0,0,3:0,0,0:45",
                "--view",
                "front",
            ][..],
            "cannot be used together",
        ),
        (
            &["model", "shot", "models/cube", "--time", "0.5"],
            "--time requires --clip",
        ),
        (
            &["model", "shot", "models/robot", "--clip", "no_such_clip"],
            "no_such_clip",
        ),
        (
            &["model", "shot", "models/cube", "--view", "upside_down"],
            "expected front",
        ),
        (
            &[
                "model",
                "shot",
                "models/cube",
                "--material",
                "does_not_exist",
            ],
            "does_not_exist",
        ),
        // Baked for the consoles' expanded tiers only: it would draw nothing.
        (
            &["model", "shot", "models/selftest_tier_card"],
            "is not baked for pc",
        ),
    ] {
        let o = xtask(args);
        assert!(!o.status.success(), "{args:?}");
        let err = text(&o.stderr);
        assert!(err.contains(needle), "{args:?}: {err}");
    }
}
