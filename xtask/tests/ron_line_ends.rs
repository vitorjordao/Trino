//! The RON texts the engine writes end their lines the same way on every system
//! (`trino_scene::pretty_config`). Ron's own default is `\r\n` on Windows, where
//! a file saved in place would get both, and nothing would show it elsewhere:
//! so no other place in the sources may start from that default.

use std::path::{Path, PathBuf};

const ONLY: &str = "crates/scene/src/lib.rs";

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn pretty_ron_starts_from_the_one_configuration() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for dir in ["crates", "xtask/src", "apps", "examples"] {
        sources(&root.join(dir), &mut files);
    }
    let (mut found, mut calls) = (Vec::new(), 0);
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let name = file.strip_prefix(root).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        // The type's name, however it is written: a path, an alias, a `let`.
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            if code.contains("PrettyConfig") && !(name == ONLY && code.starts_with("pub fn ")) {
                found.push((name.clone(), i + 1));
            }
        }
        // And without its name: `Default::default()` as the argument.
        let code: String = (text.lines())
            .map(|line| line.split("//").next().unwrap().to_owned() + "\n")
            .collect();
        let writes = |call: &str| code.matches(call).count();
        let ron = writes("to_string_pretty(") + writes("writer_pretty(")
            - writes("serde_json::to_string_pretty(")
            - writes("serde_json::to_writer_pretty(");
        let ours = writes("pretty_config()") - writes("fn pretty_config()");
        assert!(
            ron <= ours,
            "{name}: {ron} pretty RON texts, {ours} of trino_scene::pretty_config()"
        );
        calls += ron;
    }
    assert!(
        calls >= 10,
        "only {calls} found: does this look in the right place?"
    );
    let elsewhere: Vec<_> = found.iter().filter(|(name, _)| name != ONLY).collect();
    assert!(
        elsewhere.is_empty(),
        "use trino_scene::pretty_config() instead of ron's own in {elsewhere:?}"
    );
    assert_eq!(
        found.len(),
        1,
        "where is trino_scene::pretty_config()? {found:?}"
    );
}

#[test]
fn the_one_configuration_writes_plain_line_ends() {
    let text = ron::ser::to_string_pretty(&vec![1, 2], trino_scene::pretty_config()).unwrap();
    assert_eq!(text, "[\n    1,\n    2,\n]");
}
