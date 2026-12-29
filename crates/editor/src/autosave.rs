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
//! The text is made and written on a thread, which has a copy of every open
//! document: the UI only copies what changed in them since it last looked
//! (issue #329).

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use trino_scene::Scene;

use crate::app::{App, Cmd};
use crate::changes::{Patch, Places, copied};
use crate::doc::{Doc, DocKind};
use crate::level_files::{Files, changed};
use crate::log::Level;
use crate::theme::{self, c, icon};

/// In the project's build tree: never committed, gone with `target/`.
pub const DIR: &str = "target/editor/autosave";
const INDEX: &str = "index.ron";
const LOCK: &str = "lock";
const VERSION: u32 = 1;
/// How long an edit may be in memory only, while the hand is still on it.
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
    /// The level it was edited in and its name there, when it is a part of
    /// one (issue #337): the same file may be open by itself too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<(PathBuf, String)>,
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
    /// The level it is a part of and its name there, when it was edited there.
    pub level: Option<(PathBuf, String)>,
    /// The side file in `session`.
    pub file: String,
    pub text: String,
    pub at: u64,
    /// The file on disk is not the one these edits were made on.
    pub moved_on: bool,
    /// The text of that one, as a number.
    pub(crate) base: u64,
    /// The dead editor's folder.
    pub session: PathBuf,
}

enum Job {
    /// The open documents, all of them: what is not here any more was
    /// closed. One that waits is not written when a later one is there.
    Keep(Vec<Snapshot>),
    /// These documents of a dead editor's folder are dealt with. `copied`:
    /// not before a `Keep` has them in this editor's folder.
    Forget {
        session: PathBuf,
        files: Vec<String>,
        copied: bool,
    },
    /// The last one: `true` takes the folder away too.
    End(bool),
    #[cfg(test)]
    Say(Sender<()>),
}

struct Snapshot {
    path: PathBuf,
    kind: DocKind,
    change: Change,
    disk_text: Arc<str>,
    files: Files,
    /// Has it edits its file has not?
    unsaved: bool,
    /// What the thread's copy must be now.
    #[cfg(test)]
    check: Option<Scene>,
}

/// What makes the thread's copy of a document the document.
enum Change {
    Whole(Box<Scene>),
    Since(Patch),
}

pub struct Autosave {
    every: Duration,
    /// When the documents were last looked at.
    last: Instant,
    /// The document in front and its edits, as they were at the last frame.
    seen: (PathBuf, u64),
    /// The documents the thread has a copy of: the revision last heard of,
    /// and where the copy may differ from it. `None`: anywhere.
    sent: BTreeMap<PathBuf, (u64, Option<Places>)>,
    jobs: Sender<Job>,
    errors: Receiver<String>,
    #[cfg(test)]
    dir: PathBuf,
}

fn number(text: &str) -> u64 {
    // FNV-1a.
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// All of `text` or none of it: a reader never sees half a file, nor the
/// next start an empty one after a power cut (it is on the disk before it has
/// its name, and before anything that names it).
pub(crate) fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let wrote = File::create(&new).and_then(|mut f| {
        // (Who may read and write the old one may the new one.)
        if let Ok(old) = std::fs::metadata(path) {
            f.set_permissions(old.permissions())?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    let wrote = wrote.and_then(|()| std::fs::rename(&new, path));
    if wrote.is_err() {
        // (On a full disk it has the room the user's own save needs.)
        let _ = std::fs::remove_file(&new);
    }
    wrote
}

fn write_index(dir: &Path, docs: Vec<Entry>) -> std::io::Result<()> {
    let version = VERSION;
    let text = ron::ser::to_string_pretty(&Index { version, docs }, trino_scene::pretty_config());
    write_whole(&dir.join(INDEX), &text.map_err(std::io::Error::other)?)
}

/// Make the folder and hold it.
fn hold(dir: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    // (It gets its name when it is held: under that name, a free one is a
    // dead editor's.)
    let new = dir.join("lock.new");
    let lock = File::create(&new)?;
    lock.try_lock()?;
    std::fs::rename(&new, dir.join(LOCK))?;
    Ok(lock)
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
        let mut keeper = Keeper {
            lock: Some(hold(&dir).map_err(at)?),
            dir: dir.clone(),
            has: BTreeMap::new(),
            index: Vec::new(),
            files: 0,
            owed: Vec::new(),
            scenes: BTreeMap::new(),
        };
        let (jobs, work) = channel();
        let (say, errors) = channel();
        std::thread::Builder::new()
            .name("autosave".into())
            .spawn(move || keeper.run(&work, &say))
            .map_err(at)?;
        Ok(Autosave {
            every,
            last: Instant::now(),
            seen: Default::default(),
            sent: BTreeMap::new(),
            jobs,
            errors,
            #[cfg(test)]
            dir,
        })
    }

    /// Once a frame, `front` first: look when an edit has ended or the round
    /// has come. How long until the next one. (An edit is not left to a
    /// timer: a window that is hidden draws no frames, and nothing here runs
    /// until it shows again.)
    pub fn tick<'a>(&mut self, front: &'a Doc, others: impl Iterator<Item = &'a Doc>) -> Duration {
        // (A drag has more revisions than a document remembers.)
        self.follow(front);
        let ended = self.seen.1 != front.edits || self.seen.0 != front.path;
        if ended || self.last.elapsed() >= self.every {
            self.seen = (front.path.clone(), front.edits);
            self.look(std::iter::once(front).chain(others));
            return self.every;
        }
        self.every.saturating_sub(self.last.elapsed())
    }

    /// Note where `doc` has changed since the last call.
    fn follow(&mut self, doc: &Doc) {
        let Some((rev, places)) = self.sent.get_mut(&doc.path) else {
            return;
        };
        if let Some(p) = places {
            match doc.since(*rev) {
                Some(new) if new.few(doc.entities()) => p.merge(&new),
                _ => *places = None,
            }
        }
        *rev = doc.rev();
    }

    /// Keep what `docs`, the open ones, have unsaved, now.
    pub fn look<'a>(&mut self, docs: impl Iterator<Item = &'a Doc>) {
        self.last = Instant::now();
        let mut sent = BTreeMap::new();
        let mut open = Vec::new();
        for d in docs {
            self.follow(d);
            // (What was edited and not synced yet is in no revision.)
            let synced = d.scene.touched().is_empty();
            let places = self.sent.remove(&d.path).and_then(|(_, p)| p);
            let part = places
                .filter(|_| synced)
                .and_then(|p| copied(&d.scene, &p, d.entities()));
            open.push(Snapshot {
                path: d.path.clone(),
                kind: d.kind.clone(),
                change: match part {
                    Some(patch) => Change::Since(patch),
                    None => Change::Whole(Box::new(d.scene.clone())),
                },
                disk_text: d.disk_text.clone(),
                files: d.files.clone(),
                unsaved: d.dirty(),
                #[cfg(test)]
                check: (d.entities() <= crate::kept::CHECKED).then(|| d.scene.clone()),
            });
            let places = synced.then(Places::default);
            sent.insert(d.path.clone(), (d.rev(), places));
        }
        self.sent = sent;
        let _ = self.jobs.send(Job::Keep(open));
    }

    /// These side files of a dead editor's folder are dealt with; the folder
    /// goes with its last one. `copied`: they are this editor's now, so not
    /// before it has its own copy, however long that takes.
    pub fn forget(&self, session: PathBuf, files: Vec<String>, copied: bool) {
        let _ = self.jobs.send(Job::Forget {
            session,
            files,
            copied,
        });
    }

    /// What went wrong since the last ask.
    pub fn error(&self) -> Option<String> {
        self.errors.try_iter().last()
    }

    /// The editor closes, and whoever closed it said what to do with the
    /// edits: nothing to offer.
    pub fn end(self) {
        self.stop(true);
    }

    /// The editor closes and nobody was asked (the display went away, the
    /// system ends the session): the next start does.
    pub fn leave(self) {
        self.stop(false);
    }

    fn stop(self, remove: bool) {
        let _ = self.jobs.send(Job::End(remove));
        // (The thread ends after what it still had to write.)
        while self.errors.recv().is_ok() {}
    }

    #[cfg(test)]
    pub fn wait(&self) {
        let (say, done) = channel();
        self.jobs.send(Job::Say(say)).unwrap();
        done.recv().unwrap();
    }
}

/// A document to write, its scene among [`Keeper::scenes`].
struct Unsaved {
    path: PathBuf,
    kind: DocKind,
    disk_text: Arc<str>,
    files: Files,
}

/// A file, and the level it was edited in when that was not by itself.
type Of = (PathBuf, Option<PathBuf>);

/// A file's text to keep.
struct Edited {
    of: Of,
    prefab: Option<String>,
    level: Option<(PathBuf, String)>,
    base: u64,
    text: Arc<str>,
}

/// The thread's side: one job after the other.
struct Keeper {
    dir: PathBuf,
    /// Held while this editor lives.
    lock: Option<File>,
    /// The copies in the folder and the text of each: the same edits are not
    /// written twice.
    has: BTreeMap<Of, (Entry, Arc<str>)>,
    /// What the index on disk names: those, but after a write that failed.
    index: Vec<Entry>,
    files: usize,
    /// Dead editors' documents that are this one's now, waiting for its copy.
    owed: Vec<(PathBuf, Vec<String>)>,
    /// Every open document's scene, as of the last `Keep`.
    scenes: BTreeMap<PathBuf, Scene>,
}

impl Keeper {
    fn run(&mut self, work: &Receiver<Job>, say: &Sender<String>) {
        // (The same trouble at every look is said once.)
        let mut trouble = None;
        // Whether the last `Keep` is in the folder, whole.
        let mut kept = true;
        let mut next = None;
        while let Some(job) = next.take().or_else(|| work.recv().ok()) {
            match job {
                Job::Keep(open) => {
                    let mut unsaved = self.take_in(open);
                    // Edits come faster than a big scene is written.
                    while next.is_none() {
                        match work.try_recv() {
                            Ok(Job::Keep(newer)) => unsaved = self.take_in(newer),
                            Ok(other) => next = Some(other),
                            Err(_) => break,
                        }
                    }
                    let unnamed = unsaved.iter().find(|d| d.path.to_str().is_none());
                    let unnamed = unnamed.map(|d| {
                        let name = d.path.display();
                        format!("{name} is not kept: its name is not text")
                    });
                    unsaved.retain(|d| d.path.to_str().is_some());
                    let wrote = self.keep(unsaved);
                    kept = wrote.is_ok();
                    if kept {
                        self.pay();
                    }
                    let new = wrote.err().or(unnamed);
                    if let Some(e) = new.as_ref().filter(|_| new != trouble) {
                        let _ = say.send(format!("autosave: {}: {e}", self.dir.display()));
                    }
                    trouble = new;
                }
                Job::Forget {
                    session,
                    files,
                    copied,
                } => {
                    self.owed.push((session, files));
                    if kept || !copied {
                        self.pay();
                    }
                }
                Job::End(remove) => {
                    if remove {
                        // What was recovered is saved now, or dropped.
                        self.pay();
                        // (The index first: a free folder with one is
                        // somebody's to recover.)
                        let _ = std::fs::remove_file(self.dir.join(INDEX));
                    }
                    self.lock = None;
                    if remove {
                        let _ = std::fs::remove_dir_all(&self.dir);
                    }
                    return;
                }
                #[cfg(test)]
                Job::Say(done) => {
                    let _ = done.send(());
                }
            }
        }
    }

    /// The copies are what the documents were at this look; gives those with
    /// unsaved edits.
    fn take_in(&mut self, open: Vec<Snapshot>) -> Vec<Unsaved> {
        let mut had = std::mem::take(&mut self.scenes);
        let mut unsaved = Vec::new();
        for d in open {
            let scene = match (d.change, had.remove(&d.path)) {
                (Change::Whole(scene), _) => *scene,
                (Change::Since(patch), Some(mut scene)) => {
                    let _ = patch.apply(&mut scene);
                    scene
                }
                // (Never: only of what was sent before.)
                (Change::Since(_), None) => continue,
            };
            #[cfg(test)]
            if let Some(check) = &d.check {
                assert!(scene == *check, "the copy of {} is old", d.path.display());
            }
            self.scenes.insert(d.path.clone(), scene);
            if d.unsaved {
                unsaved.push(Unsaved {
                    path: d.path,
                    kind: d.kind,
                    disk_text: d.disk_text,
                    files: d.files,
                });
            }
        }
        unsaved
    }

    fn pay(&mut self) {
        for (session, files) in self.owed.drain(..) {
            forget(&session, &files);
        }
    }

    fn drop_file(&self, e: &Entry) {
        let _ = std::fs::remove_file(self.dir.join(&e.file));
    }

    /// The files `doc` has edits for, with what a save would write.
    fn edited(&self, doc: &Unsaved) -> Vec<Edited> {
        let scene = &self.scenes[&doc.path];
        let files = changed(&doc.kind, &doc.path, scene, &doc.disk_text, &doc.files);
        // A file with nothing of the person's is offered to nobody: a document
        // is unsaved for another program's text too, with their edits undone.
        // (And for one that is gone or that a save of it left half written:
        // what is here is the only whole copy.)
        let theirs = files.into_iter().filter(|c| {
            let only = doc.files.left_half(c.part) || doc.files.is_gone(c.part);
            only || !doc.files.as_read(&doc.kind, c)
        });
        let edited = theirs.map(|c| Edited {
            of: (c.file, c.part.map(|_| doc.path.clone())),
            prefab: match &doc.kind {
                DocKind::Prefab { logical, .. } => Some(logical.clone()),
                DocKind::Scene => None,
            },
            level: c.part.map(|name| (doc.path.clone(), name.to_string())),
            base: number(c.was),
            text: c.text.into(),
        });
        edited.collect()
    }

    /// The folder has what is in `unsaved`. A text that can not be written
    /// leaves the document's copy before it, and the reason.
    fn keep(&mut self, unsaved: Vec<Unsaved>) -> Result<(), String> {
        if unsaved.is_empty() && self.index.is_empty() {
            return Ok(());
        }
        // `cargo clean` takes the folder and its lock from a living editor.
        if !self.dir.join(LOCK).is_file() {
            self.has.clear();
            self.index.clear();
            self.lock = Some(hold(&self.dir).map_err(|e| e.to_string())?);
        }
        let edited: Vec<Edited> = unsaved.iter().flat_map(|d| self.edited(d)).collect();
        // What was saved or dropped goes first, and needs no room to: a file
        // the index names and nobody finds is offered to nobody.
        let had = std::mem::take(&mut self.has);
        for (of, copy) in had {
            match edited.iter().any(|e| e.of == of) {
                true => _ = self.has.insert(of, copy),
                false => self.drop_file(&copy.0),
            }
        }
        let mut wrote = Ok(());
        let mut now = BTreeMap::new();
        let mut new = Vec::new();
        for Edited {
            of,
            prefab,
            level,
            base,
            text,
        } in edited
        {
            let old = self.has.get(&of);
            if let Some(old) = old.filter(|(e, t)| e.base == base && *t == text) {
                now.insert(of, old.clone());
                continue;
            }
            // A new name each time: the index goes from one whole file to
            // the other.
            self.files += 1;
            let entry = Entry {
                path: of.0.clone(),
                prefab,
                level,
                file: format!("{}.ron", self.files),
                at: crate::recent::now(),
                base,
            };
            match write_whole(&self.dir.join(&entry.file), &text) {
                Ok(()) => {
                    new.push(entry.clone());
                    now.insert(of, (entry, text));
                }
                Err(e) => {
                    wrote = Err(e);
                    if let Some(old) = old {
                        now.insert(of, old.clone());
                    }
                }
            }
        }
        let want: Vec<Entry> = now.values().map(|(e, _)| e.clone()).collect();
        let named = match (want == self.index, want.is_empty()) {
            (true, _) => Ok(()),
            (_, true) => match std::fs::remove_file(self.dir.join(INDEX)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            _ => write_index(&self.dir, want.clone()),
        };
        // What the index does not name goes: the old texts, or, when it
        // could not be written, the new ones (written again at the next look).
        match named {
            Ok(()) => {
                let old = std::mem::replace(&mut self.index, want);
                let gone = old.iter().filter(|e| !self.index.contains(e));
                gone.for_each(|e| self.drop_file(e));
                self.has = now;
            }
            Err(_) => new.iter().for_each(|e| self.drop_file(e)),
        }
        wrote.and(named).map_err(|e| e.to_string())
    }
}

/// Take `files` out of a dead editor's folder, and the folder with the last.
fn forget(session: &Path, files: &[String]) {
    let index = std::fs::read_to_string(session.join(INDEX));
    let index = index.ok().and_then(|t| ron::from_str::<Index>(&t).ok());
    let mut rest = index.unwrap_or_default().docs;
    rest.retain(|e| !files.contains(&e.file));
    // (Not written: they are offered again, no more than that.)
    let _ = match rest.is_empty() {
        true => std::fs::remove_dir_all(session),
        false => write_index(session, rest),
    };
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
            let text = match std::fs::read_to_string(session.join(&e.file)) {
                Ok(text) => text,
                Err(e) => {
                    // (Not there: saved, and the index not yet written.)
                    unread |= e.kind() != std::io::ErrorKind::NotFound;
                    continue;
                }
            };
            let on_disk = std::fs::read_to_string(root.join(&e.path)).unwrap_or_default();
            // Saved after all, and the editor died before it said so.
            if text == on_disk {
                continue;
            }
            out.push(Left {
                moved_on: number(&on_disk) != e.base,
                base: e.base,
                path: e.path,
                prefab: e.prefab,
                level: e.level,
                file: e.file,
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

/// Did a file of `left` change since the question was made? It says so from
/// now on.
fn moved_since(root: &Path, left: &mut [Left]) -> bool {
    let mut any = false;
    for l in left.iter_mut().filter(|l| !l.moved_on) {
        let on_disk = std::fs::read_to_string(root.join(&l.path)).unwrap_or_default();
        l.moved_on = number(&on_disk) != l.base;
        any |= l.moved_on;
    }
    any
}

/// How often to look: `TRINO_EDITOR_AUTOSAVE=<seconds>` (`off`, or 0, for
/// never), else [`EVERY`] in a person's session and never in a scripted one,
/// which leaves nothing behind.
fn every() -> Option<Duration> {
    match std::env::var("TRINO_EDITOR_AUTOSAVE") {
        Ok(v) => seconds(&v),
        Err(_) => crate::scenes::interactive().then_some(EVERY),
    }
}

fn seconds(v: &str) -> Option<Duration> {
    // (A day is never, for a session's edits.)
    let s = v.trim().parse::<f32>().ok().filter(|s| *s > 0.0)?;
    Some(Duration::from_secs_f32(s.min(86_400.0)))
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
    // The window may be hidden next, with a value still in the hand.
    let left = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(false));
    if ctx.input(|i| i.events.iter().any(left)) {
        keep.look(std::iter::once(&app.doc).chain(others.clone()));
    }
    let next = keep.tick(&app.doc, others);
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
        // (The buttons stay in the window however many files there are.)
        let list = egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 260.0);
        list.show(ui, |ui| {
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
        });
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
    // (A save goes over what a file has now only where the question said it.)
    if recover && moved_since(&app.project.root, &mut app.left) {
        ctx.request_repaint();
        return;
    }
    if recover || discard {
        let left = std::mem::take(&mut app.left);
        deal(app, ctx, left, recover);
    }
}

/// Bring `left` back into its documents, or throw it away.
fn deal(app: &mut App, ctx: &egui::Context, mut left: Vec<Left>, recover: bool) {
    let mut done = left.clone();
    if recover {
        done.clear();
        // The oldest first: where two sessions left one file, the newest
        // edits are the ones in the end.
        left.sort_by_key(|l| l.at);
        let (mut prefabs, scenes): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|l| l.prefab.is_some());
        let mut bring = |app: &mut App, l: Left| match bring_back(app, ctx, &l) {
            Ok(()) => done.push(l),
            // It stays where it is, for a hand to look at.
            Err(e) => app.log.toast(
                Level::Error,
                format!(
                    "{} was not recovered: {e} (kept in {})",
                    l.path.display(),
                    l.session.display()
                ),
            ),
        };
        // (A level's own file says which parts it has.)
        let (parts, scenes): (Vec<_>, Vec<_>) = scenes.into_iter().partition(|l| l.level.is_some());
        for l in scenes.into_iter().chain(parts) {
            bring(app, l);
        }
        // Of the prefabs only one, the last edited of those that still open:
        // one is open at a time, and leaving it writes its file, which nobody
        // asked for.
        while let Some(last) = prefabs.last().map(|l| l.path.clone()) {
            let (these, others) = prefabs.into_iter().partition(|l| l.path == last);
            prefabs = others;
            for l in these {
                bring(app, l);
            }
            if app.doc.path == last {
                break;
            }
        }
        for l in prefabs {
            app.log.toast(
                Level::Info,
                format!(
                    "{}: kept for the next start (one prefab is open at a time)",
                    l.path.display()
                ),
            );
        }
        // This session's copy first, then the old one goes.
        app.keep_unsaved();
    }
    let mut sessions: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for l in done {
        sessions.entry(l.session).or_default().push(l.file);
    }
    if let Some(keep) = &app.autosave {
        for (session, files) in sessions {
            keep.forget(session, files, recover);
        }
    }
}

fn bring_back(app: &mut App, ctx: &egui::Context, l: &Left) -> Result<(), String> {
    let kind = match &l.prefab {
        Some(logical) => {
            let kept = trino_scene::Prefab::from_ron(&l.text)?;
            let variant = kept.base.is_some();
            // (Before anything is opened.)
            if let Some(there) = app.lib.prefabs.get(logical) {
                crate::doc::same_sort(logical, variant, there)?;
            }
            DocKind::Prefab {
                logical: logical.clone(),
                variant,
            }
        }
        None => DocKind::Scene,
    };
    let scene = crate::app::parse_doc(&kind, &l.text)?;
    // The document it goes in.
    let path = l.level.as_ref().map_or(&l.path, |(level, _)| level);
    if app.doc.path != *path || app.doc.kind != kind {
        match &l.prefab {
            Some(logical) => app.run(Cmd::EditPrefab(logical.clone()), ctx)?,
            // (Open already: another dead editor left it too.)
            None if app.scene_is_open(path) || app.project.root.join(path).is_file() => {
                app.run(Cmd::OpenScene(path.clone()), ctx)?;
            }
            // Never saved, or gone: a document whose first save makes it.
            None => app.show_scene(Doc::scene(
                path.clone(),
                trino_scene::Scene::new(crate::scenes::stem(path)),
                String::new(),
            )),
        }
    }
    match &l.prefab {
        Some(_) => app.doc.recover(scene),
        None => {
            let part = l.level.as_ref().map(|(_, name)| &**name);
            app.doc.recover_file(part, scene)?;
        }
    }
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
    use crate::doc::{Saving, text_of};
    use crate::level_files::{CUT, Outside};
    use trino_scene::Entity;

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

    /// A document that is unsaved for another program's text alone, its own
    /// edit undone, is offered to nobody; with the edit, it is.
    #[test]
    fn an_edit_taken_back_is_not_offered() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut d = doc(root, "scenes/a.scene.ron", 0.0);
        d.path = root.join("scenes/a.scene.ron");
        d.commit(true);
        d.scene.entities[0].transform.pos[0] = 2.0;
        d.commit(true);
        let theirs = Scene::new("theirs").to_ron();
        std::fs::write(&d.path, theirs).unwrap();
        let path = d.path.clone();
        assert!(matches!(d.outside(&path), Outside::Left(_)));
        let mut a = keep(root, std::slice::from_ref(&d));
        assert!(files(&a).contains(&"1.ron".into()), "with the edit");
        assert!(d.undo());
        assert!(d.dirty());
        a.look(std::iter::once(&d));
        a.wait();
        drop(a);
        left_by_the_dead(root, 0);
    }

    /// What is on the screen is the only whole copy of a file that is gone,
    /// and of one a save left half written: both are kept, with no edit too,
    /// and recovered.
    #[test]
    fn a_file_the_disk_has_not_whole_is_kept_with_no_edit() {
        const ISLE: &str = r#"(version: 17, name: "isle", parts: ["north"], entities: [
    (name: "start"),
])"#;
        const NORTH: &str = r#"(version: 11, name: "north", entities: [(name: "tower")])"#;
        for half in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let isle = root.join("isle.scene.ron");
            let north = root.join("north.scene.ron");
            std::fs::write(&isle, ISLE).unwrap();
            std::fs::write(&north, NORTH).unwrap();
            let mut d = Doc::open(isle.clone(), ISLE.into()).unwrap();
            if half {
                let tower = find(&d, "tower");
                d.scene.get_mut(&tower).unwrap().transform.pos[0] = 2.0;
                d.commit(true);
                CUT.set(Some(20));
                assert!(d.save(Saving::Asked).is_err());
                assert!(d.undo());
            } else {
                std::fs::remove_file(&north).unwrap();
                assert_eq!(d.outside(&north), Outside::Gone);
            }
            drop(keep(root, std::slice::from_ref(&d)));
            let left = left_by_the_dead(root, 1);
            assert_eq!(left[0].level.as_ref().map(|l| &*l.1), Some("north"));
            // The next editor finds the level without it, and writes it.
            if !half {
                let mut next = Doc::open(isle, ISLE.into()).unwrap();
                let kept = Scene::from_ron(&left[0].text).unwrap();
                next.recover_file(Some("north"), kept).unwrap();
                next.save(Saving::Asked).unwrap();
                let back = Scene::from_ron(&std::fs::read_to_string(&north).unwrap());
                assert_eq!(back.unwrap().entities[0].name, "tower");
            }
        }
    }

    fn find(d: &Doc, name: &str) -> Vec<usize> {
        let at = d.scene.entities.iter().position(|e| e.name == name);
        vec![at.unwrap()]
    }

    /// The same for a document of one file.
    #[test]
    fn a_deleted_scene_is_kept_with_no_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut d = doc(root, "scenes/a.scene.ron", 0.0);
        d.path = root.join("scenes/a.scene.ron");
        std::fs::remove_file(&d.path).unwrap();
        let path = d.path.clone();
        assert_eq!(d.outside(&path), Outside::Gone);
        drop(keep(root, std::slice::from_ref(&d)));
        let left = left_by_the_dead(root, 1);
        assert_eq!(moved(&left[0]), 0.0);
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
        assert_eq!(files(&a), [""; 0]);
        drop(a);
        gone(root, &session);
        // Closed: the folder goes, whatever it had.
        let a = keep(root, &docs);
        let session = a.dir.clone();
        a.end();
        assert!(!session.exists());
        assert_eq!(left_behind(root), []);
    }

    /// Dropped with nobody asked, the editor leaves its edits; a document
    /// that is dealt with goes alone.
    #[test]
    fn an_editor_closed_by_the_system_leaves_its_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let docs = [
            doc(root, "scenes/a.scene.ron", 1.0),
            doc(root, "scenes/b.scene.ron", 2.0),
        ];
        let mut a = Autosave::start(root, EVERY).unwrap();
        a.look(docs.iter());
        a.leave();
        let left = left_by_the_dead(root, 2);
        // (The newest first, and the two may be of one second or of two.)
        let first = left.iter().find(|l| l.path == docs[0].path).unwrap();
        let b = Autosave::start(root, EVERY).unwrap();
        b.forget(first.session.clone(), vec![first.file.clone()], false);
        b.wait();
        let rest = left_by_the_dead(root, 1);
        assert_eq!(rest[0].path, docs[1].path);
        b.forget(rest[0].session.clone(), vec![rest[0].file.clone()], false);
        b.wait();
        assert!(!rest[0].session.exists());
        b.end();
    }

    /// One file edited in two levels, and by itself, has a copy for each: they
    /// are three edits, and each goes back where it was made.
    #[test]
    fn a_part_edited_in_two_levels_has_a_copy_for_each() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let level = r#"(version: 17, name: "bay", parts: ["door"], entities: [])"#;
        let door = r#"(version: 11, name: "door", entities: [(name: "door")])"#;
        let file = |name: &str| root.join(format!("{name}.scene.ron"));
        for (name, text) in [("bay", level), ("lake", level), ("door", door)] {
            std::fs::write(file(name), text).unwrap();
        }
        let edited = |(name, x): (&str, f32)| {
            let text = std::fs::read_to_string(file(name)).unwrap();
            let mut doc = Doc::open(file(name), text).unwrap();
            doc.scene.entities[0].transform.pos[0] = x;
            doc
        };
        let docs = [("bay", 1.0), ("lake", 2.0), ("door", 3.0)].map(edited);
        let mut a = Autosave::start(root, EVERY).unwrap();
        a.look(docs.iter());
        a.leave();
        let left = left_by_the_dead(root, 3);
        let of = |l: &Left| {
            assert_eq!(l.path, file("door"));
            let level = l.level.as_ref().map(|(level, _)| level.clone());
            (level, moved(l) as i32)
        };
        let mut kept: Vec<_> = left.iter().map(of).collect();
        kept.sort_by_key(|k| k.1);
        assert_eq!(
            kept,
            [(Some(file("bay")), 1), (Some(file("lake")), 2), (None, 3)]
        );
    }

    /// The old copy is thrown away for a new one only when there is a new
    /// one, and a copy that could not be written does not leave one the user
    /// has saved over.
    #[test]
    fn a_disk_that_refuses_loses_nothing_and_offers_nothing_old() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut docs = [doc(root, "scenes/a.scene.ron", 1.0)];
        drop(keep(root, &docs));
        let left = left_by_the_dead(root, 1);

        let mut b = Autosave::start(root, EVERY).unwrap();
        // (A folder where the file would go: refused on every system.)
        let refuse = |b: &Autosave, n: usize| std::fs::create_dir(b.dir.join(format!("{n}.new")));
        refuse(&b, 1).unwrap();
        b.look(docs.iter());
        b.forget(left[0].session.clone(), vec![left[0].file.clone()], true);
        b.wait();
        assert!(b.error().is_some_and(|e| e.contains("autosave")));
        assert_eq!(left_behind(root), left, "still the only copy");
        // Room again: the next look writes it, and the old one goes with no
        // second word.
        b.look(docs.iter());
        b.wait();
        assert_eq!(b.error(), None);
        assert_eq!(left_behind(root), []);

        // x = 1 is kept, x = 2 could not be, and the user saves x = 2.
        docs[0].scene.entities[0].transform.pos[0] = 2.0;
        refuse(&b, 3).unwrap();
        b.look(docs.iter());
        b.wait();
        b.look(docs.iter().take(0));
        let path = root.join(&docs[0].path);
        std::fs::write(path, docs[0].to_text()).unwrap();
        b.wait();
        let session = b.dir.clone();
        drop(b);
        gone(root, &session);
    }

    fn files(a: &Autosave) -> Vec<String> {
        let files = std::fs::read_dir(&a.dir).unwrap();
        let names = files.map(|e| e.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|n| n != LOCK).collect();
        names.sort();
        names
    }

    /// A copy that is refused half way takes no room (the user's own save
    /// needs it), costs the document no copy it had, and keeps no other
    /// document's alive that was saved.
    #[test]
    fn a_refused_copy_leaves_no_trace() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut docs = [
            doc(root, "scenes/a.scene.ron", 1.0),
            doc(root, "scenes/b.scene.ron", 1.0),
            doc(root, "scenes/c.scene.ron", 1.0),
        ];
        let mut a = keep(root, &docs);
        assert_eq!(files(&a), ["1.ron", "2.ron", "3.ron", INDEX]);
        // (Written, and not to be given its name.)
        let refuse = |a: &Autosave, n| {
            std::fs::create_dir_all(a.dir.join(format!("{n}.ron/full"))).unwrap();
        };
        refuse(&a, 4);
        docs[1].scene.entities[0].transform.pos[0] = 2.0;
        // `a` was saved: it goes, whatever happens to `b`.
        a.look(docs.iter().skip(1));
        a.wait();
        assert!(a.error().is_some());
        assert_eq!(files(&a), ["2.ron", "3.ron", "4.ron", INDEX], "no 4.new");
        std::fs::remove_dir_all(a.dir.join("4.ron")).unwrap();
        // The index refused: the new text goes too, and so does `c`'s, saved
        // meanwhile.
        std::fs::rename(a.dir.join(INDEX), a.dir.join("old")).unwrap();
        std::fs::create_dir_all(a.dir.join(INDEX).join("full")).unwrap();
        a.look(docs.iter().skip(1).take(1));
        a.wait();
        assert_eq!(files(&a), ["2.ron", INDEX, "old"]);
        std::fs::remove_dir_all(a.dir.join(INDEX)).unwrap();
        std::fs::rename(a.dir.join("old"), a.dir.join(INDEX)).unwrap();
        let before = a.dir.clone();
        drop(a);
        let left = left_by_the_dead(root, 1);
        assert_eq!((&left[0].path, moved(&left[0])), (&docs[1].path, 1.0));

        let a = keep(root, &docs[1..2]);
        assert_eq!(files(&a), ["1.ron", INDEX]);
        // Gone from under the index: nothing to offer, and nothing in the way.
        std::fs::remove_file(a.dir.join("1.ron")).unwrap();
        let session = a.dir.clone();
        drop(a);
        std::fs::remove_dir_all(before).unwrap();
        gone(root, &session);
    }

    /// Edits come faster than they are written: the last ones are in the
    /// folder, and what was asked between them is done in its turn.
    #[test]
    fn a_queue_of_edits_ends_with_the_last() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut docs = [doc(root, "scenes/a.scene.ron", 1.0)];
        drop(keep(root, &docs));
        let old = left_by_the_dead(root, 1).remove(0);
        let mut a = Autosave::start(root, EVERY).unwrap();
        for i in 0..40 {
            docs[0].scene.entities[0].transform.pos[0] = 10.0 + i as f32;
            a.look(docs.iter());
            if i == 20 {
                a.forget(old.session.clone(), vec![old.file.clone()], true);
            }
        }
        a.wait();
        assert_eq!(a.error(), None);
        assert!(!old.session.exists());
        assert_eq!(files(&a).len(), 2);
        a.leave();
        assert_eq!(moved(&left_by_the_dead(root, 1)[0]), 49.0);
    }

    /// Whatever is edited, undone, saved or read again between two looks, and
    /// however many frames are between them, the thread's copy is the
    /// document. (Its side is run here, a look at a time, and writes nothing.)
    #[test]
    fn a_copy_follows_every_edit() {
        use crate::edits::{Dice, world};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (mut whole, mut looks) = (0, 0);
        for seed in 1..=6 {
            let mut dice = Dice::new(seed);
            let w = world();
            let path = root.join(format!("{seed}.scene.ron"));
            let mut front = Doc::scene(path.clone(), w.scene.clone(), w.scene.to_ron());
            let mut other = doc(root, "scenes/b.scene.ron", 3.0);
            let (jobs, work) = channel();
            let mut a = Autosave {
                every: EVERY,
                last: Instant::now(),
                seen: Default::default(),
                sent: BTreeMap::new(),
                jobs,
                errors: channel().1,
                dir: root.into(),
            };
            let mut keeper = Keeper {
                dir: root.into(),
                lock: None,
                has: BTreeMap::new(),
                index: Vec::new(),
                files: 0,
                owed: Vec::new(),
                scenes: BTreeMap::new(),
            };
            for step in 0..200 {
                let at = dice.path(&front.scene);
                match dice.roll(16) {
                    0..=4 => w.change(front.scene.get_mut(&at).unwrap(), &mut dice),
                    5..=8 => w.change(&mut front.scene.own(&at).unwrap(), &mut dice),
                    9 => w.arrange(&mut front.scene, &mut dice),
                    10 => w.set(&mut front.scene, &mut dice),
                    11 => _ = front.undo(),
                    12 => _ = front.redo(),
                    13 => _ = front.save(crate::doc::Saving::Asked).unwrap(),
                    14 => {
                        let mut disk = front.scene.clone();
                        w.arrange(&mut disk, &mut dice);
                        let text = disk.to_ron();
                        std::fs::write(&path, &text).unwrap();
                        front.reload_from(disk, text);
                    }
                    _ => other.scene.entities[0].transform.pos[1] = step as f32,
                }
                // (A look with an edit no frame has seen the end of too.)
                if dice.roll(8) > 0 {
                    front.commit(dice.roll(3) > 0);
                }
                let before = a.last;
                match dice.roll(3) {
                    0 => a.look([&front, &other].into_iter()),
                    _ => _ = a.tick(&front, [&other].into_iter()),
                }
                // (Now and then more than one waits.)
                if a.last == before || dice.roll(4) == 0 {
                    continue;
                }
                let mut unsaved = Vec::new();
                while let Ok(Job::Keep(open)) = work.try_recv() {
                    let changed = &open[0].change;
                    whole += usize::from(matches!(changed, Change::Whole(_)));
                    looks += 1;
                    unsaved = keeper.take_in(open);
                }
                let kept = unsaved.iter().find(|d| d.path == path);
                let kept = kept.map(|d| text_of(&d.kind, &keeper.scenes[&path], &d.disk_text));
                let want = front.dirty().then(|| front.to_text());
                assert_eq!(kept, want, "seed {seed}, step {step}");
            }
        }
        assert!(looks > 300 && whole < looks / 2, "{whole} of {looks} whole");
    }

    #[test]
    fn seconds_of_any_size() {
        assert_eq!(seconds("20"), Some(EVERY));
        assert_eq!(seconds("1e20"), Some(Duration::from_secs(86_400)));
        assert_eq!(seconds("inf"), Some(Duration::from_secs(86_400)));
        for never in ["off", "0", "-1", "NaN", ""] {
            assert_eq!(seconds(never), None, "{never}");
        }
    }

    /// The same trouble at each look is said once, and keeps nobody waiting.
    #[test]
    #[cfg(unix)]
    fn a_name_that_is_not_text_does_not_cost_the_others_their_copy() {
        use std::os::unix::ffi::OsStrExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut odd = doc(root, "scenes/a.scene.ron", 1.0);
        odd.path = std::ffi::OsStr::from_bytes(b"scenes/\xff.scene.ron").into();
        let docs = [odd, doc(root, "scenes/b.scene.ron", 2.0)];
        let mut a = Autosave::start(root, EVERY).unwrap();
        a.look(docs.iter());
        let dead = Autosave::start(root, EVERY).unwrap();
        let session = dead.dir.clone();
        dead.leave();
        a.forget(session.clone(), vec!["1.ron".into()], true);
        a.wait();
        assert!(!session.exists());
        assert!(a.error().is_some_and(|e| e.contains("not text")));
        a.look(docs.iter());
        a.wait();
        assert_eq!(a.error(), None);
        drop(a);
        assert_eq!(moved(&left_by_the_dead(root, 1)[0]), 2.0);
    }

    /// `cargo clean` with the editor open: the next look makes the folder
    /// again, held as before.
    #[test]
    #[cfg(unix)]
    fn a_clean_under_a_living_editor_does_not_end_the_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let docs = [doc(root, "scenes/a.scene.ron", 1.0)];
        let mut a = keep(root, &docs);
        std::fs::remove_dir_all(root.join("target")).unwrap();
        a.look(docs.iter());
        a.wait();
        assert_eq!(a.error(), None);
        assert!(a.dir.join(INDEX).is_file());
        assert_eq!(left_behind(root), [], "its editor lives");
        drop(a);
        left_by_the_dead(root, 1);
    }

    /// An edit is kept when it ends, not at the next round: the frames may
    /// stop right after it (a window that is hidden draws none).
    #[test]
    fn an_edit_is_kept_as_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut front = doc(root, "scenes/a.scene.ron", 0.0);
        let hour = Duration::from_secs(3600);
        let mut a = Autosave::start(root, hour).unwrap();
        a.tick(&front, [].into_iter());
        // In the hand still: at the round.
        front.scene.entities[0].transform.pos[0] = 5.0;
        assert!(a.tick(&front, [].into_iter()) > hour / 2);
        assert!(!a.dir.join(INDEX).exists());
        assert!(front.commit(true));
        assert_eq!(a.tick(&front, [].into_iter()), hour);
        a.wait();
        assert!(a.dir.join(INDEX).exists());
        // One right after another too.
        front.scene.entities[0].transform.pos[0] = 6.0;
        front.commit(true);
        a.tick(&front, [].into_iter());
        a.wait();
        drop(a);
        assert_eq!(moved(&left_by_the_dead(root, 1)[0]), 6.0);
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
            std::thread::sleep(Duration::from_secs(240));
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
            // (A new process that writes to a disk others are busy with: its own time, not a budget.)
            assert_eq!(victim.try_wait().unwrap(), None, "it ended by itself");
            assert!(
                from.elapsed() < Duration::from_secs(180),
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
