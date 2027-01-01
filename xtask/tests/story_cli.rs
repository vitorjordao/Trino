//! `cargo xtask story check|shot|play` through the real binary (issue #380):
//! the loop for `stories/*.story.ron`, against the shipped story and broken
//! fixtures (`tests/story_fixtures/`), and the story's PC goldens on every
//! look.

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

/// A shot needs a GPU: skip without one, unless `TRINO_REQUIRE_GPU` is set.
fn gpu_missing(o: &Output) -> bool {
    let missing = !o.status.success() && text(&o.stderr).contains("no GPU");
    assert!(
        !missing || std::env::var("TRINO_REQUIRE_GPU").is_err(),
        "{}",
        text(&o.stderr)
    );
    if missing {
        eprintln!("skipping: {}", text(&o.stderr));
    }
    missing
}

fn messages(report: &serde_json::Value) -> Vec<String> {
    report["stories"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["issues"].as_array().unwrap().iter())
        .map(|i| {
            format!(
                "{}: {}",
                i["level"].as_str().unwrap(),
                i["message"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn story_check_accepts_the_shipped_story() {
    let o = xtask(&["story", "check", "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let report = json(&o);
    assert_eq!(report["errors"], 0, "{report}");
    assert_eq!(report["warnings"], 0, "{report}");
    let story = &report["stories"][0];
    assert_eq!(story["name"], "lamplighter");
    assert_eq!(story["panels"], 3);
    for p in ["n64", "3ds"] {
        let bytes = story["texture_bytes"][p].as_array().unwrap();
        assert_eq!(bytes.len(), 3, "{p}");
        println!("{p} texture bytes per panel: {bytes:?}");
    }
}

#[test]
fn story_check_names_the_panel_of_what_is_missing() {
    let o = xtask(&[
        "story",
        "check",
        "xtask/tests/story_fixtures/missing.story.ron",
        "--json",
    ]);
    assert!(!o.status.success());
    let all = messages(&json(&o)).join("\n");
    for want in [
        "error: panel 2: image sprites/no_such_layer is not in the project",
        "error: panel 2: voice sounds/no_such_voice is not in the project",
        "error: panel 2: en-US has no string story.lamp.no_such_string",
        "error: panel 2: pt-BR has no string story.lamp.no_such_string",
    ] {
        assert!(all.contains(want), "{want}\n{all}");
    }
    assert!(!all.contains("panel 1:"), "{all}");
}

#[test]
fn story_check_fails_a_caption_that_overflows_at_200_percent() {
    let dir = root().join("target/test-projects/story-long");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("stories")).unwrap();
    // A project of its own: the engine's art, fonts and a very long string.
    std::fs::create_dir_all(dir.join("assets/i18n")).unwrap();
    std::fs::copy(
        root().join("xtask/tests/story_fixtures/long.story.ron"),
        dir.join("stories/long.story.ron"),
    )
    .unwrap();
    let manifest = dir.join("assets/manifest.toml");
    std::fs::copy(root().join("assets/manifest.toml"), manifest).unwrap();
    for sub in ["shared", "n64", "3ds"] {
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            root().join("assets").join(sub),
            dir.join("assets").join(sub),
        )
        .unwrap();
    }
    if !cfg!(unix) {
        return;
    }
    let long = "a rather long sentence that goes on and on ".repeat(12);
    std::fs::write(
        dir.join("assets/i18n/en-US.ron"),
        format!(
            "Strings(lang: \"en-US\", name: \"English\", entries: {{\"story.long\": \"{long}\"}})"
        ),
    )
    .unwrap();
    let file = dir.join("stories/long.story.ron");
    let o = xtask(&["story", "check", file.to_str().unwrap(), "--json"]);
    let all = messages(&json(&o)).join("\n");
    assert!(
        all.contains("panel 1: n64 en-US: the caption overflows at 200 %"),
        "{all}"
    );
}

#[test]
fn the_timeline_is_the_same_on_every_target_and_language() {
    let mut runs = Vec::new();
    for (platform, lang) in [
        ("pc", "en-US"),
        ("n64", "pt-BR"),
        ("3ds", "es-ES"),
        ("web", "pt-BR"),
    ] {
        let o = xtask(&[
            "story",
            "play",
            "lamplighter",
            "--headless",
            "--platform",
            platform,
            "--lang",
            lang,
            "--json",
        ]);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        let r = json(&o);
        println!(
            "{platform} {lang}: {} frames, hash {}",
            r["frames"], r["hash"]
        );
        runs.push((r["frames"].clone(), r["hash"].clone()));
        assert_eq!(r["panels"].as_array().unwrap().len(), 3);
    }
    assert!(runs.windows(2).all(|w| w[0] == w[1]), "{runs:?}");
    // The recorded timeline: a change of it is a change every player sees.
    assert_eq!(runs[0].0, 884);
    assert_eq!(runs[0].1, "dd3051e5d36946a0");
}

#[test]
fn the_story_looks_like_its_goldens() {
    for (platform, name) in [
        ("pc", "story_native"),
        ("n64", "story_n64"),
        ("3ds", "story_3ds"),
    ] {
        let out = root().join(format!("target/story-test/{name}.png"));
        let o = xtask(&[
            "story",
            "shot",
            "lamplighter",
            "--platform",
            platform,
            "--lang",
            "en-US",
            "--panel",
            "2",
            "--at",
            "2",
            "--captions",
            "--out",
            out.to_str().unwrap(),
        ]);
        if gpu_missing(&o) {
            return;
        }
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        let picture = trino_golden::read_png(&out).unwrap();
        trino_golden::Goldens::new(root(), "pc")
            .check(name, &picture)
            .unwrap_or_else(|e| panic!("{e}"));
    }
}

#[test]
fn a_panel_that_waits_for_a_without_a_camera_is_not_previewed_black() {
    let out = root().join("target/story-test/input.png");
    let o = xtask(&[
        "story",
        "shot",
        "xtask/tests/story_fixtures/input.story.ron",
        "--out",
        out.to_str().unwrap(),
    ]);
    if gpu_missing(&o) {
        return;
    }
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let (_, _, rgba) = trino_golden::read_png(&out).unwrap();
    let pixels = rgba.as_chunks::<4>().0;
    let lit = pixels
        .iter()
        .filter(|p| p[..3].iter().any(|&c| c > 40))
        .count();
    let all = pixels.len();
    assert!(lit * 2 > all, "{lit} of {all} pixels show the picture");
}

// A script stands in for cargo, which would open the game's window.
#[cfg(unix)]
#[test]
fn play_in_a_window_with_json_prints_only_json() {
    use std::os::unix::fs::PermissionsExt;
    let dir = root().join("target/story-test");
    std::fs::create_dir_all(&dir).unwrap();
    let cargo = dir.join("noisy-cargo.sh");
    std::fs::write(&cargo, "#!/bin/sh\necho the game says hello\n").unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["story", "play", "lamplighter", "--json"])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .env("CARGO", &cargo)
        .output()
        .expect("spawn xtask");
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(json(&o)["played"], true);
    assert!(text(&o.stderr).contains("the game says hello"));
}

#[test]
fn reduced_motion_draws_one_picture_all_panel_long() {
    let shot = |at: &str, reduce: bool, name: &str| {
        let out = root().join(format!("target/story-test/{name}.png"));
        let mut args = vec![
            "story",
            "shot",
            "lamplighter",
            "--panel",
            "2",
            "--at",
            at,
            "--out",
            out.to_str().unwrap(),
        ];
        if reduce {
            args.push("--reduce-motion");
        }
        let o = xtask(&args);
        if gpu_missing(&o) {
            return None;
        }
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        Some(std::fs::read(&out).unwrap())
    };
    let Some(early) = shot("1.5", true, "still_early") else {
        return;
    };
    assert!(early == shot("4", true, "still_late").unwrap());
    // The same two moments differ when the camera may move.
    let moving = shot("1.5", false, "moving_early").unwrap();
    assert!(moving != shot("4", false, "moving_late").unwrap());
}
