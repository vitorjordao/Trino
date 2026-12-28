//! Effects and cameras as components (issue #339, ADR 0107), through the real
//! tools: the pictures of `scenes/camp.scene.ron` on the PC, the Web and both
//! console profiles, from the environment's camera and through the scene's own.
//! GPU-gated like the goldens (`TRINO_BLESS=1` rewrites them).

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Mutex;

use trino_core::{Vec2, Vec3};
use trino_runner_pc::golden::{Goldens, read_png};

const SCENE: &str = "scenes/camp.scene.ron";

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

/// `scene shot` bakes the assets it draws into one folder per platform: the
/// tests of this file take turns.
static BAKE: Mutex<()> = Mutex::new(());

/// `None` on a machine without a GPU.
fn shot(platform: &str, name: &str, more: &[&str]) -> Option<Picture> {
    let dir = root().join("target/test-projects/scene-carried");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{platform}-{name}.png"));
    let mut args = vec!["scene", "shot", SCENE, "--platform", platform];
    args.extend(["--out", out.to_str().unwrap()]);
    args.extend(more);
    if matches!(platform, "pc" | "web") {
        args.extend(["--size", "480x360"]);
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

fn near(p: &[u8], want: [i32; 3], by: i32) -> bool {
    p.iter()
        .zip(want)
        .all(|(c, want)| (*c as i32 - want).abs() <= by)
}

/// The share of the picture's pixels `is` says yes to, in a box about `at`.
fn share(img: &Picture, at: Vec2, half: i32, is: impl Fn(&[u8]) -> bool) -> f32 {
    let (w, h, px) = img;
    let (mut yes, mut all) = (0, 0);
    for y in at.y as i32 - half..=at.y as i32 + half {
        for x in at.x as i32 - half..=at.x as i32 + half {
            if (0..*w as i32).contains(&x) && (0..*h as i32).contains(&y) {
                let i = ((y as u32 * w + x as u32) * 4) as usize;
                yes += is(&px[i..i + 3]) as u32;
                all += 1;
            }
        }
    }
    yes as f32 / all.max(1) as f32
}

#[test]
fn the_camps_pictures_on_every_platform() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let scene = trino_scene::Scene::load(&root().join(SCENE)).unwrap();
    let camera = scene.environment.core_camera();
    let goldens = Goldens::new(root(), "pc");
    let mut failures = Vec::new();
    for platform in ["pc", "web", "n64", "3ds"] {
        let Some(game) = shot(platform, "game", &[]) else {
            return;
        };
        let Some(above) = shot(platform, "lookout", &["--camera", "lookout/eye"]) else {
            return;
        };
        // The flames stand between the stones: warm, where the sky's color
        // and the ground's are not. (Low: on the consoles a flame that fades
        // is cut, not blended.)
        let screen = Vec2::new(game.0 as f32, game.1 as f32);
        let fire = Vec3::new(0.0, 0.3, 0.0);
        let at = camera.world_to_screen(fire, screen).unwrap();
        let warm = share(&game, at, game.1 as i32 / 40, |p| {
            p[0] as i32 > p[2] as i32 + 60
        });
        println!("{platform}: {:.0}% of the fire is warm", warm * 100.0);
        assert!(warm > 0.5, "{platform}: no fire: {warm}");
        for (name, img) in [("game", &game), ("lookout", &above)] {
            let name = format!("scene_carried_{name}_{platform}");
            if let Err(e) = goldens.check(&name, img) {
                failures.push(e.to_string());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A camera's `far` leaves out what lies past it, and only that.
#[test]
fn a_camera_draws_as_far_as_it_says() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let folder = root().join("target/test-projects/scene-carried");
    std::fs::create_dir_all(&folder).unwrap();
    let text = std::fs::read_to_string(root().join(SCENE)).unwrap();
    let clear = trino_scene::Scene::from_ron(&text)
        .unwrap()
        .environment
        .clear;
    let sky = |img: &Picture| {
        let middle = Vec2::new(img.0 as f32 / 2.0, img.1 as f32 / 2.0);
        share(img, middle, img.0 as i32, |p| {
            near(p, clear.map(|c| c as i32), 3)
        })
    };
    let Some(cut) = shot("pc", "cut", &["--camera", "lookout/eye"]) else {
        return;
    };
    let endless = text.replace("far: Some(10.0)", "far: None");
    assert_ne!(endless, text, "the lookout's far");
    let file = folder.join("camp-endless.scene.ron");
    std::fs::write(&file, endless).unwrap();
    let out = folder.join("endless.png");
    let o = xtask(&[
        "scene",
        "shot",
        file.to_str().unwrap(),
        "--camera",
        "eye",
        "--size",
        "480x360",
        "--out",
        out.to_str().unwrap(),
    ]);
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{said}");
    let endless = read_png(&out).unwrap();
    let (cut, endless) = (sky(&cut), sky(&endless));
    println!("clear color: {cut:.3} with a far, {endless:.3} without");
    assert!(cut > endless + 0.02, "{cut} and {endless}");
}

/// The words of a camera or an effect that isn't there.
#[test]
fn a_shot_says_which_cameras_there_are() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let o = xtask(&["scene", "shot", SCENE, "--camera", "roof"]);
    let said =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    if said.contains("no GPU") {
        return;
    }
    assert!(!o.status.success(), "{said}");
    assert!(
        said.contains("roof") && said.contains("lookout/eye, seat"),
        "{said}"
    );
    let check = xtask(&["scene", "check"]);
    let said = String::from_utf8_lossy(&check.stdout).into_owned();
    assert!(check.status.success(), "{said}");
}
