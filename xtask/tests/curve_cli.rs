//! Authored curves (issue #183): `examples/castle64/src/curves_gen.rs` is
//! generated from `examples/castle64/curves/selftest.curve.ron`, and the
//! cookbook shows that file. Fix a failure with
//!
//! ```sh
//! cargo xtask curve export examples/castle64/curves/selftest.curve.ron examples/castle64/src/curves_gen.rs
//! ```

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "examples/castle64/curves/selftest.curve.ron";
const GENERATED: &str = "examples/castle64/src/curves_gen.rs";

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

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn the_generated_curve_matches_its_ron_source() {
    let def = trino_scene::curve::CurveDef::load(&root().join(SOURCE)).unwrap();
    let code = def.to_rust("SELFTEST", "selftest.curve.ron").unwrap();
    let committed = std::fs::read_to_string(root().join(GENERATED)).unwrap();
    assert!(
        committed == code,
        "{GENERATED} is stale — regenerate it with `cargo xtask curve export {SOURCE} {GENERATED}`"
    );
}

#[test]
fn the_cookbook_shows_the_curve_file_as_it_is() {
    let cookbook = std::fs::read_to_string(root().join("docs/COOKBOOK.md")).unwrap();
    let marker = format!("<!-- curve-file: {SOURCE} -->");
    let after = cookbook
        .split_once(&marker)
        .unwrap_or_else(|| panic!("docs/COOKBOOK.md has no `{marker}`"))
        .1;
    let block = after
        .split_once("```ron\n")
        .and_then(|(_, b)| b.split_once("```"))
        .map(|(b, _)| b)
        .expect("a ```ron block after the marker");
    let file = std::fs::read_to_string(root().join(SOURCE)).unwrap();
    assert_eq!(
        block, file,
        "the cookbook's curve file differs from {SOURCE}"
    );
}

#[test]
fn check_and_export_run_through_the_binary() {
    let o = xtask(&["curve", "check", SOURCE]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    assert!(
        out.contains("5 key(s) over 0..1") && out.contains("after PingPong"),
        "{out}"
    );

    // Export to a scratch file: the same bytes as the committed one, named
    // from the file, or from --name.
    let dir = std::env::temp_dir().join(format!("trino-curve-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out_file = dir.join("out.rs");
    let o = xtask(&["curve", "export", SOURCE, out_file.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(
        std::fs::read_to_string(&out_file).unwrap(),
        std::fs::read_to_string(root().join(GENERATED)).unwrap()
    );
    let o = xtask(&[
        "curve",
        "export",
        SOURCE,
        out_file.to_str().unwrap(),
        "--name",
        "GLOW_SIZE",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(
        std::fs::read_to_string(&out_file)
            .unwrap()
            .contains("pub const GLOW_SIZE: Curve<'static>")
    );

    // A broken file fails with its name and the key.
    let bad = dir.join("bad.curve.ron");
    std::fs::write(
        &bad,
        "(version: 1, keys: [(time: 1, value: 0), (time: 0, value: 1)])",
    )
    .unwrap();
    let o = xtask(&["curve", "check", bad.to_str().unwrap()]);
    assert!(!o.status.success());
    let err = text(&o.stderr);
    assert!(
        err.contains("bad.curve.ron") && err.contains("key 1: time 0 is not after key 0"),
        "{err}"
    );
    let o = xtask(&["curve", "export", bad.to_str().unwrap(), "x.rs"]);
    assert!(!o.status.success());

    // Usage mistakes print the usage.
    for args in [&["curve"][..], &["curve", "check"], &["curve", "frob"]] {
        let o = xtask(args);
        assert!(!o.status.success());
        assert!(text(&o.stderr).contains("cargo xtask curve check"));
    }
    let o = xtask(&["curve", "export", "notes.txt", "x.rs"]);
    assert!(text(&o.stderr).contains("give --name"));
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}
