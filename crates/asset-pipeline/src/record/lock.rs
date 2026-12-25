//! Which libraries a build of this crate links, read from its `Cargo.lock`:
//! half of the pipeline's version ([`super::tool_version`]). `build.rs`
//! includes this file, so it uses the standard library alone.
//!
//! The lock that counts is the one of the workspace being built, not the
//! engine's: a game with the engine as a submodule links the versions its
//! own lock names, while `engine/Cargo.lock` lies nearer to this crate. A
//! build writes into `<workspace>/target` unless it is told otherwise, so
//! that lock is found from the build's own output folder.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The crates whose sources `build.rs` hashes itself.
const OURS: [&str; 3] = ["trino-asset-pipeline", "trino-core", "trino-scene"];

/// Libraries that only other programs' options bring under the ones a bake
/// uses, and that touch none of its bytes: a TIFF reader (glTF textures are
/// PNG or JPEG), a hash function for maps, a trait for random numbers. A
/// lock lists them for its whole workspace, so without this the engine's
/// and a game's would differ with the same versions of everything. Any
/// other library counts.
const BESIDE_THE_POINT: [&str; 3] = ["foldhash", "rand_core", "tiff"];

/// One `[[package]]` of a lock file.
#[derive(Default)]
struct Package {
    name: String,
    version: String,
    source: String,
    checksum: String,
    dependencies: Vec<String>,
}

impl Package {
    /// Whether a lock's dependency line (`name`, `name version` or
    /// `name version (source)`, as short as the lock can say it) is this.
    fn is(&self, line: &str) -> bool {
        let mut words = line.split(' ');
        words.next() == Some(&self.name)
            && words.next().is_none_or(|v| v == self.version)
            && words.next().is_none_or(|s| {
                let s = s.trim_matches(['(', ')']);
                // The line leaves out a git source's commit.
                s == self.source || self.source.split('#').next() == Some(s)
            })
    }
}

/// Cargo writes the file: one key a line, a dependency a line.
fn parse(lock: &str) -> Vec<Package> {
    let mut out: Vec<Package> = Vec::new();
    let mut table = false;
    for line in lock.lines().map(str::trim) {
        if line.starts_with('[') {
            table = line == "[[package]]";
            if table {
                out.push(Package::default());
            }
            continue;
        }
        let Some(p) = out.last_mut().filter(|_| table) else {
            continue;
        };
        if let Some(dep) = line.strip_prefix('"') {
            p.dependencies
                .push(dep.trim_end_matches(',').trim_end_matches('"').to_string());
        } else if let Some((key, value)) = line.split_once(" = ") {
            let value = value.trim_matches('"').to_string();
            match key {
                "name" => p.name = value,
                "version" => p.version = value,
                "source" => p.source = value,
                "checksum" => p.checksum = value,
                _ => {}
            }
        }
    }
    out
}

/// The dependencies a manifest always has: `[dependencies]` without the
/// optional ones (the watcher bakes nothing).
pub fn required(manifest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut table = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            table = line == "[dependencies]";
        } else if table
            && !line.starts_with('#')
            && !line.contains("optional = true")
            && let Some((name, _)) = line.split_once(" = ")
        {
            out.push(name.to_string());
        }
    }
    out
}

/// Name, version, source and checksum of every library reached from the
/// `required` dependencies of this crate, a line each. `None` when the lock
/// can't tell: this crate is not in it, or a library has nothing that
/// stands for its content (a path one, a `[patch]`).
pub fn libraries(lock: &str, required: &[String]) -> Option<String> {
    let packages = parse(lock);
    let find = |line: &str| packages.iter().position(|p| p.is(line));
    let mut todo: Vec<usize> = Vec::new();
    let ours = |name: &str| OURS.contains(&name);
    for krate in packages.iter().filter(|p| ours(&p.name)) {
        for dep in &krate.dependencies {
            let name = dep.split(' ').next()?;
            if !ours(name) && required.iter().any(|r| r == name) {
                todo.push(find(dep)?);
            }
        }
    }
    // Every one of them must be there, or the lock is another project's.
    for name in required.iter().filter(|n| !ours(n)) {
        todo.iter().find(|i| packages[**i].name == *name)?;
    }
    let mut seen = BTreeMap::new();
    while let Some(i) = todo.pop() {
        if seen.contains_key(&i) {
            continue;
        }
        let p = &packages[i];
        // A git source names its commit.
        if p.checksum.is_empty() && !p.source.contains('#') {
            return None;
        }
        seen.insert(
            i,
            format!("{} {} {} {}\n", p.name, p.version, p.source, p.checksum),
        );
        for dep in &p.dependencies {
            if !BESIDE_THE_POINT.contains(&dep.split(' ').next()?) {
                todo.push(find(dep)?);
            }
        }
    }
    let mut lines: Vec<String> = seen.into_values().collect();
    lines.sort();
    Some(lines.concat())
}

/// Every package a lock names, and whether one of that name is a folder:
/// cargo writes no source for a member, a path dependency or a `[patch]`
/// with a folder.
pub fn in_folders(lock: &str) -> HashMap<String, bool> {
    let mut out = HashMap::new();
    for p in parse(lock) {
        *out.entry(p.name).or_insert(false) |= p.source.is_empty();
    }
    out
}

/// Whether a cargo configuration moves the target folder: it has the key
/// `build.target-dir` or `build.build-dir`. The same words in a comment, in
/// an alias (`--target-dir` there is of that command alone) or in another
/// table move nothing. With the words in it, what this doesn't read (a
/// string of many lines, an escape in a name) may move it.
fn moves_the_target(config: &str) -> bool {
    const KEYS: [&str; 2] = ["target-dir", "build-dir"];
    if !KEYS.iter().any(|k| config.contains(k)) {
        return false;
    }
    if ["\"\"\"", "'''"].iter().any(|q| config.contains(q)) {
        return true;
    }
    let plain = |name: &str| name.replace(['"', '\'', ' ', '\t'], "");
    let mut table = String::new();
    for line in config.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        let name = if let Some(header) = line.strip_prefix('[') {
            let Some((name, _)) = header.split_once(']') else {
                return true;
            };
            table = plain(name);
            table.clone()
        } else if let Some((key, _)) = line.split_once('=') {
            let dot = if table.is_empty() { "" } else { "." };
            format!("{table}{dot}{}", plain(key))
        } else {
            continue;
        };
        let inline = name == "build" && !line.starts_with('[');
        let key = name.strip_prefix("build.");
        if inline || name.contains('\\') || key.is_some_and(|k| KEYS.contains(&k)) {
            return true;
        }
    }
    false
}

/// The lock of the workspace whose build writes into `out_dir` (cargo's
/// `OUT_DIR`): the `Cargo.lock` beside the `target` folder it is in. `None`
/// when that may be another workspace's: `redirected` (the environment
/// moves the target folder) or a cargo configuration above does.
pub fn of_build(out_dir: &Path, redirected: bool) -> Option<PathBuf> {
    if redirected {
        return None;
    }
    let target = out_dir
        .ancestors()
        .find(|d| d.file_name().is_some_and(|n| n == "target"))?;
    let root = target.parent()?;
    for dir in root.ancestors() {
        for config in [".cargo/config.toml", ".cargo/config"] {
            if std::fs::read_to_string(dir.join(config)).is_ok_and(|text| moves_the_target(&text)) {
                return None;
            }
        }
    }
    let lock = root.join("Cargo.lock");
    lock.is_file().then_some(lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"version = 4

[[package]]
name = "game"
version = "1.0.0"
dependencies = [
 "other",
 "trino-asset-pipeline",
]

[[package]]
name = "gltf"
version = "1.4.1"
source = "registry+https://example.org/index"
checksum = "aa"
dependencies = [
 "png 0.18.1",
]

[[package]]
name = "notify"
version = "8.0.0"
source = "registry+https://example.org/index"
checksum = "bb"

[[package]]
name = "other"
version = "2.0.0"
source = "registry+https://example.org/index"
checksum = "cc"
dependencies = [
 "png 0.17.0",
]

[[package]]
name = "png"
version = "0.17.0"
source = "registry+https://example.org/index"
checksum = "dd"

[[package]]
name = "png"
version = "0.18.1"
source = "registry+https://example.org/index"
checksum = "ee"

[[package]]
name = "ron"
version = "0.12.0"
source = "git+https://example.org/ron?rev=1#1234"

[[package]]
name = "trino-asset-pipeline"
version = "0.2.0"
dependencies = [
 "gltf",
 "notify",
 "png 0.18.1",
 "trino-core",
 "trino-scene",
]

[[package]]
name = "trino-core"
version = "0.2.0"

[[package]]
name = "trino-scene"
version = "0.2.0"
dependencies = [
 "ron",
 "trino-core",
]

[metadata]
name = "not a package"
"#;

    fn wanted() -> Vec<String> {
        ["gltf", "png", "ron", "trino-core"]
            .map(String::from)
            .into()
    }

    #[test]
    fn the_libraries_a_bake_uses_are_told_and_no_others() {
        let l = libraries(LOCK, &wanted()).unwrap();
        let names: Vec<&str> = l
            .lines()
            .map(|l| l.split(" registry").next().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "gltf 1.4.1",
                "png 0.18.1",
                "ron 0.12.0 git+https://example.org/ron?rev=1#1234 "
            ]
        );
        // What the game or the watcher uses changes nothing.
        for (a, b) in [("cc", "c0"), ("dd", "d0"), ("bb", "b0"), ("8.0.0", "8.0.1")] {
            let lock = LOCK.replace(a, b);
            assert_ne!(lock, LOCK);
            assert_eq!(libraries(&lock, &wanted()).as_ref(), Some(&l), "{a}");
        }
        // A version, a checksum, a commit, a library below another: they do.
        for (a, b) in [
            ("0.18.1", "0.18.2"),
            ("\"aa\"", "\"a0\""),
            ("\"ee\"", "\"e0\""),
            ("#1234", "#1235"),
        ] {
            let other = libraries(&LOCK.replace(a, b), &wanted()).unwrap();
            assert_ne!(other, l, "{a}");
        }
    }

    /// The same versions in the engine's workspace, where the editor's
    /// clipboard turns on `image`'s TIFF, and in a game's, where nothing does.
    #[test]
    fn a_game_with_the_engines_versions_has_the_engines_libraries() {
        let png = " \"png 0.18.1\",\n]\n\n[[package]]\nname = \"notify\"";
        let with = |name: &str| {
            let dep = png.replacen(",\n", &format!(",\n \"{name}\",\n"), 1);
            let lock = LOCK.replace(png, &dep);
            assert_ne!(lock, LOCK);
            let source = "source = \"registry+x\"\nchecksum = \"99\"";
            let package =
                format!("[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n{source}\n");
            libraries(
                &lock.replace("[metadata]", &format!("{package}\n[metadata]")),
                &wanted(),
            )
        };
        let l = libraries(LOCK, &wanted());
        assert_eq!(with("tiff"), l);
        assert_ne!(with("unheard-of"), l, "only the ones known not to matter");
        assert!(with("unheard-of").is_some());
    }

    #[test]
    fn a_lock_that_cannot_tell_says_so() {
        // A `[patch]` with a folder: nothing stands for its content.
        let patched = LOCK.replace("checksum = \"ee\"\n", "");
        assert_eq!(libraries(&patched, &wanted()), None);
        // Another project's, or a library of ours it does not have.
        assert_eq!(libraries("version = 4\n", &wanted()), None);
        let mut more = wanted();
        more.push("hound".into());
        assert_eq!(libraries(LOCK, &more), None);
    }

    #[test]
    fn a_lock_tells_the_packages_in_folders() {
        let p = in_folders(LOCK);
        assert_eq!(p.get("game"), Some(&true));
        assert_eq!(p.get("gltf"), Some(&false));
        assert_eq!(p.get("ron"), Some(&false), "a git source");
        assert_eq!(p.get("not a package"), None);
        // Two of one name, one of them a folder.
        let two = LOCK.replacen("version = \"0.17.0\"\nsource", "version = \"0.17.0\"\n#", 1);
        assert_ne!(two, LOCK);
        assert_eq!(in_folders(&two).get("png"), Some(&true));
    }

    #[test]
    fn the_engines_own_manifest_and_lock_are_read() {
        let manifest = include_str!("../../Cargo.toml");
        let required = required(manifest);
        for name in ["png", "gltf", "vorbis_rs", "basis-universal", "toml_edit"] {
            assert!(required.iter().any(|r| r == name), "{name}: {required:?}");
        }
        for name in ["notify", "tempfile", "watch"] {
            assert!(!required.iter().any(|r| r == name), "{name}: {required:?}");
        }
        let lock = include_str!("../../../../Cargo.lock");
        let l = libraries(lock, &required).unwrap();
        for name in ["png ", "flate2 ", "image ", "zune-jpeg "] {
            assert!(l.lines().any(|l| l.starts_with(name)), "{name}\n{l}");
        }
    }

    /// A command of the project's own (an alias of the engine's tool, built
    /// apart) names the option without moving the project's target folder.
    #[test]
    fn a_configuration_moves_the_target_folder_by_its_keys_alone() {
        for moved in [
            "[build]\ntarget-dir = \"out\"\n",
            "[build]\njobs = 2\nbuild-dir = \"out\"\n",
            "build.target-dir = \"out\"\n",
            "build = { \"target-dir\" = \"out\" }\n",
            "[ build ] # ours\n'build-dir' = 'out'\n",
            "[build]\r\ntarget-dir=\"out\"\r\n",
            "[alias]\nt = \"test\"\n[build]\ntarget-dir = \"out\"\n",
            // Not read: it may.
            "[build\ntarget-dir = \"out\"\n",
            "[\"b\\u0075ild\"]\ntarget-dir = \"out\"\n",
            "[env]\nNOTE = \"\"\"\n[build]\nbuild-dir = 1\n\"\"\"\n",
        ] {
            assert!(moves_the_target(moved), "{moved}");
        }
        for still in [
            "",
            "[build]\njobs = 2\n",
            "[build]\n# target-dir = \"out\"\n",
            "[alias]\ntool = \"run --target-dir target/tool -p tool --\"\n",
            "[alias]\ntarget-dir = \"run -p tool\"\n",
            "[alias]\ntool = [\n  \"run\",\n  \"--target-dir=target/tool\",\n]\n",
            "[build]\njobs = 2\n[env]\ntarget-dir = \"x\"\n",
        ] {
            assert!(!moves_the_target(still), "{still}");
        }
    }

    /// The engine as a submodule: the game's build writes into the game's
    /// `target`, xtask's into the engine's.
    #[test]
    fn the_lock_of_the_workspace_being_built_is_the_one() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let engine = game.join("engine");
        std::fs::create_dir_all(engine.join(".cargo")).unwrap();
        for root in [&game, &engine] {
            std::fs::write(root.join("Cargo.lock"), "").unwrap();
        }
        let alias = "[alias]\nxtask = \"run -p xtask --\"\n";
        std::fs::write(engine.join(".cargo/config.toml"), alias).unwrap();
        let out = |root: &Path| root.join("target/debug/build/x-1/out");
        let of = |root: &Path| of_build(&out(root), false);
        assert_eq!(of(&game), Some(game.join("Cargo.lock")));
        assert_eq!(of(&engine), Some(engine.join("Cargo.lock")));

        // A project of the engine's own tests, inside its target folder.
        let nested = engine.join("target/projects/p");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(of(&nested), None, "it has no lock yet");
        std::fs::write(nested.join("Cargo.lock"), "").unwrap();
        assert_eq!(of(&nested), Some(nested.join("Cargo.lock")));

        // A target folder that is not beside its lock: whose is it?
        assert_eq!(of_build(&out(&game), true), None, "by the environment");
        assert_eq!(of_build(&dir.path().join("cache/debug/out"), false), None);
        std::fs::create_dir_all(game.join(".cargo")).unwrap();
        let tool = "# --target-dir: apart\n[alias]\ntool = \"run --target-dir target/tool\"\n";
        std::fs::write(game.join(".cargo/config.toml"), tool).unwrap();
        assert_eq!(of(&game), Some(game.join("Cargo.lock")), "an alias");
        assert_eq!(of(&engine), Some(engine.join("Cargo.lock")));
        let moved = "[build]\ntarget-dir = \"engine/target\"\n";
        std::fs::write(game.join(".cargo/config.toml"), moved).unwrap();
        assert_eq!(of(&engine), None, "by the game's configuration");
    }
}
