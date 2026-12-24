//! Whether the lock file `build.rs` read is the running program's.
//!
//! `build.rs` takes the `Cargo.lock` beside the target folder it writes
//! into, and looks for a cargo configuration above it that moves target
//! folders. It can't see one that lies elsewhere: a project that builds into
//! the target folder of the project next to it (`target-dir` in its own
//! `.cargo/config.toml`, or `--target-dir`) would go by that one's lock
//! file. Cargo doesn't tell a build script which workspace it is building,
//! but it writes, beside every program, the files the program was built
//! from (`<program>.d`), and those tell.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Whether `lock` is the lock file of the running program's workspace.
pub fn goes_by(lock: &str) -> bool {
    let told = || {
        let exe = std::env::current_exe().ok()?;
        let list = std::fs::read_to_string(exe.with_extension("d")).ok()?;
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        built_from(&list, Path::new(lock), &engine)
    };
    told().unwrap_or(false)
}

/// Whether the program with this dependency list was built in the workspace
/// of `lock`: every file it was built from has that lock file as the nearest
/// one above it, except the `engine`'s, which has its own. `None`,
/// or false, when the list can't tell (no file of the workspace in it, a
/// relative path).
fn built_from(list: &str, lock: &Path, engine: &Path) -> Option<bool> {
    let root = lock.parent()?.canonicalize().ok()?;
    let engine = engine.canonicalize().ok()?;
    let mut near: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    let mut found = false;
    for file in files(list) {
        // Every program with this crate lists the lock file itself.
        if file.file_name().is_some_and(|n| n == "Cargo.lock") {
            continue;
        }
        if !file.is_absolute() {
            return None;
        }
        let dir = file.parent()?.to_path_buf();
        let owner = near.entry(dir).or_insert_with_key(|dir| {
            let dir = dir.canonicalize().ok()?;
            let owner = dir.ancestors().find(|d| d.join("Cargo.lock").is_file());
            owner.map(Path::to_path_buf)
        });
        match owner {
            Some(o) if *o == root => found = true,
            Some(o) if *o == engine => {}
            _ => return Some(false),
        }
    }
    found.then_some(true)
}

/// The files of a dependency list: `program: file file ..`, a space in a
/// name written `\ `.
fn files(list: &str) -> Vec<PathBuf> {
    let line = list.lines().next().unwrap_or_default();
    let Some((_, line)) = line.split_once(": ") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut name = String::new();
    for word in line.split(' ') {
        match word.strip_suffix('\\') {
            Some(part) => {
                name.push_str(part);
                name.push(' ');
            }
            None => {
                name.push_str(word);
                if !name.is_empty() {
                    out.push(PathBuf::from(std::mem::take(&mut name)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two projects side by side, the second with the engine inside.
    struct Disk(tempfile::TempDir);

    impl Disk {
        fn new() -> Disk {
            let disk = Disk(tempfile::tempdir().unwrap());
            for file in [
                "my game/Cargo.lock",
                "my game/src/main.rs",
                "my game/parts/hud/src/lib.rs",
                "other/Cargo.lock",
                "other/src/main.rs",
                "other/engine/Cargo.lock",
                "other/engine/crates/core/src/lib.rs",
                "other/engine/crates/editor/src/main.rs",
                "other/engine/target/projects/new/Cargo.lock",
                "other/engine/target/projects/new/src/main.rs",
                "loose/src/lib.rs",
            ] {
                let path = disk.path(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            disk
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        /// A program of these files; does it go by `root`'s lock file?
        fn told(&self, root: &str, built_from_: &[&str]) -> Option<bool> {
            let mut list = String::from("/x/target/debug/program:");
            for name in built_from_ {
                let path = self.path(name).display().to_string();
                list += &format!(" {}", path.replace(' ', "\\ "));
            }
            list.push('\n');
            let lock = self.path(root).join("Cargo.lock");
            built_from(&list, &lock, &self.path("other/engine"))
        }
    }

    const CORE: &str = "other/engine/crates/core/src/lib.rs";

    #[test]
    fn a_program_goes_by_its_own_workspaces_lock() {
        let d = Disk::new();
        // A game, with the engine beside it or inside it.
        let game = ["my game/src/main.rs", "my game/parts/hud/src/lib.rs", CORE];
        assert_eq!(d.told("my game", &game), Some(true));
        assert_eq!(d.told("other", &["other/src/main.rs", CORE]), Some(true));
        // A project inside the engine's folder.
        let new = ["other/engine/target/projects/new/src/main.rs", CORE];
        assert_eq!(d.told("other/engine/target/projects/new", &new), Some(true));
        assert_eq!(d.told("other/engine", &new), Some(false));
        // The engine's own programs.
        let editor = ["other/engine/crates/editor/src/main.rs", CORE];
        assert_eq!(d.told("other/engine", &editor), Some(true));
    }

    #[test]
    fn a_program_built_into_another_projects_target_does_not() {
        let d = Disk::new();
        // The game's configuration names the other project's target folder,
        // so the lock file beside that folder is the other's.
        let game = ["my game/src/main.rs", CORE, "other/Cargo.lock"];
        assert_eq!(d.told("other", &game), Some(false));
        assert_eq!(d.told("other/engine", &game), Some(false));
        // Even with a crate of the other project in it.
        let both = ["other/src/main.rs", CORE, "my game/src/main.rs"];
        assert_eq!(d.told("other", &both), Some(false));
    }

    #[test]
    fn a_list_that_cannot_tell_says_so() {
        let d = Disk::new();
        assert_eq!(d.told("other", &[]), None);
        assert_eq!(d.told("other", &[CORE, "other/Cargo.lock"]), None);
        let loose = ["my game/src/main.rs", "loose/src/lib.rs"];
        assert_eq!(d.told("my game", &loose), Some(false));
        let gone = ["my game/src/main.rs", "gone/src/lib.rs"];
        assert_eq!(d.told("my game", &gone), Some(false));
        let lock = d.path("my game/Cargo.lock");
        let relative = "program: src/main.rs\n";
        assert_eq!(built_from(relative, &lock, &d.path("other/engine")), None);
        assert_eq!(built_from("", &lock, &d.path("other/engine")), None);
    }
}
