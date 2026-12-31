//! Reference character goldens per target (issues #387, #401):
//!
//! Renders `scenes/lamplighter.scene.ron` from `cam_whole` (whole body) and
//! `cam_face` (face at half a metre) on the PC (native) profile and on the PC
//! renderer's N64 and 3DS simulation profiles, comparing against
//! `tests/golden/pc/lamplighter_<camera>_<platform>.png` with the same
//! `Tolerance::DRIVERS` tolerance as the other scene goldens.
//!
//! Note: the N64 and 3DS frames here are the PC renderer's simulation looks
//! (`SimProfile::N64` / `SimProfile::N3ds`), not ares or Azahar frames.
//! GPU-gated like the other goldens (`TRINO_REQUIRE_GPU=1` turns a missing
//! adapter into a failure; `TRINO_BLESS=1` rewrites the goldens).

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Mutex;

use trino_runner_pc::golden::{Goldens, read_png};

const SCENE: &str = "scenes/lamplighter.scene.ron";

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

type Picture = (u32, u32, Vec<u8>);

/// `scene shot` bakes into one folder per platform: tests take turns.
static BAKE: Mutex<()> = Mutex::new(());

/// Render one camera of `scenes/lamplighter.scene.ron` on `platform`; `None`
/// when this machine has no GPU adapter (unless `TRINO_REQUIRE_GPU` is set).
fn shot(platform: &str, camera: &str) -> Option<Picture> {
    let dir = root().join("target/test-projects/lamplighter-goldens");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{platform}-{camera}.png"));
    let cam = format!("cam_{camera}");
    let mut args = vec![
        "scene",
        "shot",
        SCENE,
        "--camera",
        &cam,
        "--platform",
        platform,
        "--out",
        out.to_str().unwrap(),
    ];
    if platform == "pc" {
        args.extend(["--size", "640x360"]);
    }
    let o = xtask(&args);
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    if !o.status.success() && said.contains("no GPU") {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
        return None;
    }
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{said}\n{err}");
    Some(read_png(&out).unwrap())
}

/// Share of pixels matching `pred`.
fn pixel_share(img: &Picture, pred: impl Fn(&[u8]) -> bool) -> f32 {
    let total = (img.0 as usize * img.1 as usize).max(1);
    let hits = img.2.as_chunks::<4>().0.iter().filter(|p| pred(*p)).count();
    hits as f32 / total as f32
}

#[test]
fn lamplighter_whole_and_face_match_goldens_on_pc_3ds_and_n64() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let goldens = Goldens::new(root(), "pc");
    let mut failures = Vec::new();

    for (platform, expected_size) in [("pc", (640, 360)), ("3ds", (400, 240)), ("n64", (320, 240))]
    {
        for camera in ["whole", "face"] {
            let Some(img) = shot(platform, camera) else {
                return;
            };
            assert_eq!(
                (img.0, img.1),
                expected_size,
                "{platform}/{camera}: unexpected resolution"
            );
            // Honest content check: the textured / vertex-colored character is
            // present (not blank sky or all-white untextured fallback).
            let skin_like = pixel_share(&img, |p| {
                p[0] > 130 && p[0] > p[1] + 18 && p[1] > p[2] + 12 && p[2] < 165
            });
            let hair_or_coat = pixel_share(&img, |p| {
                let russet = p[0] > 80 && p[0] > p[1] + 28 && p[1] < 110 && p[2] < 75;
                let teal = p[2] > p[0] + 16 && p[1] > p[0] + 8 && p[2] < 140;
                russet || teal
            });
            assert!(
                skin_like > 0.005 && hair_or_coat > 0.02,
                "{platform}/{camera}: character colors missing (skin={:.3}, hair/coat={:.3})",
                skin_like,
                hair_or_coat
            );
            let name = format!("lamplighter_{camera}_{platform}");
            if let Err(e) = goldens.check(&name, &img) {
                failures.push(e.to_string());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
