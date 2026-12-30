//! xtask and the PC app take each other's bake record (ADR 0064): two
//! programs of one workspace that link their libraries with different
//! options (xtask's `image` also reads TGA) but bake the same bytes. And a
//! project whose target folder is not beside its lock file (issue #234), or
//! whose cargo configuration replaces a library, bakes again after that
//! library changes, while one with a path dependency elsewhere keeps its
//! bake. So does one that replaces a library cargo doesn't list among the
//! program's files: below a published one, or with the engine from git
//! (issue #250).
//!
//! Slow (it builds both programs, each alone: `cargo test --workspace`
//! would give them the same options), so `#[ignore]`d; CI's desktop job runs
//! it on Linux: `cargo test -p xtask --test bake_programs -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

/// One test at a time: they build into the same target folder, and one that
/// sets `CARGO_TARGET_DIR` makes the others' pipeline build again between
/// two of their runs.
fn alone() -> MutexGuard<'static, ()> {
    static TARGET: Mutex<()> = Mutex::new(());
    TARGET.lock().unwrap_or_else(|e| e.into_inner())
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
#[ignore = "builds xtask and the PC app"]
fn xtask_and_the_pc_app_keep_each_others_bake() {
    let _alone = alone();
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
    let itself = by_xtask.contains("program-");
    assert!(!itself, "the lock file is not known: {by_xtask}");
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

/// `CARGO_TARGET_DIR` set, and a library of the bake patched to a folder.
#[test]
#[ignore = "builds a project with the asset pipeline"]
fn a_library_edited_with_the_target_folder_in_the_environment_bakes_again() {
    a_library_edited_bakes_again(true);
}

/// The project's own cargo configuration builds into the target folder of
/// another project, the engine: the lock file beside it is the engine's,
/// where the library is the published one.
#[test]
#[ignore = "builds a project with the asset pipeline"]
fn a_library_edited_with_another_projects_target_folder_bakes_again() {
    a_library_edited_bakes_again(false);
}

fn a_library_edited_bakes_again(by_environment: bool) {
    let _alone = alone();
    let target = root().join("target");
    let name = if by_environment {
        "moved-env"
    } else {
        "moved-config"
    };
    let mut p = Project::new(name);
    p.put(
        "game/Cargo.toml",
        &format!(
            "{}\n[patch.crates-io]\nhound = {{ path = \"hound\" }}\n",
            p.manifest(name, "")
        ),
    );
    if by_environment {
        p.target = Some(target);
    } else {
        p.put(
            "game/.cargo/config.toml",
            &format!("[build]\ntarget-dir = {}\n", text(&target)),
        );
    }
    assert_eq!(p.run(), "rebaked 1");
    let before = p.baked();
    assert_eq!(p.run(), "rebaked 0", "the same program keeps its bake");
    p.edit_the_library();
    assert_eq!(p.run(), "rebaked 1", "the old sound was kept");
    assert_ne!(p.baked(), before);
}

/// `paths` replaces a library that the pipeline reaches through a published
/// one: `ttf-parser`, below `ab_glyph`. Without the key the game built again
/// keeps its bake, before and after.
#[test]
#[ignore = "builds a project with the asset pipeline"]
fn a_library_replaced_below_a_published_one_bakes_again() {
    let _alone = alone();
    let p = Project::new("below");
    p.add_a_font();
    p.copy_library("ttf-parser");
    let all = p.run();
    assert_ne!(all, "rebaked 0");
    p.put("game/src/main.rs", &format!("{MAIN}\n// Edited.\n"));
    assert_eq!(p.run(), "rebaked 0", "the game built again");

    // Cargo also reads the configuration above the folder it was called in,
    // and the one in its home.
    let folder = text(&p.dir.path().join("game/ttf-parser"));
    p.put("shell/.cargo/config.toml", &format!("paths = [{folder}]\n"));
    for (variable, dir) in [("PWD", "shell/deeper"), ("CARGO_HOME", "shell/.cargo")] {
        assert_eq!(p.run_built(variable, dir), all, "{variable}");
        assert_eq!(p.run(), all, "without the key again");
    }

    p.put("game/.cargo/config.toml", "paths = [\"ttf-parser\"]\n");
    assert_eq!(p.run(), all, "the library is a folder now");
    let before = p.baked();
    assert_eq!(p.run(), "rebaked 0", "the same program keeps its bake");
    // Twice as far from one letter to the next.
    p.edit(
        "game/ttf-parser/src/tables/hmtx.rs",
        "Some(metrics.advance)",
        "Some(metrics.advance.saturating_mul(2))",
    );
    assert_eq!(p.run(), all, "the old font was kept");
    assert_ne!(p.baked(), before);

    p.put("game/.cargo/config.toml", "");
    assert_eq!(p.run(), all, "the published library again");
    p.put("game/src/main.rs", MAIN);
    assert_eq!(p.run(), "rebaked 0", "the game built again");
}

/// The engine as a git dependency (`cargo xtask new --standalone --git`):
/// cargo lists none of its files, nor those of a library `paths` replaces
/// below it.
#[test]
#[ignore = "builds a project with the asset pipeline"]
fn a_library_replaced_with_the_engine_from_git_bakes_again() {
    let _alone = alone();
    let mut p = Project::new("from-git");
    p.engine_from_git();
    assert_eq!(p.run(), "rebaked 1");
    p.put("game/src/main.rs", &format!("{MAIN}\n// Edited.\n"));
    assert_eq!(p.run(), "rebaked 0", "the game built again");

    p.put("game/.cargo/config.toml", "paths = [\"hound\"]\n");
    assert_eq!(p.run(), "rebaked 1", "the library is a folder now");
    let before = p.baked();
    assert_eq!(p.run(), "rebaked 0", "the same program keeps its bake");
    p.edit_the_library();
    assert_eq!(p.run(), "rebaked 1", "the old sound was kept");
    assert_ne!(p.baked(), before);
}

/// The target folder where cargo puts it. A path dependency in another
/// repository, with its own lock file, is the project's: the game built again
/// keeps its bake. A direct dependency of the pipeline that `paths` in the
/// cargo configuration replaces by a folder, with the published one still in
/// the lock file, bakes again when it changes.
#[test]
#[ignore = "builds a project with the asset pipeline"]
fn a_project_keeps_its_bake_until_a_library_is_replaced() {
    let _alone = alone();
    let p = Project::new("usual");
    p.put(
        "sib/Cargo.toml",
        "[package]\nname = \"sib\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    );
    p.put("sib/src/lib.rs", "pub const N: u32 = 1;\n");
    let lock = "version = 4\n\n[[package]]\nname = \"sib\"\nversion = \"0.1.0\"\n";
    p.put("sib/Cargo.lock", lock);
    let more = "sib = { path = \"../sib\" }\n";
    p.put("game/Cargo.toml", &p.manifest("usual", more));
    assert_eq!(p.run(), "rebaked 1");
    p.put("game/src/main.rs", &format!("{MAIN}\n// Edited.\n"));
    assert_eq!(p.run(), "rebaked 0", "the game built again");
    p.put("sib/src/lib.rs", "pub const N: u32 = 22;\n");
    assert_eq!(p.run(), "rebaked 0", "the dependency edited");

    p.put("game/.cargo/config.toml", "paths = [\"hound\"]\n");
    assert_eq!(p.run(), "rebaked 1", "the library is a folder now");
    let before = p.baked();
    assert_eq!(p.run(), "rebaked 0", "the same program keeps its bake");
    p.edit_the_library();
    assert_eq!(p.run(), "rebaked 1", "the old sound was kept");
    assert_ne!(p.baked(), before);
}

/// What the projects below run: bake, and say how much of it was done.
const MAIN: &str = r#"use std::path::Path;
use trino_asset_pipeline::{Platform, bake_for_run};

fn main() {
    let (assets, out) = (Path::new("assets"), Path::new("baked/pc"));
    let report = bake_for_run(assets, Platform::Pc, out).unwrap();
    println!("rebaked {}", report.rebaked.len());
}
"#;

/// A `Path` as a TOML or Rust string, on Windows too.
fn text(path: &Path) -> String {
    format!("{:?}", path.display().to_string())
}

/// A game (in `game/`) with one sound, and beside its sources a copy of the
/// library that reads WAV files, which nothing uses until it is told to.
struct Project {
    dir: tempfile::TempDir,
    /// `CARGO_TARGET_DIR`.
    target: Option<PathBuf>,
    /// `CARGO_HOME`, for a project that downloads (the engine from git).
    home: Option<PathBuf>,
    library: PathBuf,
}

impl Project {
    fn new(name: &str) -> Project {
        let base = root().join("target/test-projects");
        std::fs::create_dir_all(&base).unwrap();
        let p = Project {
            dir: tempfile::tempdir_in(&base).unwrap(),
            target: None,
            home: None,
            library: published("hound"),
        };
        for file in ["src/lib.rs", "src/read.rs", "src/write.rs", "Cargo.toml"] {
            let source = std::fs::read_to_string(p.library.join(file)).unwrap();
            p.put(&format!("game/hound/{file}"), &source);
        }
        p.put("game/Cargo.toml", &p.manifest(name, ""));
        let lock = std::fs::read_to_string(root().join("Cargo.lock")).unwrap();
        p.put("game/Cargo.lock", &lock);
        p.put("game/src/main.rs", MAIN);
        p.put(
            "game/assets/manifest.toml",
            "version = 1\n\n[sounds.beep]\nfile = \"sounds/beep.wav\"\ncodec = \"pcm\"\n",
        );
        let beep = p.dir.path().join("game/assets/shared/sounds/beep.wav");
        std::fs::create_dir_all(beep.parent().unwrap()).unwrap();
        std::fs::copy(root().join("assets/shared/sounds/beep.wav"), beep).unwrap();
        p
    }

    /// The game's manifest, with `more` dependencies.
    fn manifest(&self, name: &str, more: &str) -> String {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [workspace]\n\n[dependencies]\ntrino-asset-pipeline = {{ path = {} }}\n{more}",
            text(&root().join("crates/asset-pipeline"))
        )
    }

    fn put(&self, name: &str, text: &str) {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn run(&self) -> String {
        let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        cargo
            .args(["run", "--quiet"])
            .args(self.home.is_none().then_some("--offline"))
            .current_dir(self.dir.path().join("game"))
            .env_remove("TRINO_BAKE")
            .env_remove("CARGO_BUILD_TARGET_DIR")
            .env_remove("CARGO_TARGET_DIR");
        if let Some(target) = &self.target {
            cargo.env("CARGO_TARGET_DIR", target);
        }
        if let Some(home) = &self.home {
            cargo.env("CARGO_HOME", home);
            // The libraries in it are the machine's: nothing is cleaned up.
            cargo.env("CARGO_CACHE_AUTO_CLEAN_FREQUENCY", "never");
        }
        let out = cargo.output().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{errors}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// The program as it was built, with `variable` naming a folder.
    fn run_built(&self, variable: &str, dir: &str) -> String {
        let program = format!("game/target/debug/below{}", std::env::consts::EXE_SUFFIX);
        let out = Command::new(self.dir.path().join(program))
            .current_dir(self.dir.path().join("game"))
            .env_remove("TRINO_BAKE")
            .env(variable, self.dir.path().join(dir))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn baked(&self) -> Vec<Vec<u8>> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.dir.path().join("game/baked/pc"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_none_or(|e| e != "toml"))
            .collect();
        files.sort();
        files.iter().map(|f| std::fs::read(f).unwrap()).collect()
    }

    fn add_a_font(&self) {
        let file = "RobotoCondensed-Bold.ttf";
        let to = self.dir.path().join("game/assets/shared/fonts").join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(root().join("assets/shared/fonts").join(file), to).unwrap();
        self.edit(
            "game/assets/manifest.toml",
            "[sounds.beep]",
            &format!(
                "[fonts.text]\nfile = \"fonts/{file}\"\nsize = 16\nchars = \"AV\"\n\
                 formats = {{ pc = \"RGBA8\" }}\n\n[sounds.beep]"
            ),
        );
    }

    /// The whole source of a published library, in `game/<name>`.
    fn copy_library(&self, name: &str) {
        copy(&published(name), &self.dir.path().join("game").join(name));
    }

    fn edit(&self, file: &str, from: &str, to: &str) {
        let old = std::fs::read_to_string(self.dir.path().join(file)).unwrap();
        let new = old.replace(from, to);
        assert_ne!(new, old, "{file} has no `{from}` now");
        self.put(file, &new);
    }

    /// The crates of the bake as they are here, in a repository of their
    /// own that the game names by its address. Cargo keeps what it clones in
    /// its home: this one's own, with the libraries already downloaded.
    fn engine_from_git(&mut self) {
        let engine = self.dir.path().join("engine");
        for krate in ["asset-pipeline", "core", "scene"] {
            let krate = format!("crates/{krate}");
            copy(&root().join(&krate), &engine.join(&krate));
        }
        std::fs::copy(root().join("Cargo.toml"), engine.join("Cargo.toml")).unwrap();
        self.edit(
            "engine/Cargo.toml",
            r#"["crates/*", "apps/*", "examples/*", "xtask"]"#,
            r#"["crates/*"]"#,
        );
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&engine)
                .output()
                .unwrap();
            let errors = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "git {args:?}: {errors}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "--quiet"]);
        git(&["add", "--all"]);
        git(&["commit", "--quiet", "--message", "engine"]);
        let commit = git(&["rev-parse", "HEAD"]);
        let address = format!("file://{}", engine.display());
        let path = format!("path = {}", text(&root().join("crates/asset-pipeline")));
        let source = format!("git = \"{address}\", rev = \"{commit}\"");
        self.edit("game/Cargo.toml", &path, &source);
        // The lock file as cargo writes it for these three, so that it looks
        // nothing up.
        for name in ["trino-asset-pipeline", "trino-core", "trino-scene"] {
            let package = format!(
                "name = \"{name}\"\nversion = \"{}\"\n",
                env!("CARGO_PKG_VERSION")
            );
            let from = format!("{package}source = \"git+{address}?rev={commit}#{commit}\"\n");
            self.edit("game/Cargo.lock", &package, &from);
        }
        let home = self.dir.path().join("cargo-home");
        std::fs::create_dir_all(&home).unwrap();
        let registry = published("hound");
        let registry = registry.ancestors().find(|d| d.ends_with("registry"));
        link(registry.unwrap(), &home.join("registry"));
        self.home = Some(home);
    }

    /// Read every sample at half its height.
    fn edit_the_library(&self) {
        let source = std::fs::read_to_string(self.library.join("src/lib.rs")).unwrap();
        let whole = "reader.read_le_i16().map(|x| x as i32)";
        let edited = source.replace(whole, "reader.read_le_i16().map(|x| x as i32 / 2)");
        assert_ne!(
            edited, source,
            "the library reads its samples elsewhere now"
        );
        self.put("game/hound/src/lib.rs", &edited);
    }
}

/// A folder with everything in it.
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let to = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(to, at).unwrap();
}

/// Where cargo keeps the source of a library the engine uses.
fn published(name: &str) -> PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    // This machine's libraries: the other targets' may not be downloaded.
    let rustc = Command::new("rustc").arg("-vV").output().unwrap().stdout;
    let host = String::from_utf8(rustc).unwrap();
    let host = host.lines().find_map(|l| l.strip_prefix("host: "));
    let out = Command::new(cargo)
        // Not `--offline`: it lists libraries no program here builds, which a
        // machine with an empty cache (CI after the lock file changed) never got.
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(["--filter-platform", host.unwrap()])
        .current_dir(root())
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{errors}");
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let packages = meta["packages"].as_array().unwrap();
    let package = packages.iter().find(|p| p["name"] == name).unwrap();
    let manifest = package["manifest_path"].as_str().unwrap();
    Path::new(manifest).parent().unwrap().to_path_buf()
}
