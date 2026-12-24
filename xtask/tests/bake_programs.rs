//! xtask and the PC app take each other's bake record (ADR 0064): two
//! programs of one workspace that link their libraries with different
//! options (xtask's `image` also reads TGA) but bake the same bytes.
//!
//! Slow (it builds both programs, each alone: `cargo test --workspace`
//! would give them the same options), so `#[ignore]`d; CI's desktop job runs
//! it on Linux: `cargo test -p xtask --test bake_programs -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
#[ignore = "builds xtask and the PC app"]
fn xtask_and_the_pc_app_keep_each_others_bake() {
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let project = tempfile::tempdir_in(&base).unwrap();
    let assets = project.path().join("assets");
    for file in ["sounds/beep.wav", "models/showcase/strider.glb"] {
        let to = assets.join("shared").join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(root().join("assets/shared").join(file), to).unwrap();
    }
    std::fs::write(
        project.path().join("trino.toml"),
        "[project]\nname = \"shared\"\ntitle = \"Shared\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[sounds.beep]\nfile = \"sounds/beep.wav\"\n\n\
         [models.strider]\nfile = \"models/showcase/strider.glb\"\n",
    )
    .unwrap();

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let run = |package: &str, args: &[&str]| {
        let out = Command::new(&cargo)
            .args(["run", "--quiet", "--manifest-path"])
            .arg(root().join("Cargo.toml"))
            .args(["-p", package, "--"])
            .args(args)
            .current_dir(project.path())
            .env_remove("TRINO_PROJECT")
            .env_remove("TRINO_BAKE")
            .env("TRINO_HEADLESS", "1")
            .env("TRINO_SMOKE_FRAMES", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{package}:\n{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        text
    };
    let record = project.path().join("target/assets/pc.trino-record");
    // The version of the program that wrote the record.
    let tool = || {
        let text = std::fs::read_to_string(&record).unwrap();
        let line = text.lines().find(|l| l.starts_with("tool = "));
        line.expect("a record names its program").to_string()
    };
    let bake = ["assets", "pc", "--project", "."];

    let first = run("xtask", &bake);
    assert!(first.contains("(2 rebaked,"), "{first}");
    let by_xtask = tool();
    assert!(!by_xtask.contains("-types-"), "no lock file: {by_xtask}");
    run("trino-app-pc", &[]);
    assert_eq!(tool(), by_xtask, "the PC app dropped xtask's record");
    let second = run("xtask", &bake);
    assert!(second.contains("(0 rebaked,"), "{second}");

    // The other way round.
    std::fs::remove_file(&record).unwrap();
    run("trino-app-pc", &[]);
    assert_eq!(tool(), by_xtask);
    let third = run("xtask", &bake);
    assert!(third.contains("(0 rebaked,"), "{third}");
}
