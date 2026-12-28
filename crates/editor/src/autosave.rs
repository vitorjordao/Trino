//! Edits that are not in their files yet, kept on the side (issue #335,
//! ADR 0104): an editor that dies leaves them, and the next start offers
//! them.
//!
//! Every editor has a folder of its own under [`DIR`], with the unsaved
//! documents and an `index.ron` that says which files they are of. It holds
//! a lock on that folder while it lives, and the system lets go of a lock
//! when a process ends, however it ends: a folder nobody holds is one a
//! dead editor left ([`left_behind`]). An editor that closes takes its
//! folder with it.
//!
//! The text is made and written on a thread: the UI only copies the scene.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

use crate::app::{App, Cmd};
use crate::doc::{Doc, DocKind, text_of};
use crate::log::Level;
use crate::theme::{self, c, icon};

/// In the project's build tree: never committed, gone with `target/`.
pub const DIR: &str = "target/editor/autosave";
const INDEX: &str = "index.ron";
const LOCK: &str = "lock";
const VERSION: u32 = 1;
/// How long an edit may be in memory only.
pub const EVERY: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize, Default)]
struct Index {
    version: u32,
    docs: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Entry {
    /// The document's own file, relative to the project.
    path: PathBuf,
    /// A prefab's logical path; none for a scene.
    prefab: Option<String>,
    /// The side file, in the same folder.
    file: String,
    /// Seconds since the Unix epoch.
    at: u64,
    /// The text of the document's file when it was read, as a number: has
    /// somebody changed it since?
    base: u64,
}

/// A document a dead editor left.
#[derive(Clone, Debug, PartialEq)]
pub struct Left {
    pub path: PathBuf,
    pub prefab: Option<String>,
    pub text: String,
    pub at: u64,
    /// The file on disk is not the one these edits were made on.
    pub moved_on: bool,
    /// The folder to throw away when it is dealt with.
    pub session: PathBuf,
}

enum Job {
    /// The documents with unsaved edits, all of them: what is not here any
    /// more was saved.
    Keep(Vec<Snapshot>),
    Forget(PathBuf),
    #[cfg(test)]
    Say(Sender<()>),
}

struct Snapshot {
    path: PathBuf,
    kind: DocKind,
    scene: trino_scene::Scene,
    disk_text: String,
}

pub struct Autosave {
    dir: PathBuf,
    /// Held while this editor lives.
    lock: Option<File>,
    every: Duration,
    /// When the documents were last looked at.
    last: Instant,
    /// Whether the folder has anything (the thread's last job).
    kept: bool,
    jobs: Sender<Job>,
    errors: Receiver<String>,
}

fn number(text: &str) -> u64 {
    // FNV-1a.
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// All of `text` or none of it: a reader never sees half a file.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

impl Autosave {
    /// Start keeping the project at `root`, a look every `every`.
    pub fn start(root: &Path, every: Duration) -> Result<Autosave, String> {
        let at = |e: std::io::Error| format!("autosave: {}: {e}", root.join(DIR).display());
        // (Two editors in one second, and a process number used again.)
        let id = format!("{}-{}", crate::recent::now(), std::process::id());
        let mut dir = root.join(DIR).join(&id);
        let mut n = 1;
        while dir.exists() {
            n += 1;
            dir = root.join(DIR).join(format!("{id}-{n}"));
        }
        std::fs::create_dir_all(&dir).map_err(at)?;
        // (It gets its name when it is held: under that name, a free one is a
        // dead editor's.)
        let new = dir.join("lock.new");
        let lock = File::create(&new).map_err(at)?;
        lock.try_lock().map_err(|e| at(e.into()))?;
        std::fs::rename(&new, dir.join(LOCK)).map_err(at)?;
        let (jobs, work) = channel();
        let (say, errors) = channel();
        let folder = dir.clone();
        std::thread::Builder::new()
            .name("autosave".into())
            .spawn(move || keep(&folder, &work, &say))
            .map_err(at)?;
        Ok(Autosave {
            dir,
            lock: Some(lock),
            every,
            last: Instant::now(),
            kept: false,
            jobs,
            errors,
        })
    }

    /// Once a frame: look when it is time. How long until the next one.
    pub fn tick<'a>(&mut self, docs: impl Iterator<Item = &'a Doc>) -> Duration {
        if self.last.elapsed() >= self.every {
            self.look(docs);
        }
        self.every.saturating_sub(self.last.elapsed())
    }

    /// Keep what `docs` have unsaved, now.
    pub fn look<'a>(&mut self, docs: impl Iterator<Item = &'a Doc>) {
        self.last = Instant::now();
        let unsaved: Vec<Snapshot> = docs
            .filter(|d| d.dirty())
            .map(|d| Snapshot {
                path: d.path.clone(),
                kind: d.kind.clone(),
                scene: d.scene.clone(),
                disk_text: d.disk_text.clone(),
            })
            .collect();
        if !unsaved.is_empty() || self.kept {
            self.kept = !unsaved.is_empty();
            let _ = self.jobs.send(Job::Keep(unsaved));
        }
    }

    /// Throw a dead editor's folder away, after everything asked before.
    pub fn forget(&self, session: PathBuf) {
        let _ = self.jobs.send(Job::Forget(session));
    }

    /// What went wrong since the last ask.
    pub fn error(&self) -> Option<String> {
        self.errors.try_iter().last()
    }

    /// The editor closes, and whoever closed it said what to do with the
    /// edits: nothing to offer.
    pub fn end(mut self) {
        // The thread ends when nobody can send: what it still had to write
        // is in the folder before the folder goes.
        let (jobs, _) = channel();
        self.jobs = jobs;
        while self.errors.recv().is_ok() {}
        self.lock = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    #[cfg(test)]
    pub fn wait(&self) {
        let (say, done) = channel();
        self.jobs.send(Job::Say(say)).unwrap();
        done.recv().unwrap();
    }
}

/// The thread: one job after the other.
fn keep(dir: &Path, work: &Receiver<Job>, say: &Sender<String>) {
    // Path -> the text kept for it: the same edits are not written twice.
    let mut has: BTreeMap<PathBuf, (Entry, String)> = BTreeMap::new();
    let mut files = 0;
    while let Ok(job) = work.recv() {
        let unsaved = match job {
            Job::Keep(unsaved) => unsaved,
            Job::Forget(session) => {
                let _ = std::fs::remove_dir_all(session);
                continue;
            }
            #[cfg(test)]
            Job::Say(done) => {
                let _ = done.send(());
                continue;
            }
        };
        let mut now = BTreeMap::new();
        let mut changed = false;
        let mut wrote = Ok(());
        for doc in unsaved {
            let text = text_of(&doc.kind, &doc.scene, &doc.disk_text);
            let old = has.remove(&doc.path);
            if let Some(old) = old.as_ref().filter(|(_, t)| *t == text) {
                now.insert(doc.path, old.clone());
                continue;
            }
            // A new name each time: the index goes from one whole file to
            // the other.
            files += 1;
            let entry = Entry {
                path: doc.path.clone(),
                prefab: match doc.kind {
                    DocKind::Prefab { logical } => Some(logical),
                    DocKind::Scene => None,
                },
                file: format!("{files}.ron"),
                at: crate::recent::now(),
                base: number(&doc.disk_text),
            };
            if wrote.is_ok() {
                wrote = write_whole(&dir.join(&entry.file), &text);
            }
            changed = true;
            has.extend(old.map(|o| (doc.path.clone(), o)));
            now.insert(doc.path, (entry, text));
        }
        let gone: Vec<String> = has.into_values().map(|(e, _)| e.file).collect();
        if changed || !gone.is_empty() {
            let index = Index {
                version: VERSION,
                docs: now.values().map(|(e, _)| e.clone()).collect(),
            };
            let text = ron::ser::to_string_pretty(&index, Default::default());
            let text = text.unwrap_or_default();
            // (Not one that names a text that could not be written.)
            if wrote.is_ok() {
                wrote = write_whole(&dir.join(INDEX), &text);
            }
            if wrote.is_ok() {
                for file in gone {
                    let _ = std::fs::remove_file(dir.join(file));
                }
            }
        }
        has = now;
        if let Err(e) = wrote {
            // Written again at the next look.
            has.clear();
            let _ = say.send(format!("autosave: {}: {e}", dir.display()));
        }
    }
}

/// What dead editors left in the project at `root`, newest first. A folder
/// with nothing to offer is thrown away; one whose editor lives is left
/// alone.
pub fn left_behind(root: &Path) -> Vec<Left> {
    let mut out = Vec::new();
    let sessions = std::fs::read_dir(root.join(DIR));
    for session in sessions.into_iter().flatten().flatten() {
        let session = session.path();
        let lock = match File::open(session.join(LOCK)) {
            Ok(lock) => lock,
            // (Just made, its lock not there yet; or no folder of ours.)
            Err(_) => continue,
        };
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => continue,
        }
        let before = out.len();
        let index = match std::fs::read_to_string(session.join(INDEX)) {
            Ok(text) => match ron::from_str::<Index>(&text) {
                Ok(index) if index.version == VERSION => index,
                // Another version's, maybe: nothing here to throw away.
                _ => continue,
            },
            // It died with nothing unsaved.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(_) => continue,
        };
        let mut unread = false;
        for e in index.docs {
            let Ok(text) = std::fs::read_to_string(session.join(&e.file)) else {
                unread = true;
                continue;
            };
            let on_disk = std::fs::read_to_string(root.join(&e.path)).unwrap_or_default();
            // Saved after all, and the editor died before it said so.
            if text == on_disk {
                continue;
            }
            out.push(Left {
                moved_on: number(&on_disk) != e.base,
                path: e.path,
                prefab: e.prefab,
                text,
                at: e.at,
                session: session.clone(),
            });
        }
        if out.len() == before && !unread {
            drop(lock);
            let _ = std::fs::remove_dir_all(&session);
        }
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.at));
    out
}

/// How often to look: `TRINO_EDITOR_AUTOSAVE=<seconds>` (`off`, or 0, for
/// never), else [`EVERY`] in a person's session and never in a scripted one,
/// which leaves nothing behind.
fn every() -> Option<Duration> {
    match std::env::var("TRINO_EDITOR_AUTOSAVE") {
        Ok(v) => match v.trim().parse::<f32>() {
            Ok(s) if s > 0.0 && s.is_finite() => Some(Duration::from_secs_f32(s)),
            _ => None,
        },
        Err(_) => crate::scenes::interactive().then_some(EVERY),
    }
}

/// The project opens: what a dead editor left in it, and this one's own
/// folder. Edits no folder can keep are a warning, not a reason to stop.
pub fn open(root: &Path, log: &mut crate::log::Log) -> (Option<Autosave>, Vec<Left>) {
    let Some(every) = every() else {
        return (None, Vec::new());
    };
    let left = left_behind(root);
    match Autosave::start(root, every) {
        Ok(keep) => (Some(keep), left),
        Err(e) => {
            log.warn(e);
            (None, left)
        }
    }
}

/// The end of a frame.
pub fn frame(app: &mut App, ctx: &egui::Context) {
    let Some(keep) = &mut app.autosave else {
        return;
    };
    let others = app.parked.iter().chain(&app.open_docs);
    let next = keep.tick(std::iter::once(&app.doc).chain(others));
    // (An editor nobody touches draws no frames: the last edits before a
    // pause are the ones to keep.)
    ctx.request_repaint_after(next);
    if let Some(e) = keep.error() {
        app.log.toast(Level::Warn, e);
    }
}

/// How long ago `at` was, in words.
fn ago(at: u64, now: u64) -> String {
    match now.saturating_sub(at) {
        s if s < 90 => "a minute ago".into(),
        s if s < 90 * 60 => format!("{} minutes ago", (s + 30) / 60),
        s if s < 36 * 3600 => format!("{} hours ago", (s + 1800) / 3600),
        s => format!("{} days ago", (s + 43_200) / 86_400),
    }
}

/// The question a project opens with when an editor died in it.
pub fn window(app: &mut App, ctx: &egui::Context) {
    if app.left.is_empty() {
        return;
    }
    let (mut recover, mut discard, mut later) = (false, false, false);
    egui::Modal::new(egui::Id::new("trino-recover")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(
            RichText::new(format!(
                "{}  Recover unsaved changes?",
                icon::CLOCK_COUNTER_CLOCKWISE
            ))
            .heading(),
        );
        ui.add_space(6.0);
        ui.label("The editor closed before these edits were saved:");
        let now = crate::recent::now();
        for l in &app.left {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(l.path.display().to_string())
                        .monospace()
                        .size(12.0),
                );
                ui.label(RichText::new(ago(l.at, now)).color(c::TEXT_FAINT));
            });
            if l.moved_on {
                ui.label(
                    RichText::new(
                        "The file has changed since: recovering replaces what it has now.",
                    )
                    .color(c::WARN)
                    .size(12.0),
                );
            }
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Recovered edits stay unsaved until you save them, and Ctrl+Z undoes them.",
            )
            .color(c::TEXT_WEAK)
            .size(12.0),
        );
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            recover = theme::primary_button(ui, "Recover").clicked();
            discard = ui.button("Discard").clicked();
            later = ui
                .button("Ask me later")
                .on_hover_text("Keeps them for the next start")
                .clicked();
        });
    });
    if later {
        app.left.clear();
    }
    if recover || discard {
        let left = std::mem::take(&mut app.left);
        deal(app, ctx, left, recover);
    }
}

/// Bring `left` back into its documents, or throw it away.
fn deal(app: &mut App, ctx: &egui::Context, mut left: Vec<Left>, recover: bool) {
    let mut done: Vec<PathBuf> = left.iter().map(|l| l.session.clone()).collect();
    done.sort();
    done.dedup();
    if recover {
        // Scenes first: a prefab open for editing is saved when another
        // document comes to the front. The oldest first: where two sessions
        // left one file, the newest edits are the ones in the end.
        left.reverse();
        left.sort_by_key(|l| l.prefab.is_some());
        for l in &left {
            if let Err(e) = bring_back(app, ctx, l) {
                // It stays where it is, for a hand to look at.
                app.log.toast(
                    Level::Error,
                    format!(
                        "{} was not recovered: {e} (kept in {})",
                        l.path.display(),
                        l.session.display()
                    ),
                );
                done.retain(|s| *s != l.session);
            }
        }
        // This session's copy first, then the old one goes.
        app.keep_unsaved();
    }
    if let Some(keep) = &app.autosave {
        for session in done {
            keep.forget(session);
        }
    }
}

fn bring_back(app: &mut App, ctx: &egui::Context, l: &Left) -> Result<(), String> {
    let kind = match &l.prefab {
        Some(logical) => DocKind::Prefab {
            logical: logical.clone(),
        },
        None => DocKind::Scene,
    };
    let scene = crate::app::parse_doc(&kind, &l.text)?;
    if app.doc.path != l.path || app.doc.kind != kind {
        match &l.prefab {
            Some(logical) => app.run(Cmd::EditPrefab(logical.clone()), ctx)?,
            None if app.project.root.join(&l.path).is_file() => {
                app.run(Cmd::OpenScene(l.path.clone()), ctx)?;
            }
            // Never saved, or gone: a document whose first save makes it.
            None => app.show_scene(Doc::scene(
                l.path.clone(),
                trino_scene::Scene::new(crate::scenes::stem(&l.path)),
                String::new(),
            )),
        }
    }
    app.doc.recover(scene);
    app.log.toast(
        Level::Ok,
        format!(
            "{} recovered {}",
            icon::CLOCK_COUNTER_CLOCKWISE,
            l.path.display()
        ),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{Entity, Scene};

    fn doc(root: &Path, file: &str, x: f32) -> Doc {
        let mut scene = Scene::new("yard");
        scene.entities.push(Entity::new("crate"));
        let path = root.join(file);
        let text = scene.to_ron();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        let mut d = Doc::scene(PathBuf::from(file), scene, text);
        d.scene.entities[0].transform.pos[0] = x;
        d
    }

    fn keep(root: &Path, docs: &[Doc]) -> Autosave {
        let mut a = Autosave::start(root, Duration::ZERO).unwrap();
        a.look(docs.iter());
        a.wait();
        assert_eq!(a.error(), None);
        a
    }

    /// [`left_behind`], once the dead editor's lock is free. Another test
    /// that starts a process holds a copy of every open file from its fork
    /// to its exec, this lock too.
    fn left_by_the_dead(root: &Path, want: usize) -> Vec<Left> {
        let from = Instant::now();
        loop {
            let left = left_behind(root);
            if left.len() == want || from.elapsed() > Duration::from_secs(10) {
                assert_eq!(left.len(), want, "{left:?}");
                return left;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn moved(l: &Left) -> f32 {
        Scene::from_ron(&l.text).unwrap().entities[0].transform.pos[0]
    }

    /// Nothing is offered, and the look threw the folder away.
    fn gone(root: &Path, session: &Path) {
        let from = Instant::now();
        while session.exists() && from.elapsed() < Duration::from_secs(10) {
            assert_eq!(left_behind(root), []);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!session.exists());
    }

    #[test]
    fn a_dead_editor_leaves_its_edits_and_a_living_one_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut docs = [
            doc(root, "scenes/a.scene.ron", 1.0),
            doc(root, "scenes/b.scene.ron", 0.0),
        ];
        let mut a = keep(root, &docs);
        assert_eq!(left_behind(root), [], "its editor lives");
        docs[0].scene.entities[0].transform.pos[0] = 2.0;
        a.look(docs.iter());
        a.wait();
        // (Gone without a word: what a crash does to the lock.)
        drop(a);
        // Only what is not in its file.
        let left = left_by_the_dead(root, 1);
        assert_eq!(left[0].path, PathBuf::from("scenes/a.scene.ron"));
        assert_eq!(moved(&left[0]), 2.0, "the last edits");
        assert!(!left[0].moved_on);
        // Asked again, still there; and it says when the file is another.
        std::fs::write(root.join("scenes/a.scene.ron"), "changed").unwrap();
        assert!(left_by_the_dead(root, 1)[0].moved_on);
        // Written after all: nothing to offer, and the folder goes.
        std::fs::write(root.join("scenes/a.scene.ron"), &left[0].text).unwrap();
        gone(root, &left[0].session);
    }

    #[test]
    fn a_save_and_a_close_leave_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let docs = [doc(root, "scenes/a.scene.ron", 1.0)];
        // Saved: the copy goes with the next look.
        let mut a = keep(root, &docs);
        let session = a.dir.clone();
        a.look([].into_iter());
        a.wait();
        let files: Vec<_> = std::fs::read_dir(&session)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != LOCK && n != INDEX)
            .collect();
        assert!(files.is_empty(), "{files:?}");
        drop(a);
        gone(root, &session);
        // Closed: the folder goes, whatever it had.
        let a = keep(root, &docs);
        let session = a.dir.clone();
        a.end();
        assert!(!session.exists());
        assert_eq!(left_behind(root), []);
    }

    #[test]
    fn two_editors_and_a_folder_of_another_version_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let one = keep(root, &[doc(root, "scenes/a.scene.ron", 1.0)]);
        let two = keep(root, &[doc(root, "scenes/b.scene.ron", 2.0)]);
        assert_ne!(one.dir, two.dir);
        drop(two);
        let left = left_by_the_dead(root, 1);
        assert_eq!(moved(&left[0]), 2.0);
        let index = left[0].session.join(INDEX);
        std::fs::write(&index, "(version: 9, docs: [], more: 1)").unwrap();
        assert_eq!(left_behind(root), []);
        assert!(index.exists(), "not ours to throw away");
        one.end();
    }

    /// The other half of the lock: the system lets go of it when the
    /// process is killed, not only when the editor ends well. This test is
    /// its own victim (the child runs it with the variable set).
    #[test]
    fn a_killed_process_lets_go_of_its_edits() {
        const VAR: &str = "TRINO_TEST_AUTOSAVE_VICTIM";
        if let Some(root) = std::env::var_os(VAR) {
            let root = PathBuf::from(root);
            let _a = keep(&root, &[doc(&root, "scenes/a.scene.ron", 7.0)]);
            std::fs::write(root.join("ready"), "").unwrap();
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut victim = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "autosave::tests::a_killed_process_lets_go_of_its_edits",
            ])
            .env(VAR, tmp.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let from = Instant::now();
        while !tmp.path().join("ready").exists() {
            assert!(
                from.elapsed() < Duration::from_secs(30),
                "it never got ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(left_behind(tmp.path()), [], "it is alive");
        victim.kill().unwrap();
        victim.wait().unwrap();
        let left = left_by_the_dead(tmp.path(), 1);
        assert_eq!(moved(&left[0]), 7.0);
    }

    #[test]
    fn how_long_ago_in_words() {
        for (s, want) in [
            (3, "a minute ago"),
            (600, "10 minutes ago"),
            (2 * 3600, "2 hours ago"),
            (3 * 86_400, "3 days ago"),
        ] {
            assert_eq!(ago(1_000_000, 1_000_000 + s), want);
        }
    }
}
