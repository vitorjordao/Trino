//! Whether the lock file `build.rs` read is the running program's.
//!
//! `build.rs` takes the `Cargo.lock` beside the target folder it writes
//! into, and looks for a cargo configuration above it that moves target
//! folders. It can't see one that lies elsewhere: a project that builds into
//! the target folder of the project next to it (`target-dir` in its own
//! `.cargo/config.toml`, or `--target-dir`) would go by that one's lock
//! file. Cargo doesn't tell a build script which workspace it is building,
//! but it writes, beside every program, the files the program was built
//! from (`<program>.d`), and those tell. They are the files of the packages
//! in folders that it reaches through other packages in folders: the lock
//! file must name each of these packages, as one in a folder. A library of
//! the bake that the lock file says is a published one was replaced by a
//! folder behind its back (`paths` in a cargo configuration, wherever that
//! lies). One replaced below a published library, or below an engine that
//! is a git dependency, is not in the list: the configuration tells
//! ([`super::config`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::config;
use super::lock::in_folders;

/// Whether `lock` is the lock file of the running program's workspace, and
/// tells what the bake's `libraries` (their names, a space between two) are.
pub fn goes_by(lock: &str, libraries: &str) -> bool {
    // Shipped packages never bake from the build machine's workspace and must
    // not carry the build machine's `CARGO_MANIFEST_DIR` in the binary.
    if option_env!("TRINO_PACKAGED").is_some() || lock.is_empty() {
        return false;
    }
    let told = || {
        let exe = std::env::current_exe().ok()?;
        let list = std::fs::read_to_string(exe.with_extension("d")).ok()?;
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if !built_from(&list, Path::new(lock), &engine, libraries)? {
            return Some(false);
        }
        // Where this was started: a program that changed its folder since
        // (the editor opening a project) still has the shell's.
        let mut started: Vec<PathBuf> = std::env::current_dir().into_iter().collect();
        started.extend(std::env::var_os("PWD").map(PathBuf::from));
        let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
        let home = home.or_else(|| Some(std::env::home_dir()?.join(".cargo")));
        let libraries = libraries.split(' ').collect();
        let root = Path::new(lock).parent()?;
        Some(!config::replaces(
            root,
            &started,
            home.as_deref(),
            &libraries,
        ))
    };
    told().unwrap_or(false)
}

/// Where a file lies: the folder of the nearest lock file above it, and the
/// name of the package it is in.
struct Place {
    dir: PathBuf,
    owner: Option<PathBuf>,
    package: Option<String>,
}

impl Place {
    /// `None` for a folder that is gone.
    fn of(dir: &Path) -> Option<Place> {
        let dir = dir.canonicalize().ok()?;
        let with = |name: &str| dir.ancestors().find(|d| d.join(name).is_file());
        let package = with("Cargo.toml").and_then(|d| {
            let text = std::fs::read_to_string(d.join("Cargo.toml")).ok()?;
            let manifest: toml::Table = text.parse().ok()?;
            let name = manifest.get("package")?.get("name")?.as_str()?;
            Some(name.to_string())
        });
        let owner = with("Cargo.lock").map(Path::to_path_buf);
        Some(Place {
            dir,
            owner,
            package,
        })
    }
}

/// Whether the program with this dependency list was built in the workspace
/// of `lock`, with the bake's `libraries` the lock's own:
/// - a file of it has that lock file as the nearest one above it;
/// - every other one is the `engine`'s, or of a package the lock file names
///   as one in a folder (a path dependency, in a repository with its own
///   lock file or with none), or of no package (a file it includes);
/// - no other lock file above one of them names all these packages too.
///
/// `None`, or false, when that is not so or the list can't tell.
fn built_from(list: &str, lock: &Path, engine: &Path, libraries: &str) -> Option<bool> {
    let root = lock.parent()?.canonicalize().ok()?;
    let engine = engine.canonicalize().ok()?;
    let named = in_folders(&std::fs::read_to_string(lock).ok()?);
    let libraries: HashSet<&str> = libraries.split(' ').collect();
    let mut near: HashMap<PathBuf, Option<Place>> = HashMap::new();
    let mut found = false;
    let mut packages = BTreeSet::new();
    let mut owners = BTreeSet::new();
    for file in files(list) {
        // Every program with this crate lists the lock file itself.
        if file.file_name().is_some_and(|n| n == "Cargo.lock") {
            continue;
        }
        if !file.is_absolute() {
            return None;
        }
        let dir = file.parent()?.to_path_buf();
        let place = near.entry(dir).or_insert_with_key(|dir| Place::of(dir));
        let Some(place) = place else {
            return Some(false);
        };
        let package = place.package.as_deref();
        let in_folder = package.and_then(|p| named.get(p)).copied();
        if in_folder == Some(false) && package.is_some_and(|p| libraries.contains(p)) {
            return Some(false);
        }
        if place.owner.as_ref() == Some(&root) {
            // What a build script wrote into the target folder is no sign:
            // that may be another project's build.
            if place.dir.starts_with(root.join("target")) {
                continue;
            }
            found = true;
        } else if place.owner.as_ref() == Some(&engine) {
            continue;
        } else if package.is_some() {
            if in_folder.is_none() {
                return Some(false);
            }
            owners.extend(place.owner.clone());
        }
        if in_folder == Some(true) {
            packages.extend(package.map(String::from));
        }
    }
    // Two workspaces with the same packages (a dependency's own program that
    // uses a crate of this one, two copies of a project).
    for owner in owners {
        let theirs = in_folders(&std::fs::read_to_string(owner.join("Cargo.lock")).ok()?);
        if packages.iter().all(|p| theirs.get(p) == Some(&true)) {
            return None;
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

    /// Projects side by side, one with the engine inside, and packages
    /// that a game names by their folders.
    struct Disk(tempfile::TempDir);

    impl Disk {
        fn new() -> Disk {
            let disk = Disk(tempfile::tempdir().unwrap());
            for (folder, package) in [
                ("my game", "my-game"),
                ("my game/parts/hud", "hud"),
                ("my game/hound", "hound"),
                ("copy", "my-game"),
                ("copy/parts/hud", "hud"),
                ("other", "other"),
                ("other/engine/crates/core", "trino-core"),
                ("other/engine/crates/editor", "trino-editor"),
                ("other/engine/target/projects/new", "new"),
                ("sib", "sib"),
                ("loose", "loose"),
                ("stranger", "stranger"),
            ] {
                let manifest = format!("[package]\nname = \"{package}\"\n");
                disk.put(&format!("{folder}/Cargo.toml"), &manifest);
                disk.put(&format!("{folder}/src/lib.rs"), "");
                disk.put(&format!("{folder}/src/main.rs"), "");
            }
            disk.put("fonts/a.ttf", "");
            let game = ["my-game", "hud", "sib", "loose", "trino-core"];
            disk.lock("my game", &game);
            disk.lock("copy", &game);
            disk.lock("other", &["other", "trino-core"]);
            disk.lock("other/engine", &["trino-core", "trino-editor"]);
            disk.lock("other/engine/target/projects/new", &["new", "trino-core"]);
            disk.lock("sib", &["sib"]);
            disk
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        fn put(&self, name: &str, text: &str) {
            let path = self.path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// A lock file with these packages in folders, and two published.
        fn lock(&self, root: &str, folders: &[&str]) {
            let mut text = String::from("version = 4\n");
            for name in folders {
                text += &format!("\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n");
            }
            for name in ["hound", "winit"] {
                text += &format!(
                    "\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                     source = \"registry+x\"\nchecksum = \"aa\"\n"
                );
            }
            self.put(&format!("{root}/Cargo.lock"), &text);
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
            built_from(&list, &lock, &self.path("other/engine"), "gltf hound")
        }
    }

    const CORE: &str = "other/engine/crates/core/src/lib.rs";
    const MAIN: &str = "my game/src/main.rs";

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

    /// A path dependency in another repository, with its own lock file or
    /// with none, is this project's.
    #[test]
    fn a_dependency_in_another_repository_is_the_projects() {
        let d = Disk::new();
        assert_eq!(d.told("my game", &[MAIN, "sib/src/lib.rs"]), Some(true));
        assert_eq!(d.told("my game", &[MAIN, "loose/src/lib.rs"]), Some(true));
        // One this lock file doesn't name.
        let stranger = [MAIN, "stranger/src/lib.rs"];
        assert_eq!(d.told("my game", &stranger), Some(false));
        // A file it includes, of no package.
        assert_eq!(d.told("my game", &[MAIN, "fonts/a.ttf"]), Some(true));
    }

    /// Everything the program is made of may be named by two lock files.
    #[test]
    fn a_program_two_workspaces_could_have_built_is_not_known() {
        let d = Disk::new();
        // A copy of the game that builds into the game's target folder,
        // where its build scripts wrote a file too.
        let copy = ["copy/src/main.rs", "copy/parts/hud/src/lib.rs", CORE];
        assert_eq!(d.told("my game", &copy), None);
        d.put("my game/target/debug/build/x/out/made.rs", "");
        let made = [&copy[..], &["my game/target/debug/build/x/out/made.rs"]].concat();
        assert_eq!(d.told("my game", &made), None);
        // The dependency's own program, with a crate of the game.
        d.lock("sib", &["sib", "hud", "trino-core"]);
        let tool = ["sib/src/main.rs", "my game/parts/hud/src/lib.rs", CORE];
        assert_eq!(d.told("my game", &tool), None);
        // The game itself: the dependency's lock file has no game.
        let game = [&tool[..], &[MAIN]].concat();
        assert_eq!(d.told("my game", &game), Some(true));
    }

    /// `paths` in a cargo configuration: the lock file still names the
    /// published library.
    #[test]
    fn a_library_replaced_by_a_folder_is_not_the_locks() {
        let d = Disk::new();
        let replaced = [MAIN, "my game/hound/src/lib.rs"];
        assert_eq!(d.told("my game", &replaced), Some(false));
        for folder in ["sib/hound", "other/engine/hound", "hound"] {
            d.put(
                &format!("{folder}/Cargo.toml"),
                "[package]\nname = \"hound\"\n",
            );
            let file = format!("{folder}/src/lib.rs");
            d.put(&file, "");
            assert_eq!(d.told("my game", &[MAIN, &file]), Some(false), "{folder}");
        }
        // One the bake doesn't use changes nothing.
        d.put("winit/Cargo.toml", "[package]\nname = \"winit\"\n");
        d.put("winit/src/lib.rs", "");
        assert_eq!(d.told("my game", &[MAIN, "winit/src/lib.rs"]), Some(true));
    }

    #[test]
    fn a_list_that_cannot_tell_says_so() {
        let d = Disk::new();
        assert_eq!(d.told("other", &[]), None);
        assert_eq!(d.told("other", &[CORE, "other/Cargo.lock"]), None);
        let gone = ["my game/src/main.rs", "gone/src/lib.rs"];
        assert_eq!(d.told("my game", &gone), Some(false));
        let lock = d.path("my game/Cargo.lock");
        let relative = "program: src/main.rs\n";
        assert_eq!(
            built_from(relative, &lock, &d.path("other/engine"), ""),
            None
        );
        assert_eq!(built_from("", &lock, &d.path("other/engine"), ""), None);
    }
}
