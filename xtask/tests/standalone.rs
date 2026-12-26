//! `cargo xtask new <name> --standalone <dir>` end to end: scaffold a
//! project outside the repository, then build and test it with plain
//! `cargo` from inside it — what a user does. With `TRINO_REQUIRE_GPU=1`
//! and a display (`DISPLAY` / `WAYLAND_DISPLAY`; CI runs this test under
//! `xvfb-run`) the PC host also runs a 30-frame smoke and must print
//! `TRINO_RUN_OK`.
//!
//! Builds share this workspace's `target/` (same `Cargo.lock`, same
//! profiles), so only the generated crates compile.

use std::path::Path;
use std::process::Command;

#[test]
fn standalone_project_builds_tests_and_runs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // Under target/test-projects/, never the system temp dir (a RAM disk on
    // some machines: AGENTS.md › Pitfalls).
    let base = repo.join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let dir = tmp.path().join("orbit-cat");

    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["new", "orbit-cat", "--standalone"])
        .arg(&dir)
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "scaffold failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let target = repo.join("target");
    let run = |args: &[&str], envs: &[(&str, &str)]| {
        let out = Command::new(&cargo)
            .args(args)
            .envs(envs.iter().copied())
            .env("CARGO_TARGET_DIR", &target)
            .env_remove("TRINO_BLESS")
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "cargo {args:?} failed:\n{text}");
        text
    };
    // First: with `TRINO_BLESS` it writes the golden the project's own tests
    // need.
    golden_frames(&repo, &dir, &target);

    let tests = run(&["test", "--offline"], &[]);
    assert!(tests.contains("moves_with_dpad ... ok"), "{tests}");
    // The versioned save and its notice (issue #121).
    assert!(
        tests.contains("the_save_notice_says_what_the_read_found ... ok"),
        "{tests}"
    );

    let display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()));
    if std::env::var("TRINO_REQUIRE_GPU").as_deref() == Ok("1") && display {
        let smoke = run(
            &["run", "--offline", "-p", "orbit-cat-pc"],
            &[("TRINO_SMOKE_FRAMES", "30")],
        );
        assert!(smoke.contains("TRINO_RUN_OK frames=30"), "{smoke}");
        assert!(dir.join("target/assets/pc/index.toml").exists());
    }
}

/// The project's own golden (issue #202), as a person works with it: `test
/// pc` compares the frame, a changed golden fails with the numbers and the
/// pictures, `--bless` writes it again, and a name in `trino.toml` that no
/// test compares fails. Skips without a GPU, as the project's test does.
///
/// With `TRINO_BLESS` set, the frame becomes the blank template's golden.
fn golden_frames(repo: &Path, dir: &Path, target: &Path) {
    let test_pc = |bless: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
        cmd.args(["test", "pc"]).args(bless.then_some("--bless"));
        let out = cmd
            .env("CARGO_TARGET_DIR", target)
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("TRINO_BLESS")
            .env_remove("TRINO_PROJECT")
            .current_dir(dir)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    };
    let golden = dir.join("tests/golden/pc/pause.png");
    let shipped = repo.join("templates/blank/tests/golden/pc/pause.png");
    if std::env::var_os("TRINO_BLESS").is_some() {
        let (ok, text) = test_pc(true);
        assert!(ok, "{text}");
        std::fs::create_dir_all(shipped.parent().unwrap()).unwrap();
        std::fs::copy(&golden, &shipped).unwrap();
    }

    let (ok, text) = test_pc(false);
    assert!(ok, "a new project's golden:\n{text}");
    if text.contains("golden frames not compared, no GPU adapter") {
        return;
    }
    assert!(text.contains("[pc] 1 golden frame(s) match"), "{text}");

    // A golden with a square of another color: the numbers, the pictures.
    let (w, h, right) = trino_golden::read_png(&golden).unwrap();
    let mut wrong = right.clone();
    for y in 20..40usize {
        for x in 20..40usize {
            wrong[(y * w as usize + x) * 4] ^= 0x80;
        }
    }
    trino_golden::write_png(&golden, w, h, &wrong).unwrap();
    let (ok, text) = test_pc(false);
    assert!(!ok, "a wrong golden passed:\n{text}");
    for part in ["golden `pause` differs", "(limit 0.100%)", "TRINO_BLESS=1"] {
        assert!(text.contains(part), "no `{part}`:\n{text}");
    }
    let actual = dir.join("tests/golden/pc/actual");
    assert!(actual.join("pause.png").is_file());
    assert!(actual.join("pause.diff.png").is_file());

    // The switch writes this run's frame, and it passes again.
    let (ok, text) = test_pc(true);
    assert!(ok, "{text}");
    assert!(text.contains("1 golden frame(s) blessed"), "{text}");
    let (_, _, blessed) = trino_golden::read_png(&golden).unwrap();
    let (mean, far) = trino_golden::distance(&blessed, &right);
    assert!(mean <= 1.0 && far <= 0.001, "{mean} {far}");
    assert!(!actual.join("pause.png").exists());

    // A golden that no test compares.
    let toml = dir.join("trino.toml");
    let text = std::fs::read_to_string(&toml).unwrap();
    let more = text.replace(
        "pc_goldens = [\"pause\"]",
        "pc_goldens = [\"pause\", \"boss\"]",
    );
    assert_ne!(text, more);
    std::fs::write(&toml, more).unwrap();
    let (ok, out) = test_pc(false);
    assert!(!ok && out.contains("no test compared boss"), "{out}");
    std::fs::write(&toml, text).unwrap();
}

/// Every `--template` scaffolds a project whose game crate and PC host
/// compile out of the box (`cargo check`, sharing this workspace's
/// `target/`). The project lives under `target/` too, never in the system
/// temp dir. Slow: `cargo test -p xtask --test standalone -- --ignored`.
#[test]
#[ignore = "runs cargo check on three scaffolded projects"]
fn every_template_compiles_out_of_the_box() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let base = repo.join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    for template in ["blank", "castle64", "showcase"] {
        let name = format!("my-{template}");
        let dir = tmp.path().join(&name);
        let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["new", &name, "--standalone"])
            .arg(&dir)
            .args(["--template", template])
            .current_dir(&repo)
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{template}: scaffold failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let check = Command::new(&cargo)
            .args(["check", "--offline", "--all-targets", "-p", &name, "-p"])
            .arg(format!("{name}-pc"))
            .env("CARGO_TARGET_DIR", repo.join("target"))
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{template}: cargo check failed:\n{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
}
