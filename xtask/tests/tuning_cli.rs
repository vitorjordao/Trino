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
        .current_dir(project)
        .env_remove("TRINO_PROJECT")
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
    put(
        &p,
        "trino.toml",
        "[project]\nname = \"shop\"\ntitle = \"Shop\"\nplatforms = [\"pc\"]\n",
    );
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
    // A table the first revision's manifest didn't have.
    let manifest = std::fs::read_to_string(p.join("assets/manifest.toml")).unwrap();
    let more = "[tuning.odds]\nfile = \"tuning/odds.tuning.ron\"\nrust = \"src/odds.rs\"\n";
    put(&p, "assets/manifest.toml", &format!("{manifest}\n{more}"));
    put(
        &p,
        "assets/shared/tuning/odds.tuning.ron",
        "(version: 1, types: (Chance: (luck: F32)), tables: (day: Chance(luck: 0.5)))",
    );
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "two"]);
    put(&p, FILE, &new.replace("0.25", "0.3"));

    let odds = "### `tuning/odds` (new, version 1)\n\n| Field | Before | After |\n\
                |---|---|---|\n| `day.luck` | — | `0.5` |\n\n";
    let two = "### `tuning/shop` (version 1 → 2)\n\n| Field | Before | After |\n\
               |---|---|---|\n| `sword.price` | `10` | `12` |\n";
    let o = tuning(&p, &["diff", "HEAD~1", "HEAD"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), format!("{odds}{two}"));
    // Against what is on disk.
    let o = tuning(&p, &["diff", "HEAD~1"]);
    assert_eq!(
        text(&o.stdout),
        format!("{odds}{two}| `axe.odds` | `0.25` | `0.3` |\n")
    );
    let o = tuning(&p, &["diff", "HEAD", "HEAD"]);
    assert_eq!(text(&o.stdout), "No tuning value changed.\n");
    for bad in ["nope", "--output=x"] {
        let o = tuning(&p, &["diff", bad]);
        assert!(!o.status.success(), "{bad}");
        assert!(text(&o.stderr).contains("not a revision"), "{bad}");
    }
    // A revision with a table that doesn't read, or without its file: the
    // others are compared, and the output says which one isn't.
    let shown = "| `sword.price` | `12` | `10` |";
    for broken in [Some("(version: 1"), None] {
        let path = p.join("assets/shared/tuning/odds.tuning.ron");
        match broken {
            Some(t) => std::fs::write(&path, t).unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        put(&p, FILE, TABLE);
        // On disk it is an error, to be fixed.
        assert!(!tuning(&p, &["diff", "HEAD"]).status.success());
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "broken"]);
        let good = if broken.is_some() { "HEAD~1" } else { "HEAD~2" };
        for (revs, line) in [
            ([good, "HEAD"], shown),
            (["HEAD", good], "| `sword.price` | `10` | `12` |"),
        ] {
            let o = tuning(&p, &["diff", revs[0], revs[1]]);
            assert!(o.status.success(), "{}", text(&o.stderr));
            let out = text(&o.stdout);
            assert!(out.contains("### `tuning/odds` (not compared)"), "{out}");
            assert!(out.contains("odds.tuning.ron"), "{out}");
            assert!(out.contains(line), "{out}");
        }
    }
}

#[test]
fn the_engines_own_tables_are_written() {
    let o = tuning(&root(), &["check"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
}

/// Every kind of field, with numbers that a rounded print would move.
const KINDS: &str = r#"(
    version: 7,
    types: (
        Foe: (
            name: Text, speed: F32, health: I32, boss: Bool, home: Vec3, aim: Vec2, tint: Color,
            drops: List(Drop, 2), grid: List(List(I32, 2), 3), odds: List(F32, 20),
        ),
        Drop: (item: Text, chance: F32),
    ),
    tables: (
        grunt: Foe(
            name: "a \"g\" \\ {é}", speed: 0.1, health: -2147483648, boss: true,
            home: (1, -2.5, 1e-7), aim: (16777217, 3.1415927), tint: (1, 2, 3),
            drops: [(item: "", chance: 0.33333334), (item: "b", chance: 1)],
            grid: [[1, 2], [3, 4], [5, 6]],
            odds: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20.0001],
        ),
        brute: Foe(
            name: "", speed: 3e38, health: 1, boss: false, home: (0, 0, 0), aim: (0, 0),
            tint: (9, 8, 7, 6), drops: [(item: "", chance: 0), (item: "", chance: 0)],
            grid: [[0, 0], [0, 0], [0, 0]],
            odds: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
    ),
)
"#;

/// A program that holds the generated Rust: its constants are the values the
/// blob gives, and once a field is renamed in the RON file rustc stops at the
/// file's line.
#[test]
fn a_renamed_field_stops_the_compiler_at_its_line() {
    let base = root().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let p = project(dir.path());
    put(&p, FILE, KINDS);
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
        "src/main.rs",
        "#![deny(warnings)]\nmod shop {\n    include!(\"shop.rs\");\n}\n\
         use shop::Shop;\nuse trino_core::tuning::{Tuning, parse};\n\
         const _: () = assert!(Shop::BAKED.brute.health == 1 && Shop::VERSION == 7);\n\
         fn main() {\n    let blob = std::fs::read(\"shop.ttun\").unwrap().leak();\n    \
         assert_eq!(parse::<Shop>(blob), Ok((7, *Shop::BAKED)));\n}\n",
    );
    let def = trino_scene::tuning::TuningDef::from_ron(KINDS).unwrap();
    std::fs::write(p.join("shop.ttun"), def.to_blob()).unwrap();
    let o = tuning(&p, &["export"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let cargo = |what: &str| {
        let o = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()))
            .args([what, "--offline", "--quiet"])
            .current_dir(&p)
            .env("CARGO_TARGET_DIR", base.join("tuning-guard"))
            .output()
            .unwrap();
        (o.status.success(), text(&o.stderr))
    };
    let (ok, e) = cargo("run");
    assert!(ok, "{e}");
    put(&p, FILE, &KINDS.replace("speed: 0.1", "sped: 0.1"));
    let (ok, e) = cargo("build");
    assert!(!ok, "stale constants compiled");
    let line = KINDS
        .lines()
        .position(|l| l.contains("speed: 0.1"))
        .unwrap()
        + 1;
    assert!(
        e.contains(&format!("{FILE}:{line}: this line is not the one")),
        "{e}"
    );
    assert!(e.contains("cargo xtask tuning export"), "{e}");
}
