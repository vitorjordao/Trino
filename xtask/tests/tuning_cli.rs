//! `cargo xtask tuning check|export|diff` as a user runs it (issue #184, ADR
//! 0087), and the compile-time guard: a RON file edited without the export
//! stops the compiler at its line.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FILE: &str = "assets/shared/tuning/shop.tuning.ron";
const TABLE: &str = "(\n    version: 1,\n    types: (Item: (price: I32, odds: F32)),\n    \
                     tables: (\n        sword: Item(price: 10, odds: 0.5),\n        \
                     axe: Item(price: 20, odds: 0.25),\n    ),\n)\n";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace('\r', "")
}

fn tuning(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("tuning")
        .args(args)
        .arg("--project")
        .arg(project)
        .current_dir(root())
        .output()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(ok.status.success(), "{args:?}: {}", text(&ok.stderr));
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A project in a folder of its repository, as a game in a bigger one is.
fn project(repo: &Path) -> PathBuf {
    let p = repo.join("game");
    put(&p, "trino.toml", "[project]\nname = \"shop\"\n");
    put(
        &p,
        "assets/manifest.toml",
        "version = 1\n\n[tuning.shop]\nfile = \"tuning/shop.tuning.ron\"\n\
         rust = \"src/shop.rs\"\n",
    );
    put(&p, FILE, TABLE);
    put(&p, "src/lib.rs", "");
    p
}

#[test]
fn check_names_the_file_and_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let p = project(dir.path());
    let o = tuning(&p, &["check"]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("cargo xtask tuning export"));
    assert!(tuning(&p, &["export"]).status.success());
    let o = tuning(&p, &["check"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(
        text(&o.stdout),
        "ok  tuning/shop: version 1, 2 table(s), 4 value(s)\n"
    );
    for (a, b, want) in [
        ("price: 10", "prize: 10", ":5:21: unknown field `prize`"),
        ("price: 10, ", "", ":5:16: missing field `price`"),
        ("price: 10", "price: 1.5", ":5:28: `sword.price` is I32"),
    ] {
        put(&p, FILE, &TABLE.replace(a, b));
        let o = tuning(&p, &["check"]);
        assert!(!o.status.success(), "{b}");
        let e = text(&o.stderr);
        assert!(e.contains(&format!("{FILE}{want}")), "{b}: {e}");
    }
    assert!(!tuning(&p, &["chekc"]).status.success());
}

#[test]
fn diff_prints_the_table_of_two_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let p = project(dir.path());
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "one"]);
    let new = TABLE
        .replace("price: 10", "price: 12")
        .replace("version: 1", "version: 2");
    put(&p, FILE, &new);
    git(dir.path(), &["commit", "-q", "-a", "-m", "two"]);
    put(&p, FILE, &new.replace("0.25", "0.3"));

    let two = "### `tuning/shop` (version 1 → 2)\n\n| Field | Before | After |\n\
               |---|---|---|\n| `sword.price` | `10` | `12` |\n";
    let o = tuning(&p, &["diff", "HEAD~1", "HEAD"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), two);
    // Against what is on disk.
    let o = tuning(&p, &["diff", "HEAD~1"]);
    assert_eq!(
        text(&o.stdout),
        format!("{two}| `axe.odds` | `0.25` | `0.3` |\n")
    );
    let o = tuning(&p, &["diff", "HEAD", "HEAD"]);
    assert_eq!(text(&o.stdout), "No tuning value changed.\n");
    for bad in ["nope", "--output=x"] {
        let o = tuning(&p, &["diff", bad]);
        assert!(!o.status.success(), "{bad}");
        assert!(text(&o.stderr).contains("not a revision"), "{bad}");
    }
}

#[test]
fn the_engines_own_tables_are_written() {
    let o = tuning(&root(), &["check"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
}

/// `cargo check` of a crate that holds the generated file: it compiles, and
/// a renamed field stops it at the RON file's line.
#[test]
fn a_renamed_field_stops_the_compiler_at_its_line() {
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let p = project(dir.path());
    put(
        &p,
        "Cargo.toml",
        &format!(
            "[package]\nname = \"tuning-guard\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n\
             [dependencies]\ntrino-core = {{ path = {:?} }}\n\n[workspace]\n",
            root().join("crates/core")
        ),
    );
    put(
        &p,
        "src/lib.rs",
        "#![no_std]\n#![deny(warnings)]\nmod shop {\n    include!(\"shop.rs\");\n}\n\
         use trino_core::tuning::{Live, Tuning};\n\
         const _: () = assert!(shop::Shop::BAKED.axe.price == 20);\n\
         pub fn odds(t: &Live<shop::Shop>) -> f32 {\n    t.sword.odds\n}\n",
    );
    assert!(tuning(&p, &["export"]).status.success());
    let cargo = || {
        let o = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()))
            .args(["check", "--offline", "--quiet"])
            .current_dir(&p)
            .env(
                "CARGO_TARGET_DIR",
                root().join("target/test-projects/guard"),
            )
            .output()
            .unwrap();
        (o.status.success(), text(&o.stderr))
    };
    let (ok, e) = cargo();
    assert!(ok, "{e}");
    put(
        &p,
        FILE,
        &TABLE.replace("sword: Item(price", "sword: Item(prize"),
    );
    let (ok, e) = cargo();
    assert!(!ok, "stale constants compiled");
    assert!(
        e.contains(&format!("{FILE}:5: this line is not the one")),
        "{e}"
    );
    assert!(e.contains("cargo xtask tuning export"), "{e}");
}
