//! `paths` in cargo's configuration: folders cargo builds instead of the
//! published libraries the lock file names. The lock file says nothing of
//! it, and the program's own list of files ([`super::program`]) names such a
//! folder only where the program reaches it through packages in folders.
//! So the program reads the configuration itself, when it bakes.
//!
//! `build.rs` can't do it: cargo doesn't run it again when `paths` starts to
//! replace a library below a published one (#250). Nor is it needed often:
//! without a `paths` key this is a look at a few files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// More folders than this under one entry of `paths`, and it may hold
/// anything.
const MOST_FOLDERS: usize = 10_000;

/// Whether `paths` replaces, or may replace, one of these `libraries` in a
/// program of the workspace at `root`. Cargo looks for its configuration
/// from the folder it is called in: that is the workspace, or where this
/// program was started (`cargo run --manifest-path`), and always `home`.
pub fn replaces(
    root: &Path,
    started: &[PathBuf],
    home: Option<&Path>,
    libraries: &HashSet<&str>,
) -> bool {
    let mut from = vec![root.to_path_buf()];
    from.extend(started.iter().cloned());
    let mut files = Vec::new();
    for dir in from.iter().flat_map(|d| d.ancestors()) {
        files.extend(file_in(&dir.join(".cargo")));
    }
    files.extend(home.and_then(file_in));
    let mut read = HashSet::new();
    while let Some(file) = files.pop() {
        if !read.insert(file.clone()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        // Cargo would have stopped at one it can't read: it changed since.
        let Ok(config) = text.parse::<toml::Table>() else {
            return true;
        };
        let near = file.parent().unwrap_or(root);
        for entry in strings(config.get("include")) {
            files.push(near.join(entry));
        }
        // A path in a configuration starts beside its `.cargo` folder.
        let base = near.parent().unwrap_or(near);
        for entry in strings(config.get("paths")) {
            if holds(&base.join(entry), libraries) {
                return true;
            }
        }
    }
    false
}

/// The configuration in a `.cargo` folder; the old name wins, as in cargo.
fn file_in(dir: &Path) -> Option<PathBuf> {
    ["config", "config.toml"]
        .map(|name| dir.join(name))
        .into_iter()
        .find(|p| p.is_file())
}

/// The strings of a list, or of the tables with a `path` in it; one alone
/// counts as a list of one.
fn strings(value: Option<&toml::Value>) -> Vec<&str> {
    let list = match value {
        Some(toml::Value::Array(list)) => list.as_slice(),
        Some(one) => std::slice::from_ref(one),
        None => &[],
    };
    let path = |v: &toml::Value| v.get("path").and_then(toml::Value::as_str).is_some();
    list.iter()
        .filter_map(|v| {
            if path(v) {
                v.get("path")?.as_str()
            } else {
                v.as_str()
            }
        })
        .collect()
}

/// Whether a package of one of these names is in `dir` or below it, where
/// cargo looks too. True for a folder that can't tell: it is gone, or a
/// manifest in it can't be read.
fn holds(dir: &Path, libraries: &HashSet<&str>) -> bool {
    let mut todo = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(d) = todo.pop() {
        seen += 1;
        let Ok(entries) = std::fs::read_dir(&d) else {
            return true;
        };
        if seen > MOST_FOLDERS {
            return true;
        }
        for e in entries.flatten() {
            let name = e.file_name();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if name == "Cargo.toml" {
                let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                let Ok(manifest) = text.parse::<toml::Table>() else {
                    return true;
                };
                let package = manifest.get("package").and_then(|p| p.get("name"));
                if package
                    .and_then(toml::Value::as_str)
                    .is_some_and(|n| libraries.contains(n))
                {
                    return true;
                }
            } else if is_dir && name != "target" && !name.to_string_lossy().starts_with('.') {
                todo.push(e.path());
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Disk(tempfile::TempDir);

    impl Disk {
        /// A workspace in `home/work/game`, a published library's copy
        /// beside it, one the bake doesn't use, and a repository of two.
        fn new() -> Disk {
            let d = Disk(tempfile::tempdir().unwrap());
            d.package("home/work/ttf-parser", "ttf-parser");
            d.package("home/work/winit", "winit");
            d.put(
                "home/work/fonts/Cargo.toml",
                "[workspace]\nmembers = [\"a\"]\n",
            );
            d.package("home/work/fonts/crates/parser", "ttf-parser");
            d.put("home/work/game/Cargo.toml", "[workspace]\n");
            d.put("elsewhere/x", "");
            d
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        fn put(&self, name: &str, text: &str) {
            let path = self.path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn package(&self, dir: &str, name: &str) {
            let text = format!("[package]\nname = \"{name}\"\n");
            self.put(&format!("{dir}/Cargo.toml"), &text);
        }

        fn told(&self) -> bool {
            let bake = HashSet::from(["ttf-parser", "hound"]);
            replaces(
                &self.path("home/work/game"),
                &[self.path("elsewhere")],
                Some(&self.path("home/.cargo-home")),
                &bake,
            )
        }

        /// What a configuration in this file says, alone.
        fn with(&self, file: &str, text: &str) -> bool {
            self.put(file, text);
            let told = self.told();
            std::fs::remove_file(self.path(file)).unwrap();
            told
        }
    }

    const OURS: &str = "home/work/game/.cargo/config.toml";

    #[test]
    fn a_library_of_the_bake_in_paths_is_seen_wherever_cargo_reads_it() {
        let d = Disk::new();
        assert!(!d.told(), "no configuration");
        assert!(d.with(OURS, "paths = [\"../ttf-parser\"]\n"));
        assert!(d.with(
            "home/work/game/.cargo/config",
            "paths = [\"../ttf-parser\"]"
        ));
        // Above the workspace, where cargo was called, and in its home.
        assert!(d.with("home/.cargo/config.toml", "paths = [\"work/ttf-parser\"]"));
        let entry = format!("paths = [{:?}]\n", d.path("home/work/ttf-parser"));
        assert!(d.with("elsewhere/.cargo/config.toml", &entry));
        assert!(d.with("home/.cargo-home/config.toml", &entry));
        // The second of a list, and one inside a repository of several.
        assert!(d.with(OURS, "paths = [\"../winit\", \"../ttf-parser\"]\n"));
        assert!(d.with(OURS, "paths = [\"../fonts\"]\n"));
    }

    #[test]
    fn a_configuration_without_one_changes_nothing() {
        let d = Disk::new();
        for text in [
            "",
            "[build]\njobs = 2\n",
            "# paths = [\"../ttf-parser\"]\n",
            "[alias]\npaths = \"run -p ttf-parser\"\n",
            "[env]\npaths = \"../ttf-parser\"\n",
            "paths = []\n",
            "paths = [\"../winit\"]\n",
        ] {
            assert!(!d.with(OURS, text), "{text}");
        }
        // What cargo doesn't read: a folder beside the workspace, a build's
        // output, a hidden folder.
        assert!(!d.with(
            "home/work/other/.cargo/config.toml",
            "paths = [\"../ttf-parser\"]"
        ));
        d.package("home/work/winit/target/package/x", "ttf-parser");
        d.package("home/work/winit/.git/x", "ttf-parser");
        assert!(!d.with(OURS, "paths = [\"../winit\"]\n"));
        // The old name of the file wins over the new one.
        d.put("home/work/game/.cargo/config", "");
        assert!(!d.with(OURS, "paths = [\"../ttf-parser\"]\n"));
    }

    #[test]
    fn an_included_file_counts() {
        let d = Disk::new();
        // Its paths start beside the folder it is in.
        let local = "home/work/game/.cargo/local.toml";
        d.put(local, "include = \"more.toml\"\n");
        let more = "home/work/game/.cargo/more.toml";
        d.put(more, "include = [\"local.toml\"]\npaths = [\"../winit\"]\n");
        for include in [
            "include = [\"local.toml\"]\n",
            "include = [{ path = \"local.toml\", optional = true }]\n",
        ] {
            assert!(!d.with(OURS, include), "a circle ends: {include}");
            d.put(more, "paths = [\"../ttf-parser\"]\n");
            assert!(d.with(OURS, include), "{include}");
            d.put(more, "include = [\"local.toml\"]\npaths = [\"../winit\"]\n");
        }
        // One that isn't there, as `optional` allows.
        assert!(!d.with(OURS, "include = [\"gone.toml\"]\n"));
    }

    #[test]
    fn what_cannot_be_read_may_replace_one() {
        let d = Disk::new();
        assert!(d.with(OURS, "paths = [\"../ttf-par"));
        assert!(d.with(OURS, "paths = [\"../gone\"]\n"));
        d.put("home/work/winit/part/Cargo.toml", "[package\n");
        assert!(d.with(OURS, "paths = [\"../winit\"]\n"));
    }
}
