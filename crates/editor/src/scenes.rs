//! Which scenes a project has and which one the editor opens: the rules
//! behind File › Open Scene, File › Save As and a project's first open.
//!
//! Scenes are `scenes/**/*.scene.ron` under the project root (the working
//! directory). Paths are relative to it and carry no `./` prefix, so they
//! compare equal to the file watcher's.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The scene the engine's own checkout opens with.
pub const ENGINE_DEFAULT: &str = "scenes/showcase.scene.ron";
/// Where a project keeps the scene it had open last (a build-tree file:
/// never committed, gone with `target/`).
const LAST_SCENE: &str = "target/editor/last-scene.txt";
const SUFFIX: &str = ".scene.ron";

/// Every scene under `root/scenes`, subfolders included, sorted; relative
/// to `root`.
pub fn list(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let (path, rel) = (e.path(), rel.join(&name));
            if path.is_dir() {
                // Deep enough for any project; a symlink loop stops here.
                if depth < 8 {
                    walk(&path, &rel, out, depth + 1);
                }
            } else if name.to_string_lossy().ends_with(SUFFIX) {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join("scenes"), Path::new("scenes"), &mut out, 0);
    out.sort();
    out
}

/// `path` as the editor keeps scene paths: relative to `root` when it is
/// inside it, without `.` components (`./scenes/a.scene.ron` and an
/// absolute path to the same file both become `scenes/a.scene.ron`).
pub fn normalize(root: &Path, path: &Path) -> PathBuf {
    let clean = |p: &Path| -> PathBuf {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        out.push("..");
                    }
                }
                c => out.push(c),
            }
        }
        out
    };
    let path = clean(path);
    if path.is_relative() {
        return path;
    }
    let root = if root.as_os_str().is_empty() {
        std::env::current_dir().ok()
    } else {
        std::path::absolute(root).ok()
    };
    root.and_then(|r| path.strip_prefix(clean(&r)).ok().map(Path::to_path_buf))
        .unwrap_or(path)
}

/// The scene's name as menus and tabs show it: the file name without
/// `.scene.ron`.
pub fn stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.strip_suffix(SUFFIX).unwrap_or(&name).to_string()
}

/// `scenes/<name>.scene.ron`.
pub fn path_for(name: &str) -> PathBuf {
    PathBuf::from(format!("scenes/{name}{SUFFIX}"))
}

/// Remember `scene` as the one this project had open (best effort).
pub fn remember(root: &Path, scene: &Path) {
    // Only a person's session is remembered: a scripted run or a test
    // leaves no trace in the project for the next start to follow.
    if !interactive() {
        return;
    }
    write_last(root, scene);
}

fn write_last(root: &Path, scene: &Path) {
    let file = root.join(LAST_SCENE);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, scene.to_string_lossy().as_bytes());
}

fn remembered(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(LAST_SCENE)).ok()?;
    let path = PathBuf::from(text.trim());
    (!text.trim().is_empty() && root.join(&path).is_file()).then_some(path)
}

/// Whether a person started this editor (no `TRINO_EDITOR_*` hook): only
/// then does a project reopen the scene it had open last. A run an agent
/// or a test scripts always opens the same scene, whatever was clicked in
/// an earlier session.
static INTERACTIVE: AtomicBool = AtomicBool::new(false);

/// `main` says how the editor was started (see [`first`]).
pub fn set_interactive(on: bool) {
    INTERACTIVE.store(on, Ordering::Relaxed);
}

pub fn interactive() -> bool {
    INTERACTIVE.load(Ordering::Relaxed)
}

/// The scene a project opens with: the `hook` (`TRINO_EDITOR_SCENE`) when
/// set; else, when `last` (an interactive start), the one it had open
/// last; else the engine's showcase where it exists, else the project's
/// first scene, else a new `scenes/main.scene.ron` (not written until the
/// first save).
pub fn first(root: &Path, hook: Option<&str>, last: bool) -> PathBuf {
    if let Some(h) = hook.filter(|h| !h.is_empty()) {
        return normalize(root, Path::new(h));
    }
    if let Some(last) = remembered(root).filter(|_| last) {
        return last;
    }
    if root.join(ENGINE_DEFAULT).is_file() {
        return PathBuf::from(ENGINE_DEFAULT);
    }
    list(root)
        .into_iter()
        .next()
        .unwrap_or_else(|| path_for("main"))
}

/// The scenes whose path contains every word of `filter` (case ignored),
/// in `scenes`' order: what the Open Scene dialog lists.
pub fn filter<'a>(scenes: &'a [PathBuf], filter: &str) -> Vec<&'a PathBuf> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    scenes
        .iter()
        .filter(|p| {
            let text = p.to_string_lossy().to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects");
        std::fs::create_dir_all(&base).unwrap();
        tempfile::tempdir_in(base).unwrap()
    }

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    #[test]
    fn scenes_are_listed_through_subfolders_in_order() {
        let tmp = project();
        for f in [
            "scenes/b.scene.ron",
            "scenes/a.scene.ron",
            "scenes/levels/world-1/c.scene.ron",
            "scenes/notes.txt",
            "scenes/levels/old.scene.ron.bak",
            "prefabs/tree.prefab.ron",
        ] {
            touch(tmp.path(), f);
        }
        let names: Vec<String> = list(tmp.path())
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            names,
            [
                "scenes/a.scene.ron",
                "scenes/b.scene.ron",
                "scenes/levels/world-1/c.scene.ron"
            ]
        );
        assert!(list(&tmp.path().join("nowhere")).is_empty());
        assert_eq!(stem(Path::new("scenes/levels/world-1/c.scene.ron")), "c");
        assert_eq!(path_for("level-2"), Path::new("scenes/level-2.scene.ron"));
    }

    #[test]
    fn a_project_opens_its_own_scene_not_the_engines() {
        let tmp = project();
        let root = tmp.path();
        // Nothing yet: a new main scene, named after its file.
        assert_eq!(first(root, None, true), Path::new("scenes/main.scene.ron"));
        // Its only scene, whatever it is called.
        touch(root, "scenes/level1.scene.ron");
        touch(root, "scenes/zone/level2.scene.ron");
        assert_eq!(
            first(root, None, true),
            Path::new("scenes/level1.scene.ron")
        );
        // The engine's checkout keeps opening the showcase.
        touch(root, ENGINE_DEFAULT);
        assert_eq!(first(root, None, true), Path::new(ENGINE_DEFAULT));
        // The scene open last wins over both, while it exists...
        // (A scripted run, as this test is, remembers nothing.)
        remember(root, Path::new("scenes/b.scene.ron"));
        assert!(!root.join(LAST_SCENE).exists());
        write_last(root, Path::new("scenes/zone/level2.scene.ron"));
        assert_eq!(
            first(root, None, true),
            Path::new("scenes/zone/level2.scene.ron")
        );
        // ...but only for a person: a scripted run opens the same scene
        // whatever an earlier session clicked.
        assert_eq!(first(root, None, false), Path::new(ENGINE_DEFAULT));
        std::fs::remove_file(root.join("scenes/zone/level2.scene.ron")).unwrap();
        assert_eq!(first(root, None, true), Path::new(ENGINE_DEFAULT));
        // The hook wins over everything, and an empty one is no hook.
        assert_eq!(
            first(root, Some("./scenes/level1.scene.ron"), true),
            Path::new("scenes/level1.scene.ron")
        );
        assert_eq!(first(root, Some(""), false), Path::new(ENGINE_DEFAULT));
    }

    #[test]
    fn paths_normalize_to_what_the_watcher_reports() {
        let tmp = project();
        // (The test folder's own path has `..` in it.)
        let root = &tmp.path().canonicalize().unwrap();
        assert_eq!(
            normalize(root, Path::new("./scenes/./a.scene.ron")),
            Path::new("scenes/a.scene.ron")
        );
        assert_eq!(
            normalize(root, &root.join("scenes/a.scene.ron")),
            Path::new("scenes/a.scene.ron")
        );
        assert_eq!(
            normalize(root, Path::new("scenes/x/../a.scene.ron")),
            Path::new("scenes/a.scene.ron")
        );
        // A file outside the project keeps its absolute path.
        let outside = root.parent().unwrap().join("elsewhere.scene.ron");
        assert_eq!(normalize(root, &outside), outside);
    }

    #[test]
    fn the_open_dialog_filters_by_every_word() {
        let scenes: Vec<PathBuf> = ["scenes/hub.scene.ron", "scenes/levels/Lava-Land.scene.ron"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(filter(&scenes, "").len(), 2);
        assert_eq!(filter(&scenes, "lava").len(), 1);
        assert_eq!(filter(&scenes, "LEVELS land"), vec![&scenes[1]]);
        assert!(filter(&scenes, "lava hub").is_empty());
    }
}
