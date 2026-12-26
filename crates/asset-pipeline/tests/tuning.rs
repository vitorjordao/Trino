//! `[tuning.*]` (issue #184, ADR 0087): what the manifest refuses, the Rust a
//! table is written to, and the bake's error with the file and the line.

use std::path::Path;

use trino_asset_pipeline::tuning::{export, stale};
use trino_asset_pipeline::{Manifest, Platform, bake_all};

const ENTRY: &str = "version = 1\n\n[tuning.shop]\nfile = \"tuning/shop.tuning.ron\"\n\
                     rust = \"game/src/shop.rs\"\nlive = true\n";
const TABLE: &str = "(\n    version: 1,\n    types: (Item: (price: I32)),\n    \
                     tables: (sword: Item(price: 10)),\n)\n";

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "assets/manifest.toml", ENTRY);
    put(dir.path(), "assets/shared/tuning/shop.tuning.ron", TABLE);
    put(dir.path(), "game/src/lib.rs", "");
    dir
}

fn load(root: &Path) -> Result<Manifest, String> {
    Manifest::load(&root.join("assets/manifest.toml"))
}

#[test]
fn the_manifest_refuses_what_could_not_be_generated() {
    let dir = project();
    for (a, b, want) in [
        ("[tuning.shop]", "[tuning.Shop]", "tuning/Shop"),
        ("[tuning.shop]", "[tuning.type]", "tuning/type"),
        ("shop.tuning.ron", "shop.ron", "is a `*.tuning.ron`"),
        ("tuning/shop.t", "../shop.t", "is a `*.tuning.ron`"),
        ("game/src/shop.rs", "/tmp/shop.rs", "is a `.rs` under"),
        ("game/src/shop.rs", "../shop.rs", "is a `.rs` under"),
        ("game/src/shop.rs", "game/shop.txt", "is a `.rs` under"),
        ("live", "alive", "alive"),
    ] {
        put(dir.path(), "assets/manifest.toml", &ENTRY.replace(a, b));
        let e = load(dir.path()).expect_err(b);
        assert!(e.contains(want), "{b}: {e}");
    }
    // Two tables, one Rust file: each export would replace the other's.
    for (rust, fits) in [("shop.rs", false), ("/shop.rs", false), ("odds.rs", true)] {
        let more = format!(
            "\n[tuning.odds]\nfile = \"tuning/odds.tuning.ron\"\nrust = \"game/src/{rust}\"\n"
        );
        put(
            dir.path(),
            "assets/manifest.toml",
            &format!("{ENTRY}{more}"),
        );
        match load(dir.path()) {
            Ok(_) => assert!(fits, "{rust}"),
            Err(e) => assert!(
                !fits && e.contains("`tuning/odds` and `tuning/shop`"),
                "{e}"
            ),
        }
    }
}

/// An entry that names a file of the game's by mistake.
#[test]
fn an_export_never_replaces_code_it_did_not_write() {
    let dir = project();
    let m = load(dir.path()).unwrap();
    let rust = dir.path().join("game/src/shop.rs");
    for own in ["pub mod shop;\n", "\n// @generated from somewhere else\n"] {
        std::fs::write(&rust, own).unwrap();
        for e in [
            stale(&m, dir.path()).map(|_| ()).expect_err(own),
            export(&m, dir.path()).map(|_| ()).expect_err(own),
        ] {
            assert!(
                e.contains("game/src/shop.rs: this file has code of its own"),
                "{e}"
            );
        }
        assert_eq!(std::fs::read_to_string(&rust).unwrap(), own);
    }
    // Not UTF-8 is not an export's either; an empty file is free.
    std::fs::write(&rust, [0xff, 0xfe]).unwrap();
    assert!(export(&m, dir.path()).is_err());
    std::fs::write(&rust, "\n").unwrap();
    assert_eq!(export(&m, dir.path()).unwrap().len(), 1);
}

#[test]
fn the_rust_is_written_once_and_again_only_when_the_file_changes() {
    let dir = project();
    let m = load(dir.path()).unwrap();
    let rust = dir.path().join("game/src/shop.rs");
    assert_eq!(stale(&m, dir.path()).unwrap().len(), 1, "not written yet");
    assert_eq!(
        export(&m, dir.path()).unwrap().as_slice(),
        std::slice::from_ref(&rust)
    );
    let code = std::fs::read_to_string(&rust).unwrap();
    for part in [
        "pub struct Item {\n    pub price: i32,\n}",
        "pub struct Shop {\n    pub sword: Item,\n}",
        "const VERSION: u32 = 1;",
        "price: 10,",
        "include_bytes!(\"../../assets/shared/tuning/shop.tuning.ron\")",
    ] {
        assert!(code.contains(part), "{part}\n{code}");
    }
    assert!(export(&m, dir.path()).unwrap().is_empty());

    std::fs::write(&rust, code.replace('\n', "\r\n")).unwrap();
    assert!(export(&m, dir.path()).unwrap().is_empty(), "Windows' ends");

    // A comment is not a reason to compile the game again.
    let file = "assets/shared/tuning/shop.tuning.ron";
    put(dir.path(), file, &format!("// Prices.\n{TABLE}"));
    assert!(export(&m, dir.path()).unwrap().is_empty());
    put(dir.path(), file, &TABLE.replace("version: 1", "version: 2"));
    assert_eq!(export(&m, dir.path()).unwrap().len(), 1);
    let code = std::fs::read_to_string(&rust).unwrap();
    assert!(code.contains("const VERSION: u32 = 2;"), "{code}");

    // A table with a problem writes nothing.
    put(dir.path(), file, &TABLE.replace("price: 10", "prize: 10"));
    let e = export(&m, dir.path()).unwrap_err();
    assert!(
        e.contains(&format!("{file}:4:26: unknown field `prize`")),
        "{e}"
    );
    assert_eq!(std::fs::read_to_string(&rust).unwrap(), code);
}

#[test]
fn the_pc_alone_bakes_a_live_table_and_a_bad_one_stops_it() {
    let dir = project();
    let assets = dir.path().join("assets");
    let bake = |p: Platform| bake_all(&assets, p, &dir.path().join(p.key()));
    let has = |p| {
        let report = bake(p).unwrap_or_else(|e| panic!("{e}"));
        report.entries.iter().any(|e| e.logical == "tuning/shop")
    };
    assert!(has(Platform::Pc));
    for p in [Platform::N64, Platform::N3ds, Platform::Web] {
        assert!(!has(p), "{p:?}");
    }
    put(
        dir.path(),
        "assets/manifest.toml",
        &ENTRY.replace("live = true\n", ""),
    );
    assert!(!has(Platform::Pc), "not live");

    put(dir.path(), "assets/manifest.toml", ENTRY);
    let shared = "assets/shared/tuning/shop.tuning.ron";
    put(dir.path(), shared, &TABLE.replace("10", "1.5"));
    let e = bake(Platform::Pc).expect_err("a bad value").to_string();
    assert!(e.contains(&format!("{shared}:4:")), "{e}");
    // One set of constants for every target.
    put(dir.path(), shared, TABLE);
    put(dir.path(), "assets/n64/tuning/shop.tuning.ron", TABLE);
    let e = bake(Platform::Pc).expect_err("an override").to_string();
    assert!(e.contains("no per-platform override"), "{e}");
    let e = stale(&load(dir.path()).unwrap(), dir.path()).unwrap_err();
    assert!(e.contains("no per-platform override"), "{e}");
}
