//! Twenty lamps in a scene (issue #176, ADR 0088), through the real tools:
//! what `scene budget` says each platform does with them, and the pictures of
//! `scenes/lanterns.scene.ron` on the PC, the Web and both console profiles.
//! GPU-gated like the goldens (`TRINO_BLESS=1` rewrites them).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use trino_core::{LightView, Renderer, Vec2};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_runner_pc::golden::{Goldens, distance, read_png};

const SCENE: &str = "scenes/lanterns.scene.ron";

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

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        let (out, err) = (&o.stdout, &o.stderr);
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        panic!("{e}: {}\n{}", text(out), text(err))
    })
}

/// The acceptance's counts, and what the consoles do with each light.
#[test]
fn scene_budget_counts_the_lights_of_each_platform() {
    for (platform, cap, shadowed) in [("pc", 8, 1), ("web", 8, 1), ("3ds", 4, 0), ("n64", 2, 0)] {
        let o = xtask(&["scene", "budget", SCENE, "--platform", platform, "--json"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let all = json(&o);
        let l = &all[0]["lights"];
        let count = |k: &str| {
            l[k].as_array()
                .map(Vec::len)
                .unwrap_or_else(|| panic!("{k}: {all}"))
        };
        assert_eq!(
            (&l["authored"], &l["cap"]),
            (&20.into(), &cap.into()),
            "{platform}"
        );
        assert_eq!(count("lit"), cap, "{platform}: {l}");
        // The camera sees the whole garden: the others are dark in it.
        assert_eq!(count("dark"), 20 - cap, "{platform}: {l}");
        assert_eq!(l["shadowed"], shadowed, "{platform}: {l}");
        assert_eq!(l["unshadowed"], 1 - shadowed, "{platform}: {l}");
        // The ground past the lamps a frame takes isn't lit.
        let lit_draws = l["draws"].as_u64().unwrap();
        let draws = all[0]["draws"].as_u64().unwrap();
        assert!(lit_draws > 0 && lit_draws < draws, "{platform}: {l}");
        if platform == "n64" {
            // The estimate prices those draws where the console draws them.
            let off = all[0]["off_rsp"].as_array().unwrap();
            let of = off.iter().find(|o| o["reason"] == "local light");
            assert_eq!(of.unwrap()["draws"], lit_draws, "{off:?}");
        }
        let lit = l["lit"].as_array().unwrap();
        assert!(
            lit.iter().any(|n| n == "moonbeam"),
            "the strongest: {lit:?}"
        );
    }
    let o = xtask(&["scene", "budget", SCENE, "--platform", "n64"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        text.contains("lights: 2 of 20 (at most 2 a frame), 18 in view stay dark"),
        "{text}"
    );
    assert!(text.contains("lit per vertex, on the CPU"), "{text}");
    // A scene without a light says nothing about them.
    let o = xtask(&[
        "scene",
        "budget",
        "scenes/interior.scene.ron",
        "--platform",
        "n64",
    ]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("lights: "));
}

/// `scene shot` bakes the assets it draws into one folder per platform: the
/// tests of this file take turns.
static BAKE: Mutex<()> = Mutex::new(());

fn shot(platform: &str, size: Option<&str>, dir: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let out = dir.join(format!("{platform}.png"));
    let mut args = vec!["scene", "shot", SCENE, "--platform", platform];
    args.extend(["--out", out.to_str().unwrap()]);
    if let Some(s) = size {
        args.extend(["--size", s]);
    }
    let o = xtask(&args);
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    if !o.status.success() && said.contains("no GPU") {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
        return None;
    }
    assert!(
        o.status.success(),
        "{said}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    Some(read_png(&out).unwrap())
}

/// Every pixel's mean light in a box of the picture.
fn light(img: &(u32, u32, Vec<u8>), at: Vec2, half: i32) -> f32 {
    let (w, h, px) = img;
    let (mut sum, mut n) = (0.0, 0.0);
    for y in -half..=half {
        for x in -half..=half {
            let (x, y) = (at.x as i32 + x, at.y as i32 + y);
            if (0..*w as i32).contains(&x) && (0..*h as i32).contains(&y) {
                let i = ((y as u32 * w + x as u32) * 4) as usize;
                sum += px[i..i + 3].iter().map(|c| *c as f32).sum::<f32>() / 3.0;
                n += 1.0;
            }
        }
    }
    sum / n
}

#[test]
fn the_lanterns_light_every_platforms_picture() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root().join("target/test-projects/scene-lights");
    std::fs::create_dir_all(&dir).unwrap();
    let scene = trino_scene::Scene::load(&root().join(SCENE)).unwrap();
    let camera = scene.environment.core_camera();
    let goldens = Goldens::new(root(), "pc");
    let mut failures = Vec::new();
    for (platform, size) in [
        ("pc", Some("480x360")),
        ("web", Some("480x360")),
        ("n64", None),
        ("3ds", None),
    ] {
        let Some(img) = shot(platform, size, &dir) else {
            return;
        };
        let screen = Vec2::new(img.0 as f32, img.1 as f32);
        // The spot's cone on the ground, off its middle (the pillar), against
        // the ground down the path, past the lamps any target picks.
        let beam = trino_core::Vec3::new(0.55, 0.0, 1.0);
        let dim = trino_core::Vec3::new(1.3, 0.0, 11.0);
        let at = |p| light(&img, camera.world_to_screen(p, screen).unwrap(), 2);
        let (lit, dark) = (at(beam), at(dim));
        println!("{platform}: in the beam {lit:.0}, outside {dark:.0}");
        assert!(
            lit > dark * 1.6,
            "{platform}: the cone doesn't show: {lit} and {dark}"
        );
        let name = format!("scene_lights_{platform}");
        if let Err(e) = goldens.check(&name, &img) {
            failures.push(e.to_string());
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The exported code, its own table and picker, draws the scene file's
/// picture; and the spot's shadow is in it.
#[test]
fn the_exported_lanterns_are_the_scenes_picture() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root().join("target/test-projects/scene-lights-code");
    std::fs::create_dir_all(&dir).unwrap();
    let Some(want) = shot("web", Some("480x360"), &dir) else {
        return;
    };
    let assets =
        trino_asset_pipeline::load_dir(&root().join("target/assets/post-web"), None).unwrap();
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Web)).unwrap();
    r.set_internal_size(480, 360);
    for s in assets.sprites {
        r.upload_sprite(trino_core::SpriteId(s.id), s.width, s.height, &s.rgba);
    }
    for m in assets.models {
        r.upload_mesh(trino_core::ModelId(m.id), m.tmdl);
    }
    showcase::lanterns::frame(&mut r);
    let (mean, far) = distance(&r.read_offscreen(), &want.2);
    assert!(mean < 0.01 && far == 0.0, "mean {mean}, {far} far");
    assert_eq!(r.frame_times().lamp_faces, 1, "one narrow spot, one face");

    // Without the mark the pillar's shadow is gone: the ground behind it is
    // lighter, and nothing else is darker.
    let shadowed = r.read_offscreen();
    let mut picker = trino_core::LightPicker::new();
    let sources = trino_core::node_lights(
        showcase::lanterns::NODES,
        showcase::lanterns::LIGHTS,
        &trino_core::Mat34::IDENTITY,
        u64::MAX,
    );
    let caps = trino_core::Caps {
        max_shadowed_lights: 0,
        ..*r.caps()
    };
    let view = LightView::new(&showcase::lanterns::CAMERA, Vec2::new(480.0, 360.0));
    picker.pick(&view, &caps, f32::INFINITY, sources);
    r.begin_frame(showcase::lanterns::CLEAR);
    r.set_camera(&showcase::lanterns::CAMERA);
    r.set_light(&showcase::lanterns::LIGHT);
    r.set_linear_light(showcase::lanterns::LINEAR_LIGHT.as_ref());
    picker.apply(&mut r);
    let nodes = showcase::lanterns::NODES;
    let eye = showcase::lanterns::CAMERA.eye;
    trino_core::scene::draw_nodes(&mut r, nodes, &trino_core::Mat34::IDENTITY, 0.0, eye);
    r.end_frame();
    let open = r.read_offscreen();
    let (mut lighter, mut darker) = (0, 0);
    for (a, b) in shadowed
        .as_chunks::<4>()
        .0
        .iter()
        .zip(open.as_chunks::<4>().0)
    {
        let sum = |c: &[u8; 4]| c[..3].iter().map(|v| *v as i32).sum::<i32>();
        lighter += (sum(b) - sum(a) > 30) as u32;
        darker += (sum(a) - sum(b) > 6) as u32;
    }
    assert!(
        lighter > 200 && darker == 0,
        "{lighter} lighter, {darker} darker"
    );
}
