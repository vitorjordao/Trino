//! Live-reload watching: masters change on disk → debounced rebake →
//! callback with the handles whose baked output actually changed.
//!
//! The debounce window absorbs the write+rename dance editors and Windows
//! do on save. Rebakes run on the watcher thread; callers receive changed
//! handle IDs and decide how to swap content in (the PC app re-uploads
//! textures/sounds under the same IDs).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use notify_debouncer_full::notify::{EventKind, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, new_debouncer};

use crate::bake::{BakeReport, BakedEntry};
use crate::manifest::Platform;
use crate::stamp::bake_changed_until;

/// Watch `assets_root`, rebaking into `out_dir` on change. Returns a guard —
/// dropping it stops watching, and a rebake under way ends after the assets
/// it is at ([`Watch`]). `on_change` runs on the watcher thread with
/// the IDs whose baked bytes changed (no-op rebakes are not reported).
pub fn watch(
    assets_root: PathBuf,
    platform: Platform,
    out_dir: PathBuf,
    on_change: impl Fn(Vec<u32>) + Send + 'static,
) -> Result<Watch, String> {
    watch_project(assets_root, platform, out_dir, &[], move |changed| {
        if !changed.ids.is_empty() {
            on_change(changed.ids);
        }
    })
}

/// A watch under way ([`watch`], [`watch_project`]). Dropping it stops the
/// watching and the rebake: a program that closes a project, or a test that
/// removes its folder, would otherwise leave a whole bake running behind it
/// (one that finds the baked files gone bakes every one of them again). It
/// does not wait: an asset being baked is finished and recorded, no other is
/// begun, and nothing more is reported.
pub struct Watch {
    stop: Arc<AtomicBool>,
    _events: Box<dyn std::any::Any + Send>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What changed on disk ([`watch_project`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// The handles whose baked bytes changed.
    pub ids: Vec<u32>,
    /// The files that did, from the project's folder with `/` between
    /// folders (`scenes/harbor.scene.ron`), each once, in the order they
    /// were touched; one that is gone too.
    pub files: Vec<String>,
}

/// The baked files as this watcher last saw them, by size and time (a bake
/// writes a file only when its bytes change). The report of a rebake says
/// what *that* bake wrote, and a game and the editor watch the same folder:
/// whoever bakes second writes nothing, and has to reload all the same.
struct Seen {
    out: PathBuf,
    files: HashMap<String, Option<(u64, SystemTime)>>,
}

impl Seen {
    fn new(out: &Path) -> Seen {
        let files = std::fs::read_dir(out)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .map(|name| (name.clone(), Self::stat(out, &name)))
            .collect();
        Seen {
            out: out.to_path_buf(),
            files,
        }
    }

    fn stat(out: &Path, name: &str) -> Option<(u64, SystemTime)> {
        let m = std::fs::metadata(out.join(name)).ok()?;
        Some((m.len(), m.modified().ok()?))
    }

    /// The handles whose files are not what they were at the last call.
    fn changed(&mut self, report: &BakeReport) -> Vec<u32> {
        let files = |e: &BakedEntry| {
            [
                Some(&e.file),
                e.preview_3ds.as_ref(),
                e.compressed.as_ref(),
                e.ktx2.as_ref(),
                e.graded.as_ref(),
                e.graded_3ds.as_ref(),
            ]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<String>>()
        };
        // (All read before any is replaced: two entries may share a file.)
        let mut now = HashMap::new();
        let mut ids = Vec::new();
        for e in &report.entries {
            let mut changed = e.changed;
            for f in files(e) {
                let stat = Self::stat(&self.out, &f);
                changed |= self.files.get(&f) != Some(&stat);
                now.insert(f, stat);
            }
            if changed {
                ids.push(e.id);
            }
        }
        self.files.extend(now);
        ids
    }
}

/// The name of a file no game reads: hidden, an editor's backup, the first
/// half of a write-and-rename.
fn passing(name: &str) -> bool {
    name.starts_with('.')
        || name.ends_with('~')
        || [".tmp", ".part", ".swp", ".bak"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// `path` by its words alone: `pc/../levels` is `levels`.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// [`watch`] that also says which files changed, whether or not the bake
/// reads them (ADR 0100): the assets, `scenes/`, `prefabs/`, `ui/`, and the
/// project's folders in `also` (`levels`, written by a bake of its own; one
/// that does not exist yet is left out). A file in one of these is named as
/// `also` names the folder, which may be a link to anywhere. A scene of the
/// manifest's in one of them is baked, as those of `scenes/` are, and so is a
/// level when one of its parts is saved there. `on_change` runs after the
/// rebake, and also when the bake failed or had nothing to do: a game that
/// reads the file itself wants to know all the same.
pub fn watch_project<F: Fn(Changed) + Send + 'static>(
    assets_root: PathBuf,
    platform: Platform,
    out_dir: PathBuf,
    also: &[PathBuf],
    on_change: F,
) -> Result<Watch, String> {
    // Rebakes run later on the watcher thread: resolve relative paths now,
    // or a rebake after the process changes directory (the editor's
    // launcher opening another project) bakes the wrong project.
    let assets_root = std::path::absolute(&assets_root).unwrap_or(assets_root);
    let out_dir = std::path::absolute(&out_dir).unwrap_or(out_dir);
    let watched_root = assets_root.clone();
    let abs_root = std::fs::canonicalize(&assets_root).unwrap_or_else(|_| assets_root.clone());
    let project = watched_root.parent().map(Path::to_path_buf);
    // The system names a file by the path its folder was watched with, or by
    // its real one: Windows and Linux do the first, macOS the second. The
    // folder as it was given comes first: a real one can be the beginning of
    // it (`game/pc/..`).
    let assets_name = PathBuf::from(assets_root.file_name().unwrap_or_default());
    let also: Vec<(PathBuf, PathBuf)> = also
        .iter()
        .filter_map(|d| {
            let real = project.as_ref()?.join(d).canonicalize().ok()?;
            real.is_dir().then(|| (real, plain(d)))
        })
        .collect();
    let mut roots = also.clone();
    if let Some(given) = &project {
        roots.push((given.clone(), PathBuf::new()));
        roots.extend(given.canonicalize().ok().map(|r| (r, PathBuf::new())));
    }
    roots.push((abs_root, assets_name.clone()));
    // A changed file's path from the project's folder.
    let from_project = move |p: &Path| -> Option<PathBuf> {
        let (rest, below) = roots
            .iter()
            .find_map(|(root, below)| Some((p.strip_prefix(root).ok()?, below)))?;
        Some(below.join(rest))
    };
    let also: Vec<PathBuf> = also.into_iter().map(|(real, _)| real).collect();
    // Baked scenes ([scenes.*]) also depend on scenes/ and prefabs/ (next
    // to assets/) and on materials.
    let scene_inputs = [
        assets_name.join("materials"),
        PathBuf::from("scenes"),
        PathBuf::from("prefabs"),
        PathBuf::from("paint"),
        PathBuf::from("kits"),
    ];
    let bakes = [
        assets_name,
        PathBuf::from("scenes"),
        PathBuf::from("prefabs"),
        PathBuf::from("paint"),
        PathBuf::from("kits"),
        PathBuf::from(crate::ui::UI_DIR),
        PathBuf::from(trino_scene::story::STORY_DIR),
    ];
    // The manifest's scenes, by file, and the parts of those that are levels.
    let scenes = {
        let root = assets_root.clone();
        let project = project.clone().unwrap_or_default();
        move || -> Vec<PathBuf> {
            let Ok(manifest) = crate::Manifest::load(&root.join("manifest.toml")) else {
                return Vec::new();
            };
            let scenes = manifest.scenes.values().map(|s| plain(s.file.as_ref()));
            let mut all: Vec<PathBuf> = scenes.collect();
            let files: Vec<PathBuf> = all.iter().map(|f| project.join(f)).collect();
            for (_, parts) in trino_scene::level::parts_of(&files) {
                let parts = parts.iter().filter_map(|p| p.strip_prefix(&project).ok());
                all.extend(parts.map(plain));
            }
            all
        }
    };

    // A model's relief edges bake from a material.
    let relieved = {
        let manifest = watched_root.join("manifest.toml");
        move || crate::Manifest::load(&manifest).is_ok_and(|m| m.has_relief_edges())
    };

    let also_watched = also.clone();
    let mut seen = Seen::new(&out_dir);
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let mut debouncer = new_debouncer(
        Duration::from_millis(150),
        None,
        move |result: DebounceEventResult| match result {
            Ok(events) => {
                // Only real changes count. Reading a master emits inotify
                // *access* events — reacting to those made every bake trigger
                // the next one (a full rebake every ~150 ms, forever, while
                // idle).
                let paths: Vec<&PathBuf> = events
                    .iter()
                    .filter(|e| !matches!(e.event.kind, EventKind::Access(_)))
                    .flat_map(|e| &e.event.paths)
                    .collect();
                let paths: Vec<(&PathBuf, Option<PathBuf>)> =
                    paths.into_iter().map(|p| (p, from_project(p))).collect();
                let mut ids = Vec::new();
                // Read once a batch: a project's own bake writes a thousand
                // files in one.
                let read = std::cell::OnceCell::new();
                let scenes = || read.get_or_init(&scenes);
                if paths.iter().any(|(p, rel)| {
                    let under = |dirs: &[PathBuf]| {
                        rel.as_ref()
                            .is_some_and(|r| dirs.iter().any(|d| r.starts_with(d)))
                    };
                    // `assets/materials/` holds scene-layer RON, not bake
                    // inputs, and a folder of the game's own is not the
                    // bake's to read, but for a scene the manifest has there.
                    if also.iter().any(|d| p.starts_with(d)) && !under(&bakes) {
                        return rel.as_ref().is_some_and(|r| scenes().contains(r));
                    }
                    !under(&scene_inputs) || !scenes().is_empty() || relieved()
                }) {
                    // The stamp follows every rebake, so the next start of a
                    // tool that asks (`bake_if_stale`) finds the baked folder
                    // current.
                    match bake_changed_until(&assets_root, platform, &out_dir, Some(&stopped)) {
                        _ if stopped.load(Ordering::Relaxed) => return,
                        Ok(report) => ids = seen.changed(&report),
                        // A half-saved file can fail a bake; report and keep
                        // watching — the next save usually fixes it.
                        Err(e) => eprintln!("trino-assets: rebake failed:\n{e}"),
                    }
                }
                let mut files: Vec<String> = Vec::new();
                for (p, rel) in paths {
                    let Some(rel) = rel else { continue };
                    let name = rel.file_name().unwrap_or_default().to_string_lossy();
                    if passing(&name) || p.is_dir() {
                        continue;
                    }
                    let rel: Vec<_> = rel.iter().map(|c| c.to_string_lossy()).collect();
                    let rel = rel.join("/");
                    if !files.contains(&rel) {
                        files.push(rel);
                    }
                }
                if !ids.is_empty() || !files.is_empty() {
                    on_change(Changed { ids, files });
                }
            }
            Err(errors) => {
                for e in errors {
                    eprintln!("trino-assets: watch error: {e}");
                }
            }
        },
    )
    .map_err(|e| format!("failed to start watcher: {e}"))?;

    debouncer
        .watch(&watched_root, RecursiveMode::Recursive)
        .map_err(|e| format!("failed to watch {}: {e}", watched_root.display()))?;
    if let Some(project) = watched_root.parent() {
        for dir in [
            "scenes",
            "prefabs",
            "paint",
            "kits",
            crate::ui::UI_DIR,
            trino_scene::story::STORY_DIR,
        ] {
            let d = project.join(dir);
            if d.is_dir() {
                debouncer
                    .watch(&d, RecursiveMode::Recursive)
                    .map_err(|e| format!("failed to watch {}: {e}", d.display()))?;
            }
        }
    }

    for d in &also_watched {
        debouncer
            .watch(d, RecursiveMode::Recursive)
            .map_err(|e| format!("failed to watch {}: {e}", d.display()))?;
    }

    Ok(Watch {
        stop,
        _events: Box::new(debouncer),
    })
}
