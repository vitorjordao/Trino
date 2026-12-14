//! Which scenes a project has and which one the editor opens: the rules
//! behind File › Open Scene, File › Save As and a project's first open.
//!
//! Scenes are the `*.scene.ron` files of the project (the working
//! directory): `scenes/` is where new ones go and what is listed first,
//! and a scene kept anywhere else (a game's `docs/`, a tool's fixtures) is
//! found too. Paths are relative to the root and carry no `./` prefix, so
//! they compare equal to the file watcher's.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The scene the engine's own checkout opens with.
pub const ENGINE_DEFAULT: &str = "scenes/showcase.scene.ron";
/// Where a project keeps the scene it had open last (a build-tree file:
/// never committed, gone with `target/`).
const LAST_SCENE: &str = "target/editor/last-scene.txt";
const SUFFIX: &str = ".scene.ron";

/// Folders that hold no scene of the project's: build trees, hidden
/// folders (`.git`), dependencies.
fn skipped(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "dist")
}

/// Every scene of the project at `root`, relative to it: the ones under
/// `scenes/` first (subfolders included, sorted), then the ones kept
/// anywhere else (sorted). Build trees, hidden folders and an engine
/// checked out inside the project (`engine/`, its own demo scenes) are
/// left out.
pub fn list(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let text = name.to_string_lossy();
            let (path, rel) = (e.path(), rel.join(&name));
            let Ok(kind) = e.file_type() else { continue };
            // A link to a folder is someone else's tree (an art library, a
            // shared checkout): not walked, but for a linked `scenes/`.
            let folder = kind.is_dir()
                || (kind.is_symlink() && depth == 0 && text == "scenes" && path.is_dir());
            if folder {
                let engine = depth == 0 && text == "engine" && path.join("crates/core").is_dir();
                // Deep enough for any project.
                if depth < 8 && !skipped(&text) && !engine {
                    walk(&path, &rel, out, depth + 1);
                }
            } else if text.ends_with(SUFFIX) && (kind.is_file() || path.is_file()) {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    // (The editor's root is the working directory, spelled as an empty
    // path: nothing to open by that name.)
    let start = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    walk(start, Path::new(""), &mut out, 0);
    // `scenes/` first: where a project's own scenes live.
    out.sort_by_key(|p| (!p.starts_with("scenes"), p.clone()));
    out
}

/// What [`list_cached`] keeps: a project's scenes as last walked.
struct Listed {
    /// The project's folder, absolute (the editor's root is the working
    /// directory, and the next project's is another).
    root: PathBuf,
    at: Instant,
    scenes: Vec<PathBuf>,
    /// A thread is walking the project again.
    refreshing: bool,
}

static LISTED: Mutex<Option<Listed>> = Mutex::new(None);

/// [`list`] for what asks every frame (a menu, the Hierarchy's hint): the
/// list as last walked. The first ask for a project walks it; after that
/// a thread walks it again, a second after the last time, so a frame
/// never waits on the disk.
pub fn list_cached(root: &Path) -> Vec<PathBuf> {
    let absolute = if root.as_os_str().is_empty() {
        std::env::current_dir()
    } else {
        std::path::absolute(root)
    }
    .unwrap_or_else(|_| root.to_path_buf());
    let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = listed.as_mut().filter(|l| l.root == absolute) {
        if l.at.elapsed() >= Duration::from_secs(1) && !l.refreshing {
            l.refreshing = true;
            std::thread::spawn(move || {
                let scenes = list(&absolute);
                let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(l) = listed.as_mut().filter(|l| l.root == absolute) {
                    (l.scenes, l.at, l.refreshing) = (scenes, Instant::now(), false);
                }
            });
        }
        return l.scenes.clone();
    }
    let scenes = list(&absolute);
    *listed = Some(Listed {
        root: absolute,
        at: Instant::now(),
        scenes: scenes.clone(),
        refreshing: false,
    });
    scenes
}

/// What the editor's file watcher follows ([`folder_to_watch`]).
#[derive(Debug, Default)]
pub struct Watched {
    /// Whole trees (`scenes/`, `prefabs/`, ...).
    pub trees: Vec<PathBuf>,
    /// Single folders, their subfolders left out (`assets/`, and what
    /// scenes opened from elsewhere added).
    pub folders: Vec<PathBuf>,
}

/// The folder of a scene opened from outside what the file watcher
/// follows, for the watcher to follow it too (the project's root is the
/// empty path). `None` where it is watched already: asking again for a
/// folder inside a watched tree would turn that tree's watch into a single
/// folder's.
pub fn folder_to_watch(scene: &Path, watched: &Watched) -> Option<PathBuf> {
    let folder = scene.parent().unwrap_or(Path::new(""));
    let known = watched.trees.iter().any(|t| folder.starts_with(t))
        || watched.folders.iter().any(|f| folder == f);
    (!known).then(|| folder.to_path_buf())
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
/// last; else the engine's showcase where it exists, else the first scene
/// under the project's `scenes/`, else a new `scenes/main.scene.ron` (not
/// written until the first save). A scene kept elsewhere is never opened
/// unasked: Open Scene lists it.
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
        .find(|p| p.starts_with("scenes"))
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
        // Scenes kept elsewhere are found, after the ones in `scenes/`;
        // build trees, hidden folders and an engine checkout are not walked.
        let root = tmp.path();
        for rel in [
            "docs/evidence/kart.scene.ron",
            "assets/arena.scene.ron",
            "target/test-projects/x/scenes/t.scene.ron",
            ".git/s.scene.ron",
            "node_modules/pkg/n.scene.ron",
            "engine/scenes/showcase.scene.ron",
        ] {
            touch(root, rel);
        }
        std::fs::create_dir_all(root.join("engine/crates/core")).unwrap();
        let all: Vec<String> = list(root)
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            all,
            [
                "scenes/a.scene.ron",
                "scenes/b.scene.ron",
                "scenes/levels/world-1/c.scene.ron",
                "assets/arena.scene.ron",
                "docs/evidence/kart.scene.ron"
            ]
        );
        assert_eq!(list_cached(root), list(root));
        // The cached list follows the disk without a frame walking it: a
        // thread does, a second after the last walk.
        touch(root, "scenes/later.scene.ron");
        assert_eq!(list_cached(root).len(), 5, "as last walked");
        std::thread::sleep(Duration::from_millis(1100));
        let asked = Instant::now();
        while list_cached(root).len() != 6 {
            assert!(asked.elapsed() < Duration::from_secs(10), "never refreshed");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(root.join("scenes/later.scene.ron")).unwrap();
        // A linked folder is someone else's tree (and may loop): only a
        // linked `scenes/` is the project's own.
        #[cfg(unix)]
        {
            let elsewhere = project();
            touch(elsewhere.path(), "library/far.scene.ron");
            touch(elsewhere.path(), "own/linked.scene.ron");
            use std::os::unix::fs::symlink;
            symlink(
                elsewhere.path().join("library"),
                root.join("assets/library"),
            )
            .unwrap();
            symlink(root, root.join("docs/loop")).unwrap();
            assert_eq!(list(root).len(), 5, "links are not walked");
            let other = project();
            symlink(elsewhere.path().join("own"), other.path().join("scenes")).unwrap();
            assert_eq!(list(other.path()), [Path::new("scenes/linked.scene.ron")]);
            std::fs::remove_file(root.join("assets/library")).unwrap();
            std::fs::remove_file(root.join("docs/loop")).unwrap();
        }
        // What the watcher follows from the editor's start.
        let mut watched = Watched {
            trees: ["scenes", "prefabs", "assets/materials"]
                .map(PathBuf::from)
                .to_vec(),
            folders: vec![PathBuf::from("assets")],
        };
        let ask = |scene: &str, watched: &Watched| folder_to_watch(Path::new(scene), watched);
        assert_eq!(
            ask("docs/evidence/kart.scene.ron", &watched),
            Some(PathBuf::from("docs/evidence"))
        );
        // Watched already: the content trees, `assets/` itself.
        for known in [
            "scenes/levels/c.scene.ron",
            "prefabs/parts/p.prefab.ron",
            "assets/arena.scene.ron",
            "assets/materials/m.scene.ron",
        ] {
            assert_eq!(ask(known, &watched), None, "{known}");
        }
        // A subfolder of a single folder is not: `assets/` is watched
        // without its subfolders.
        assert_eq!(
            ask("assets/levels/l.scene.ron", &watched),
            Some(PathBuf::from("assets/levels"))
        );
        // A scene in the project's root: the root itself, once.
        assert_eq!(ask("loose.scene.ron", &watched), Some(PathBuf::new()));
        watched.folders.push(PathBuf::new());
        assert_eq!(ask("loose.scene.ron", &watched), None);
        // (A tree the engine's checkout has and a game project does not is
        // not in the list there: its folder is asked for.)
        assert_eq!(
            ask("examples/platformer/src/x.scene.ron", &watched),
            Some(PathBuf::from("examples/platformer/src"))
        );
        assert_eq!(stem(Path::new("scenes/levels/world-1/c.scene.ron")), "c");
        assert_eq!(path_for("level-2"), Path::new("scenes/level-2.scene.ron"));
    }

    #[test]
    fn a_project_opens_its_own_scene_not_the_engines() {
        let tmp = project();
        let root = tmp.path();
        // Nothing yet: a new main scene, named after its file.
        assert_eq!(first(root, None, true), Path::new("scenes/main.scene.ron"));
        // A scene kept outside `scenes/` is listed, never opened unasked.
        touch(root, "docs/shots/evidence.scene.ron");
        assert_eq!(first(root, None, true), Path::new("scenes/main.scene.ron"));
        assert_eq!(list(root), [Path::new("docs/shots/evidence.scene.ron")]);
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
